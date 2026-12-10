//! The zip file of an agent export, read from its central directory without loading the whole file
//! (`src/main/agent-archive.ts`): the entries and their limits, the bytes of single entries, a skill folder as files,
//! and the files of an agent written into its workspace.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use codebot_app_services::AvatarImage;
use sha2::{Digest, Sha256};

use crate::agent_text::{source_text, text};
use crate::error::{ChannelError, Outcome};
use crate::js::{MAX_SAFE_INTEGER, js_slice_to};
use crate::node_file::io_error;

const END: u32 = 0x0605_4b50;
const END_BYTES: u64 = 22;
const ZIP64_LOCATOR: u32 = 0x0706_4b50;
const ZIP64_LOCATOR_BYTES: i64 = 20;
const ZIP64_END: u32 = 0x0606_4b50;
const ZIP64_END_BYTES: u64 = 56;
const CENTRAL: u32 = 0x0201_4b50;
const LOCAL: u32 = 0x0403_4b50;
const ZIP64_EXTRA: u16 = 0x0001;
const TAIL_BYTES: u64 = 20 + 22 + 0xffff;
const READ_CHUNK_BYTES: usize = 1024 * 1024;
const SKIPPED_FOLDERS: &[&str] = &[".git", "node_modules"];
const MAX_DIRECTORY_BYTES: u64 = 256 * 1024 * 1024;
/// `MANIFEST_MAX_BYTES`.
pub const MANIFEST_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// `AGENT_IMPORT_LIMITS.message`.
pub const MESSAGE_LIMIT: usize = 500;
/// `AVATAR_IMAGE_LIMITS.sourceBytes`.
pub const AVATAR_SOURCE_BYTES: u64 = 10 * 1024 * 1024;
/// `AVATAR_IMAGE_LIMITS.storedBytes`.
const AVATAR_STORED_BYTES: usize = 512 * 1024;

/// `ArchiveLimits`.
#[derive(Clone)]
pub struct Limits {
    pub files: usize,
    /// The byte limit of the file and of its expanded entries, and the text when the file is larger.
    pub bytes: Option<(u64, String)>,
    pub expanded_too_large: String,
    pub invalid: String,
}

/// `ArchiveEntry`.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub compressed_size: u64,
    pub method: u16,
    pub crc: u32,
    pub local_header_offset: u64,
    pub executable: bool,
}

/// `ArchiveFile`: the entries in the order of the central directory (a later entry of the same name takes the place
/// of the earlier one, as `Map.set`).
#[derive(Clone)]
pub struct Archive {
    pub path: PathBuf,
    entries: Vec<Entry>,
    index: HashMap<String, usize>,
    pub fingerprint: String,
    pub skipped: usize,
}

impl Archive {
    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.index.get(name).map(|at| &self.entries[*at])
    }

    pub fn has(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
}

enum Refusal {
    Invalid,
    Unsafe(Option<String>),
    Empty,
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// `uint64(buffer, offset)`: `None` above `Number.MAX_SAFE_INTEGER`.
fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    let mut word = [0u8; 8];
    word.copy_from_slice(&bytes[at..at + 8]);
    let value = u64::from_le_bytes(word);
    (value <= MAX_SAFE_INTEGER as u64).then_some(value)
}

#[cfg(unix)]
fn read_some(file: &File, buffer: &mut [u8], position: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buffer, position)
}

#[cfg(windows)]
fn read_some(file: &File, buffer: &mut [u8], position: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buffer, position)
}

/// `handle.read(buffer, 0, length, position)`: one read, as Node's file handle makes it.
fn read_once(file: &File, buffer: &mut [u8], position: u64) -> Outcome<usize> {
    loop {
        match read_some(file, buffer, position) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            other => return other.map_err(|error| io_error(&error, "read", None, None)),
        }
    }
}

/// `readAtEffect(handle, position, length, invalid)`.
fn read_at(file: &File, position: u64, length: u64, invalid: &str) -> Outcome<Vec<u8>> {
    let size = usize::try_from(length).map_err(|_| ChannelError::plain(invalid))?;
    let mut buffer = vec![0u8; size];
    let mut read = 0;
    while read < size {
        let count = read_once(file, &mut buffer[read..], position + read as u64)?;
        if count == 0 {
            break;
        }
        read += count;
    }
    if read != size {
        return Err(ChannelError::plain(invalid));
    }
    Ok(buffer)
}

