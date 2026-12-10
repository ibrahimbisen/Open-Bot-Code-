//! The zip that an export writes (`writeZipEffect` of `instance-transfer-service.ts`): fflate's streaming `Zip` with
//! one `ZipPassThrough` per file, byte for byte. Every entry is stored (no compression) with a data descriptor after
//! its bytes; its time is the local time when the entry starts (fflate's `Date.now()`), and an entry with a file mode
//! is marked as made on Unix with the mode in its outer attributes.
//!
//! [`write_zip`] writes to `<path>.part` and renames it to `path` at the end, and removes the part on an error, as the
//! TS does. A file that is gone when its turn comes is left out and counted.
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::copy::crc32;

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const DESCRIPTOR: u32 = 0x0807_4b50;

/// The DOS date and time that fflate writes for a time (`wzh`): the local year (from 1980), month, day, hours,
/// minutes and seconds / 2 of `local_ms` (milliseconds since 1970 in local time). `None` before 1980 or after 2099
/// (fflate's error 10).
pub fn dos_time(local_ms: i64) -> Option<u32> {
    let days = local_ms.div_euclid(86_400_000);
    let in_day = local_ms.rem_euclid(86_400_000) / 1000;
    let (year, month, day) = civil_from_days(days);
    let years = year - 1980;
    if !(0..=119).contains(&years) {
        return None;
    }
    let (hours, minutes, seconds) = (in_day / 3600, in_day / 60 % 60, in_day % 60);
    Some(
        ((years as u32) << 25)
            | ((month as u32) << 21)
            | ((day as u32) << 16)
            | ((hours as u32) << 11)
            | ((minutes as u32) << 5)
            | ((seconds as u32) >> 1),
    )
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// The local time now, in milliseconds since 1970 (what `new Date(Date.now())` shows).
pub fn local_now_ms() -> i64 {
    let now = chrono::Local::now();
    now.timestamp_millis() + i64::from(now.offset().local_minus_utc()) * 1000
}

struct Written {
    name: Vec<u8>,
    utf8: bool,
    executable: Option<bool>,
    crc: u32,
    size: u32,
    offset: u32,
    /// The bytes of the local header, data and descriptor (fflate's `b`).
    length: u64,
}

/// fflate's `Zip` stream over a writer.
pub struct ZipStream<W: Write> {
    out: W,
    entries: Vec<Written>,
    offset: u64,
    clock: Box<dyn Fn() -> i64 + Send>,
}

fn header(signature: u32, central: Option<&Written>, entry: &Written, time: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(46 + entry.name.len());
    bytes.extend_from_slice(&signature.to_le_bytes());
    if central.is_some() {
        bytes.push(20);
        bytes.push(if entry.executable.is_some() { 3 } else { 0 });
    }
    bytes.extend_from_slice(&[20, 0, 8, if entry.utf8 { 8 } else { 0 }, 0, 0]);
    bytes.extend_from_slice(&time.to_le_bytes());
    match central {
        Some(entry) => {
            bytes.extend_from_slice(&entry.crc.to_le_bytes());
            bytes.extend_from_slice(&entry.size.to_le_bytes());
            bytes.extend_from_slice(&entry.size.to_le_bytes());
        }
        None => bytes.extend_from_slice(&[0; 12]),
    }
    bytes.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
    bytes.extend_from_slice(&[0, 0]);
    if let Some(entry) = central {
        let attributes = match entry.executable {
            Some(true) => 0o100_755u32 << 16,
            Some(false) => 0o100_644u32 << 16,
            None => 0,
        };
        bytes.extend_from_slice(&[0; 6]);
        bytes.extend_from_slice(&attributes.to_le_bytes());
        bytes.extend_from_slice(&entry.offset.to_le_bytes());
    }
    bytes.extend_from_slice(&entry.name);
    bytes
}

impl<W: Write> ZipStream<W> {
    /// `clock` gives the local time in milliseconds for each header (see [`local_now_ms`]).
    pub fn new(out: W, clock: Box<dyn Fn() -> i64 + Send>) -> Self {
        Self { out, entries: Vec::new(), offset: 0, clock }
    }

    fn time(&self) -> io::Result<u32> {
        dos_time((self.clock)()).ok_or_else(|| io::Error::other("date not in range 1980-2099"))
    }

    /// Adds a file: `executable` is the file mode the TS sets for workspace files (`None` for the others).
    pub fn add(&mut self, name: &str, data: &[u8], executable: Option<bool>) -> io::Result<()> {
        let encoded = name.as_bytes().to_vec();
        if encoded.len() > 65_535 {
            return Err(io::Error::other("filename too long"));
        }
        let mut entry = Written {
            utf8: encoded.len() != name.encode_utf16().count(),
            name: encoded,
            executable,
            crc: crc32(data),
            // fflate's `wbytes` keeps the low 32 bits.
            size: data.len() as u32,
            offset: self.offset as u32,
            length: 0,
        };
        let local = header(LOCAL, None, &entry, self.time()?);
        let mut descriptor = Vec::with_capacity(16);
        for value in [DESCRIPTOR, entry.crc, entry.size, entry.size] {
            descriptor.extend_from_slice(&value.to_le_bytes());
        }
        self.out.write_all(&local)?;
        self.out.write_all(data)?;
        self.out.write_all(&descriptor)?;
        entry.length = (local.len() + data.len() + descriptor.len()) as u64;
        self.offset += entry.length;
        self.entries.push(entry);
        Ok(())
    }

    /// Writes the central directory and the end record, and gives back the writer.
    pub fn finish(mut self) -> io::Result<W> {
        let time = self.time()?;
        let mut directory = Vec::new();
        for entry in &self.entries {
            directory.extend_from_slice(&header(CENTRAL, Some(entry), entry, time));
        }
        let count = self.entries.len() as u16;
        let mut end = Vec::with_capacity(22);
        end.extend_from_slice(&END.to_le_bytes());
        end.extend_from_slice(&[0; 4]);
        end.extend_from_slice(&count.to_le_bytes());
        end.extend_from_slice(&count.to_le_bytes());
        end.extend_from_slice(&(directory.len() as u32).to_le_bytes());
        end.extend_from_slice(&(self.offset as u32).to_le_bytes());
        end.extend_from_slice(&[0; 2]);
        self.out.write_all(&directory)?;
        self.out.write_all(&end)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// An entry of the export (`ZipEntry`): its name in the zip, how to read its bytes, and its file mode.
pub struct ZipEntry {
    pub name: String,
    pub read: Box<dyn FnOnce() -> io::Result<Vec<u8>> + Send>,
    pub executable: Option<bool>,
}

fn part_of(path: &Path) -> PathBuf {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    PathBuf::from(part)
}

/// `writeZipEffect`: writes the entries to `<path>.part`, then renames it to `path`. Gives the number of files that
/// were gone (not found) when their turn came; on an error the part is removed.
pub fn write_zip(path: &Path, entries: Vec<ZipEntry>, clock: Box<dyn Fn() -> i64 + Send>) -> io::Result<usize> {
    let part = part_of(path);
    let result = (|| {
        let mut zip = ZipStream::new(BufWriter::new(File::create(&part)?), clock);
        let mut gone = 0;
        for entry in entries {
            let data = match (entry.read)() {
                Ok(data) => data,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    gone += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            zip.add(&entry.name, &data, entry.executable)?;
        }
        zip.finish()?.into_inner().map_err(io::IntoInnerError::into_error)?.sync_all()?;
        std::fs::rename(&part, path)?;
        Ok(gone)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}