fn open(path: &Path) -> Outcome<File> {
    File::open(path).map_err(|error| io_error(&error, "open", Some(path), None))
}

/// `readArchiveEffect(path, limits)`.
pub fn read_archive(path: &Path, limits: &Limits) -> Outcome<Archive> {
    let info = std::fs::metadata(path).map_err(|error| io_error(&error, "stat", Some(path), None))?;
    if !info.is_file() {
        return Err(ChannelError::plain(text("error.import.chooseZip")));
    }
    let size = info.len();
    if let Some((limit, too_large)) = &limits.bytes
        && size > *limit
    {
        return Err(ChannelError::plain(too_large.clone()));
    }
    if size < END_BYTES {
        return Err(ChannelError::plain(limits.invalid.clone()));
    }
    let file = open(path)?;
    let directory = read_directory(&file, size, limits)?;
    let (entries, index, skipped) = directory_entries(&directory, limits).map_err(|refusal| match refusal {
        Refusal::Unsafe(Some(name)) => ChannelError::plain(source_text("error.import.unsafeFile", &[("name", &name)])),
        Refusal::Unsafe(None) => ChannelError::plain(limits.expanded_too_large.clone()),
        Refusal::Empty => ChannelError::plain(text("error.import.empty")),
        Refusal::Invalid => ChannelError::plain(limits.invalid.clone()),
    })?;
    let mut hash = Sha256::new();
    hash.update(format!("{size}\0").as_bytes());
    hash.update(&directory);
    Ok(Archive { path: path.to_owned(), entries, index, fingerprint: format!("{:x}", hash.finalize()), skipped })
}

fn read_directory(file: &File, size: u64, limits: &Limits) -> Outcome<Vec<u8>> {
    let invalid = || ChannelError::plain(limits.invalid.clone());
    let tail_start = size.saturating_sub(TAIL_BYTES);
    let tail = read_at(file, tail_start, size - tail_start, &limits.invalid)?;
    let mut end = tail.len() as i64 - END_BYTES as i64;
    while end >= 0 && u32_at(&tail, end as usize) != END {
        end -= 1;
    }
    if end < 0 {
        return Err(invalid());
    }
    let end = end as usize;
    let mut directory_bytes = u64::from(u32_at(&tail, end + 12));
    let mut directory_offset = u64::from(u32_at(&tail, end + 16));
    let locator = end as i64 - ZIP64_LOCATOR_BYTES;
    if locator >= 0 && u32_at(&tail, locator as usize) == ZIP64_LOCATOR {
        let record_offset = u64_at(&tail, locator as usize + 8);
        let Some(record_offset) = record_offset.filter(|offset| offset + ZIP64_END_BYTES <= size) else {
            return Err(invalid());
        };
        let record = read_at(file, record_offset, ZIP64_END_BYTES, &limits.invalid)?;
        let (wide_bytes, wide_offset) = (u64_at(&record, 40), u64_at(&record, 48));
        let (Some(wide_bytes), Some(wide_offset)) = (wide_bytes, wide_offset) else { return Err(invalid()) };
        if u32_at(&record, 0) != ZIP64_END {
            return Err(invalid());
        }
        directory_bytes = wide_bytes;
        directory_offset = wide_offset;
    }
    if directory_bytes > MAX_DIRECTORY_BYTES || directory_offset + directory_bytes > size {
        return Err(invalid());
    }
    read_at(file, directory_offset, directory_bytes, &limits.invalid)
}

/// `isUnsafeEntry(name)`.
pub fn is_unsafe_entry(name: &str) -> bool {
    codebot_catalog::skills::is_unsafe_archive_path(name)
        || name.split('/').any(|part| {
            let bytes = part.as_bytes();
            bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
        })
}

type Entries = (Vec<Entry>, HashMap<String, usize>, usize);

fn directory_entries(directory: &[u8], limits: &Limits) -> Result<Entries, Refusal> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let (mut expanded, mut skipped, mut offset) = (0u64, 0usize, 0usize);
    while offset < directory.len() {
        if offset + 46 > directory.len() || u32_at(directory, offset) != CENTRAL {
            return Err(Refusal::Invalid);
        }
        let flags = u16_at(directory, offset + 8);
        let name_bytes = usize::from(u16_at(directory, offset + 28));
        let extra_bytes = usize::from(u16_at(directory, offset + 30));
        let comment_bytes = usize::from(u16_at(directory, offset + 32));
        let next = offset + 46 + name_bytes + extra_bytes + comment_bytes;
        if next > directory.len() {
            return Err(Refusal::Invalid);
        }
        let name_slice = &directory[offset + 46..offset + 46 + name_bytes];
        let name = codebot_catalog::unzip::entry_name(name_slice, u32::from(flags)).replace('\\', "/");
        let extra = &directory[offset + 46 + name_bytes..offset + 46 + name_bytes + extra_bytes];
        let sizes = zip64_sizes(
            extra,
            [
                u64::from(u32_at(directory, offset + 24)),
                u64::from(u32_at(directory, offset + 20)),
                u64::from(u32_at(directory, offset + 42)),
            ],
        )
        .ok_or(Refusal::Invalid)?;
        let system = directory[offset + 5];
        let mode = u32_at(directory, offset + 38) >> 16;
        let method = u16_at(directory, offset + 10);
        let crc = u32_at(directory, offset + 16);
        offset = next;
        if name.ends_with('/') {
            continue;
        }
        if name.split('/').any(|part| SKIPPED_FOLDERS.contains(&part)) {
            skipped += 1;
            continue;
        }
        if is_unsafe_entry(&name) {
            return Err(Refusal::Unsafe(Some(name)));
        }
        if flags & 1 != 0 || (method != 0 && method != 8) {
            return Err(Refusal::Invalid);
        }
        expanded += sizes[0];
        if index.len() >= limits.files || limits.bytes.as_ref().is_some_and(|(limit, _)| expanded > *limit) {
            return Err(Refusal::Unsafe(None));
        }
        let entry = Entry {
            name: name.clone(),
            size: sizes[0],
            compressed_size: sizes[1],
            method,
            crc,
            local_header_offset: sizes[2],
            executable: (system == 3 || system == 19) && (mode & 0o111) != 0,
        };
        match index.get(&name) {
            Some(at) => entries[*at] = entry,
            None => {
                index.insert(name, entries.len());
                entries.push(entry);
            }
        }
    }
    if index.is_empty() {
        return Err(Refusal::Empty);
    }
    Ok((entries, index, skipped))
}

/// `zip64Sizes(extra, size, compressedSize, localHeaderOffset)`: `None` when a wide value is missing or too large.
fn zip64_sizes(extra: &[u8], mut values: [u64; 3]) -> Option<[u64; 3]> {
    let wide: Vec<usize> = (0..3).filter(|at| values[*at] == 0xffff_ffff).collect();
    if wide.is_empty() {
        return Some(values);
    }
    let mut offset = 0;
    while offset + 4 <= extra.len() {
        let id = u16_at(extra, offset);
        let length = usize::from(u16_at(extra, offset + 2));
        if id == ZIP64_EXTRA {
            if length < wide.len() * 8 || offset + 4 + length > extra.len() {
                break;
            }
            for (position, at) in wide.iter().enumerate() {
                values[*at] = u64_at(extra, offset + 4 + position * 8)?;
            }
            return Some(values);
        }
        offset += 4 + length;
    }
    None
}

/// A failure of one entry's bytes: damaged, or a Node error of the file or the sink.
enum Inflate {
    Damaged,
    Failed(ChannelError),
}

fn damaged() -> ChannelError {
    ChannelError::plain(text("error.import.entryDamaged"))
}

/// The compressed bytes of an entry, read in chunks (`readRange`); a read of no bytes is a damaged entry.
struct Range<'f> {
    file: &'f File,
    position: u64,
    left: u64,
    short: bool,
    failure: Option<ChannelError>,
}

impl Read for Range<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        let size = buffer.len().min(READ_CHUNK_BYTES).min(usize::try_from(self.left).unwrap_or(usize::MAX));
        match read_once(self.file, &mut buffer[..size], self.position) {
            Ok(0) => {
                self.short = true;
                Err(io::Error::other("short"))
            }
            Ok(count) => {
                self.position += count as u64;
                self.left -= count as u64;
                Ok(count)
            }
            Err(error) => {
                self.failure = Some(error);
                Err(io::Error::other("read"))
            }
        }
    }
}

/// `inflateEntryEffect(handle, entry, sink)`: the entry's bytes into the sink, checked against its size and CRC.
fn inflate_entry(file: &File, entry: &Entry, sink: &mut dyn Write) -> Result<(), Inflate> {
    let message = text("error.import.entryDamaged");
    let header = read_at(file, entry.local_header_offset, 30, &message).map_err(Inflate::Failed)?;
    if u32_at(&header, 0) != LOCAL {
        return Err(Inflate::Damaged);
    }
    let start = entry.local_header_offset + 30 + u64::from(u16_at(&header, 26)) + u64::from(u16_at(&header, 28));
    let (mut crc, mut bytes) = (crc32fast::Hasher::new(), 0u64);
    if entry.compressed_size > 0 {
        let mut range = Range { file, position: start, left: entry.compressed_size, short: false, failure: None };
        let mut buffer = vec![0u8; 64 * 1024];
        let outcome = {
            let mut reader: Box<dyn Read + '_> = if entry.method == 8 {
                Box::new(flate2::read::DeflateDecoder::new(&mut range))
            } else {
                Box::new(&mut range)
            };
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break Ok(()),
                    Ok(count) => {
                        crc.update(&buffer[..count]);
                        bytes += count as u64;
                        if bytes > entry.size {
                            break Err(Inflate::Damaged);
                        }
                        if let Err(error) = sink.write_all(&buffer[..count]) {
                            break Err(Inflate::Failed(io_error(&error, "write", None, None)));
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break Err(Inflate::Damaged),
                }
            }
        };
        if let Some(failure) = range.failure.take() {
            return Err(Inflate::Failed(failure));
        }
        outcome?;
    }
    sink.flush().map_err(|error| Inflate::Failed(io_error(&error, "write", None, None)))?;
    if bytes != entry.size || crc.finalize() != entry.crc {
        return Err(Inflate::Damaged);
    }
    Ok(())
}

fn inflate_error(failure: Inflate) -> ChannelError {
    match failure {
        Inflate::Damaged => damaged(),
        Inflate::Failed(error) => error,
    }
}

/// `readEntriesEffect(archive, names, maxBytes)`: the bytes of the named entries up to `max_bytes` each (larger and
/// unknown names are left out).
pub fn read_entries<'n>(
    archive: &Archive,
    names: impl IntoIterator<Item = &'n str>,
    max_bytes: u64,
) -> Outcome<HashMap<String, Vec<u8>>> {
    let wanted: Vec<&Entry> =
        names.into_iter().filter_map(|name| archive.get(name)).filter(|entry| entry.size <= max_bytes).collect();
    let mut files = HashMap::new();
    if wanted.is_empty() {
        return Ok(files);
    }
    let file = open(&archive.path)?;
    for entry in wanted {
        let mut data = Vec::new();
        inflate_entry(&file, entry, &mut data).map_err(inflate_error)?;
        files.insert(entry.name.clone(), data);
    }
    Ok(files)
}

/// The files of a skill folder: each relative name with its bytes.
pub type SkillFiles = Vec<(String, Vec<u8>)>;

/// `readSkillEffect(archive, files)`: the files of a skill folder and its slug.
pub fn read_skill(archive: &Archive, files: &[(String, Entry)]) -> Outcome<(SkillFiles, String)> {
    let max = codebot_catalog::skills::MAX_BYTES as u64;
    if files.iter().map(|(_, entry)| entry.size).sum::<u64>() > max {
        return Err(ChannelError::plain(text("error.skill.expandedTooLarge")));
    }
    let mut data = read_entries(archive, files.iter().map(|(_, entry)| entry.name.as_str()), max)?;
    let read: Vec<(String, Vec<u8>)> = files
        .iter()
        .map(|(name, entry)| (name.clone(), data.remove(&entry.name).unwrap_or_default()))
        .collect();
    let slug = skill_slug(&read)?;
    Ok((read, slug))
}

/// `inspectArchive(zipSync(Object.fromEntries(files))).slug`.
pub fn skill_slug(files: &[(String, Vec<u8>)]) -> Outcome<String> {
    let map: BTreeMap<String, Vec<u8>> = files.iter().cloned().collect();
    let bytes = codebot_services::skill_source::zip_files(&map, &BTreeSet::new())
        .map_err(|error| ChannelError::plain(error.message))?;
    codebot_catalog::skills::inspect_archive(&bytes).map(|preview| preview.slug).map_err(|error| ChannelError::plain(error.message))
}

/// The open file of an entry that is written (`open(target, "wx", mode)`): `Exists` when the name is taken.
enum Extract {
    Exists,
    Failed(ChannelError),
}

#[cfg(unix)]
fn create_new(target: &Path, mode: u32) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(target)
}

#[cfg(windows)]
fn create_new(target: &Path, _mode: u32) -> io::Result<File> {
    std::fs::OpenOptions::new().write(true).create_new(true).open(target)
}

/// `extractEntryEffect(handle, entry, target, mode)`: a new file with the entry's bytes; removed again when they fail.
fn extract_entry(file: &File, entry: &Entry, target: &Path, mode: u32) -> Result<(), Extract> {
    let output = create_new(target, mode).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            Extract::Exists
        } else {
            Extract::Failed(io_error(&error, "open", Some(target), None))
        }
    })?;
    let mut writer = io::BufWriter::new(output);
    let written = inflate_entry(file, entry, &mut writer);
    drop(writer);
    if let Err(failure) = written {
        let _ = std::fs::remove_file(target);
        return Err(Extract::Failed(inflate_error(failure)));
    }
    Ok(())
}

/// `path.resolve(base, name)` for a relative name: `.` and `..` resolved by their text.
fn resolve(base: &Path, name: &str) -> PathBuf {
    let mut target = base.to_path_buf();
    for component in Path::new(name).components() {
        match component {
            Component::ParentDir => {
                target.pop();
            }
            Component::Normal(part) => target.push(part),
            Component::Prefix(_) => target = PathBuf::from(component.as_os_str()),
            Component::RootDir => target.push(component.as_os_str()),
            Component::CurDir => {}
        }
    }
    target
}

/// `path.resolve(root)`.
fn resolve_root(root: &Path) -> PathBuf {
    let absolute = if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir().map(|current| current.join(root)).unwrap_or_else(|_| root.to_path_buf())
    };
    resolve(Path::new(""), &absolute.to_string_lossy())
}

/// The check of `writeTreeEffect` and `writeImportedFilesEffect`: a name that leaves the folder.
fn unsafe_target(base: &Path, name: &str) -> Option<ChannelError> {
    let target = resolve(base, name);
    let outside = Path::new(name).is_absolute()
        || is_unsafe_entry(name)
        || target == base
        || !target.starts_with(base);
    outside.then(|| ChannelError::plain(source_text("error.import.unsafeFile", &[("name", name)])))
}

fn mkdir_parent(target: &Path) -> Outcome<()> {
    let Some(parent) = target.parent() else { return Ok(()) };
    std::fs::create_dir_all(parent).map_err(|error| io_error(&error, "mkdir", Some(parent), None))
}

/// `writeTreeEffect(root, files)`: each file new (`wx`) under the folder.
pub fn write_tree(root: &Path, files: &[(String, Vec<u8>)]) -> Outcome<()> {
    let base = resolve_root(root);
    for (name, data) in files {
        if let Some(error) = unsafe_target(&base, name) {
            return Err(error);
        }
        let target = resolve(&base, name);
        mkdir_parent(&target)?;
        let mut output = create_new(&target, 0o666).map_err(|error| io_error(&error, "open", Some(&target), None))?;
        output.write_all(data).map_err(|error| io_error(&error, "write", None, None))?;
    }
    Ok(())
}

/// `extname(path)` of Node: the last dot of the last part, not a leading one.
fn extname(path: &str) -> &str {
    let file = path.rsplit(std::path::is_separator).next().unwrap_or(path);
    let trimmed = file.trim_start_matches('.');
    match trimmed.rfind('.') {
        Some(at) => &file[file.len() - trimmed.len() + at..],
        None => "",
    }
}

/// `copyName(path, copy)`: `name (2).ext`.
fn copy_name(path: &str, copy: u32) -> String {
    let extension = extname(path);
    format!("{} ({copy}){extension}", &path[..path.len() - extension.len()])
}

/// `errorText(error)` and `message(error)`: the first 500 characters of the message.
pub fn error_text(error: &ChannelError) -> String {
    js_slice_to(&error.message, MESSAGE_LIMIT).to_owned()
}

/// `writeImportedFilesEffect(root, archive, files, agentName, warnings, keepExecutable)`: each file of the agent; a
/// name that is taken gets a number, a file that fails is a warning.
pub fn write_imported_files(
    root: &Path,
    archive: &Archive,
    files: &[(String, Entry)],
    agent_name: &str,
    warnings: &mut Vec<String>,
    keep_executable: bool,
) -> Outcome<()> {
    let base = resolve_root(root);
    for (name, _) in files {
        if let Some(error) = unsafe_target(&base, name) {
            return Err(error);
        }
    }
    if files.is_empty() {
        return Ok(());
    }
    let file = open(&archive.path)?;
    for (name, entry) in files {
        let mode = if keep_executable && entry.executable { 0o777 } else { 0o666 };
        let target = resolve(&base, name);
        let written = mkdir_parent(&target).and_then(|()| {
            let mut copy = 1;
            loop {
                let path = if copy == 1 { target.clone() } else { PathBuf::from(copy_name(&target.to_string_lossy(), copy)) };
                match extract_entry(&file, entry, &path, mode) {
                    Ok(()) => return Ok(copy),
                    Err(Extract::Exists) => copy += 1,
                    Err(Extract::Failed(error)) => return Err(error),
                }
            }
        });
        match written {
            Ok(1) => {}
            Ok(copy) => warnings.push(source_text(
                "error.import.fileRenamed",
                &[("name", agent_name), ("file", name), ("saved", &copy_name(name, copy))],
            )),
            Err(error) => warnings.push(source_text(
                "error.import.fileSkipped",
                &[("name", agent_name), ("file", name), ("reason", &error_text(&error))],
            )),
        }
    }
    Ok(())
}

/// `avatarImage(bytes)`: the first avatar type that the bytes are (`isValidAvatarImage`).
pub fn avatar_image(bytes: Option<Vec<u8>>) -> Option<AvatarImage> {
    let bytes = bytes?;
    if bytes.is_empty() || bytes.len() > AVATAR_STORED_BYTES {
        return None;
    }
    let mime_type = if bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) {
        "image/png"
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else {
        return None;
    };
    Some(AvatarImage { mime_type: mime_type.to_owned(), bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let map: BTreeMap<String, Vec<u8>> = files.iter().map(|(name, data)| ((*name).to_owned(), data.to_vec())).collect();
        codebot_services::skill_source::zip_files(&map, &BTreeSet::new()).unwrap()
    }

    fn limits() -> Limits {
        Limits { files: 10, bytes: None, expanded_too_large: "too many".to_owned(), invalid: "invalid".to_owned() }
    }

    #[test]
    fn entries_are_read_and_checked() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("export.zip");
        let body = b"hello hello hello hello".repeat(40);
        std::fs::write(&path, zip(&[("a/SKILL.md", &body), ("node_modules/x.js", b"x"), ("b.txt", b"b")])).unwrap();
        let archive = read_archive(&path, &limits()).unwrap();
        assert_eq!(archive.skipped, 1);
        assert_eq!(archive.entries().iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(), ["a/SKILL.md", "b.txt"]);
        let read = read_entries(&archive, ["a/SKILL.md", "missing"], 1 << 20).unwrap();
        assert_eq!(read["a/SKILL.md"], body);
        assert_eq!(read_entries(&archive, ["a/SKILL.md"], 10).unwrap().len(), 0);

        let target = folder.path().join("out");
        let mut warnings = Vec::new();
        let files = vec![("b.txt".to_owned(), archive.get("b.txt").unwrap().clone())];
        write_imported_files(&target, &archive, &files, "Agent", &mut warnings, false).unwrap();
        write_imported_files(&target, &archive, &files, "Agent", &mut warnings, false).unwrap();
        assert_eq!(std::fs::read(target.join("b (2).txt")).unwrap(), b"b");
        assert_eq!(warnings.len(), 1);

        std::fs::write(&path, b"not a zip file at all, just some text").unwrap();
        assert_eq!(read_archive(&path, &limits()).err().unwrap().message, "invalid");
        std::fs::write(&path, zip(&[("../x", b"x")])).unwrap();
        assert!(read_archive(&path, &limits()).err().unwrap().message.contains("../x"));
    }

    #[test]
    fn names_and_copies_follow_node() {
        assert_eq!(extname("a/b.tar.gz"), ".gz");
        assert_eq!(extname("a/.bashrc"), "");
        assert_eq!(copy_name("docs/readme.md", 2), "docs/readme (2).md");
        assert_eq!(copy_name("docs/.env", 3), "docs/.env (3)");
        assert!(is_unsafe_entry("C:/x"));
        assert!(!is_unsafe_entry("abc/def.txt"));
        assert!(avatar_image(Some(vec![0xff, 0xd8, 0xff, 0])).is_some());
        assert!(avatar_image(Some(vec![0x89, 0x50, 0x4e, 0x47])).is_none());
    }
}
