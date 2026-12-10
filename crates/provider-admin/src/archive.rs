//! `provider-runtime-archive.ts`: the archive checks and extraction of provider CLI downloads. Tar archives go
//! through the system `tar` (as Electron), zip archives are read here.
use crate::failure::{Failure, Result};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

const MAX_ARCHIVE_LIST_BYTES: usize = 16 * 1024 * 1024;
const ZIP_END_MAX_BYTES: u64 = 22 + 0xffff;
const ZIP_UNIX_TYPE_MASK: u32 = 0o170000;
const ZIP_UNIX_REGULAR_FILE: u32 = 0o100000;
const ZIP_UNIX_DIRECTORY: u32 = 0o040000;

/// `tarExecutable()`.
pub fn tar_executable() -> PathBuf {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot")
            .or_else(|| std::env::var_os("windir"))
            .unwrap_or_else(|| "C:\\Windows".into());
        return PathBuf::from(root).join("System32").join("tar.exe");
    }
    PathBuf::from("tar")
}

/// `archiveEntryName(name)`: leading `./` parts removed.
pub fn archive_entry_name(name: &str) -> &str {
    let mut rest = name;
    while let Some(next) = rest.strip_prefix("./") {
        rest = next;
    }
    rest
}

fn starts_with_drive(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// `isSafeLinkTarget(target)`.
pub fn is_safe_link_target(target: &str) -> bool {
    !target.is_empty()
        && !target.contains('\0')
        && !target.contains('\\')
        && !target.starts_with('/')
        && !starts_with_drive(target)
        && target.split('/').all(|part| part != "..")
}

/// The result of a finished child process, as `execFile` reports it.
pub struct Output {
    pub stdout: String,
}

/// `execFileAsync(file, args, { maxBuffer })`: fails like Node (`Command failed: <cmd>\n<stderr>`, with `stderr`).
pub async fn exec_file(
    file: &Path,
    args: &[String],
    env: &[(String, String)],
    max_buffer: usize,
) -> Result<Output> {
    let mut command = tokio::process::Command::new(file);
    command.args(args).envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str()))).stdin(Stdio::null());
    command.stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let output = command.output().await.map_err(|error| Failure::spawn(&error, file))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let cmd = std::iter::once(file.display().to_string()).chain(args.iter().cloned()).collect::<Vec<_>>().join(" ");
    if output.stdout.len() > max_buffer || output.stderr.len() > max_buffer {
        return Err(Failure {
            code: Some("ERR_CHILD_PROCESS_STDIO_MAXBUFFER".to_owned()),
            reference: Some("errno/ERR_CHILD_PROCESS_STDIO_MAXBUFFER".to_owned()),
            ..Failure::message("stdout maxBuffer length exceeded")
        });
    }
    if !output.status.success() {
        #[cfg(unix)]
        let illegal_instruction = {
            use std::os::unix::process::ExitStatusExt;
            output.status.signal() == Some(nix::sys::signal::Signal::SIGILL as i32)
        };
        #[cfg(not(unix))]
        let illegal_instruction = false;
        return Err(Failure {
            stderr: Some(stderr.clone()),
            illegal_instruction,
            ..Failure::message(format!("Command failed: {cmd}\n{stderr}"))
        });
    }
    Ok(Output { stdout })
}

fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).filter(|line| !line.is_empty()).collect()
}

/// `assertSafeArchive(path, allowedRoots, message, { links })`.
pub async fn assert_safe_archive(path: &Path, allowed_roots: &[&str], message: &str, links: bool) -> Result<()> {
    let tar = tar_executable();
    let archive = path.display().to_string();
    let names_args = ["-tzf".to_owned(), archive.clone()];
    let details_args = ["-tvzf".to_owned(), archive];
    let (names, details) = tokio::join!(
        exec_file(&tar, &names_args, &[], MAX_ARCHIVE_LIST_BYTES),
        exec_file(&tar, &details_args, &[], MAX_ARCHIVE_LIST_BYTES),
    );
    let names_text = names?.stdout;
    let details_text = details?.stdout;
    let names = split_lines(&names_text);
    let details = split_lines(&details_text);
    let unsafe_entry = |line: &str, index: usize| {
        let kind = line.trim_start().chars().next().unwrap_or_default();
        if kind == '-' || kind == 'd' {
            return false;
        }
        if kind != 'l' || !links || details.len() != names.len() {
            return true;
        }
        let marker = format!(" {} -> ", names.get(index).copied().unwrap_or_default());
        match line.find(&marker) {
            Some(at) => !is_safe_link_target(&line[at + marker.len()..]),
            None => true,
        }
    };
    if details.iter().enumerate().any(|(index, line)| unsafe_entry(line, index)) {
        return Err(Failure::text("error.provider.archiveSpecialFile"));
    }
    for name in names {
        if name.contains('\0') || name.contains('\\') {
            return Err(Failure::text("error.provider.archiveUnsafePath"));
        }
        let relative = archive_entry_name(name);
        if relative.is_empty() {
            continue;
        }
        let normalized = relative.trim_end_matches('/');
        let parts: Vec<&str> = normalized.split('/').collect();
        if normalized.is_empty()
            || normalized.starts_with('/')
            || starts_with_drive(normalized)
            || parts.iter().any(|part| part.is_empty() || *part == "." || *part == "..")
        {
            return Err(Failure::text("error.provider.archiveUnsafePath"));
        }
        if !allowed_roots.contains(&parts[0]) {
            return Err(Failure::message(message));
        }
    }
    Ok(())
}

/// `extractArchive(archive, destination)`.
pub async fn extract_archive(archive: &Path, destination: &Path) -> Result<()> {
    let args = [
        "-xzf".to_owned(),
        archive.display().to_string(),
        "-C".to_owned(),
        destination.display().to_string(),
        "--no-same-owner".to_owned(),
    ];
    exec_file(&tar_executable(), &args, &[], MAX_ARCHIVE_LIST_BYTES).await.map(|_| ())
}

struct ZipEntry {
    name: String,
    method: u16,
    crc: u32,
    compressed_bytes: u32,
    bytes: u32,
    local_header_offset: u32,
}

fn unreadable() -> Failure {
    Failure::text("error.provider.archiveUnreadable")
}

fn read_at(file: &mut std::fs::File, archive: &Path, position: u64, length: usize) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(position)).map_err(|error| Failure::io(&error, "read", Some(archive)))?;
    let mut buffer = vec![0; length];
    let mut read = 0;
    while read < length {
        match file.read(&mut buffer[read..]) {
            Ok(0) => break,
            Ok(count) => read += count,
            Err(error) => return Err(Failure::io(&error, "read", Some(archive))),
        }
    }
    if read != length {
        return Err(unreadable());
    }
    Ok(buffer)
}

fn u16_at(buffer: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([buffer[offset], buffer[offset + 1]])
}

fn u32_at(buffer: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([buffer[offset], buffer[offset + 1], buffer[offset + 2], buffer[offset + 3]])
}

fn read_zip_directory(
    file: &mut std::fs::File,
    archive: &Path,
    accepts: &dyn Fn(&str) -> bool,
    message: &str,
) -> Result<Vec<ZipEntry>> {
    let size = file.metadata().map_err(|error| Failure::io(&error, "fstat", Some(archive)))?.len();
    let tail_bytes = size.min(ZIP_END_MAX_BYTES);
    let tail = read_at(file, archive, size - tail_bytes, tail_bytes as usize)?;
    let mut end = None;
    if tail.len() >= 22 {
        let mut index = tail.len() - 22;
        loop {
            if u32_at(&tail, index) == 0x0605_4b50 {
                end = Some(index);
                break;
            }
            if index == 0 {
                break;
            }
            index -= 1;
        }
    }
    let end = end.ok_or_else(unreadable)?;
    let count = u16_at(&tail, end + 10);
    let directory_bytes = u32_at(&tail, end + 12);
    let directory_offset = u32_at(&tail, end + 16);
    if count == 0xffff || directory_bytes == 0xffff_ffff || directory_offset == 0xffff_ffff {
        return Err(unreadable());
    }
    let directory = read_at(file, archive, u64::from(directory_offset), directory_bytes as usize)?;
    let mut entries: Vec<ZipEntry> = Vec::new();
    let mut offset = 0usize;
    for _ in 0..count {
        if offset + 46 > directory.len() || u32_at(&directory, offset) != 0x0201_4b50 {
            return Err(unreadable());
        }
        let made_by = u16_at(&directory, offset + 4) >> 8;
        let flags = u16_at(&directory, offset + 8);
        let name_bytes = usize::from(u16_at(&directory, offset + 28));
        let extra_bytes = usize::from(u16_at(&directory, offset + 30));
        let comment_bytes = usize::from(u16_at(&directory, offset + 32));
        let unix_mode = u32_at(&directory, offset + 38) >> 16;
        let name_end = (offset + 46 + name_bytes).min(directory.len());
        let entry = ZipEntry {
            name: String::from_utf8_lossy(&directory[offset + 46..name_end]).into_owned(),
            method: u16_at(&directory, offset + 10),
            crc: u32_at(&directory, offset + 16),
            compressed_bytes: u32_at(&directory, offset + 20),
            bytes: u32_at(&directory, offset + 24),
            local_header_offset: u32_at(&directory, offset + 42),
        };
        offset += 46 + name_bytes + extra_bytes + comment_bytes;
        let folder = entry.name.ends_with('/');
        let kind = if folder { ZIP_UNIX_DIRECTORY } else { ZIP_UNIX_REGULAR_FILE };
        let unix_type = unix_mode & ZIP_UNIX_TYPE_MASK;
        if made_by == 3 && unix_type != 0 && unix_type != kind {
            return Err(Failure::text("error.provider.archiveSpecialFile"));
        }
        if folder && entry.bytes != 0 {
            return Err(unreadable());
        }
        if (flags & 1) != 0 || ![0, 8].contains(&entry.method) || entry.compressed_bytes == 0xffff_ffff {
            return Err(unreadable());
        }
        if !accepts(&entry.name) || entries.iter().any(|other| other.name == entry.name) {
            return Err(Failure::message(message));
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn zip_data_offset(file: &mut std::fs::File, archive: &Path, entry: &ZipEntry) -> Result<u64> {
    let header = read_at(file, archive, u64::from(entry.local_header_offset), 30)?;
    if u32_at(&header, 0) != 0x0403_4b50 {
        return Err(unreadable());
    }
    Ok(u64::from(entry.local_header_offset) + 30 + u64::from(u16_at(&header, 26)) + u64::from(u16_at(&header, 28)))
}

struct Checked<W: Write> {
    inner: W,
    crc: crc32fast::Hasher,
    bytes: u64,
    limit: u64,
}

impl<W: Write> Write for Checked<W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.bytes += data.len() as u64;
        if self.bytes > self.limit {
            return Err(std::io::Error::other("too long"));
        }
        self.crc.update(data);
        self.inner.write_all(data)?;
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn create_new(path: &Path) -> Result<std::fs::File> {
    std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|error| Failure::io(&error, "open", Some(path)))
}

fn extract_zip_entry(file: &mut std::fs::File, archive: &Path, data_start: u64, entry: &ZipEntry, path: &Path) -> Result<()> {
    let output = create_new(path)?;
    let mut checked = Checked { inner: std::io::BufWriter::new(output), crc: crc32fast::Hasher::new(), bytes: 0, limit: u64::from(entry.bytes) };
    if entry.compressed_bytes > 0 {
        file.seek(SeekFrom::Start(data_start)).map_err(|error| Failure::io(&error, "read", Some(archive)))?;
        let input = Read::by_ref(file).take(u64::from(entry.compressed_bytes));
        let copied = if entry.method == 8 {
            std::io::copy(&mut flate2::read::DeflateDecoder::new(input), &mut checked)
        } else {
            std::io::copy(&mut { input }, &mut checked)
        };
        if let Err(error) = copied {
            if checked.bytes > checked.limit {
                return Err(unreadable());
            }
            if matches!(error.kind(), std::io::ErrorKind::InvalidInput | std::io::ErrorKind::InvalidData) {
                return Err(Failure {
                    code: Some("Z_DATA_ERROR".to_owned()),
                    reference: Some("code/Z_DATA_ERROR".to_owned()),
                    ..Failure::message(error.to_string())
                });
            }
            return Err(Failure::io(&error, "write", Some(path)));
        }
        checked.flush().map_err(|error| Failure::io(&error, "write", Some(path)))?;
    }
    if checked.bytes != u64::from(entry.bytes) || checked.crc.clone().finalize() != entry.crc {
        return Err(unreadable());
    }
    Ok(())
}

fn is_zip_tree_name(name: &str, roots: &[&str]) -> bool {
    if name.contains('\0') || name.contains('\\') {
        return false;
    }
    let parts: Vec<&str> = name.strip_suffix('/').unwrap_or(name).split('/').collect();
    (roots.contains(&"") || roots.contains(&parts[0]))
        && parts.iter().all(|part| !part.is_empty() && *part != "." && *part != ".." && !part.contains(':'))
}

fn open_archive(archive: &Path) -> Result<std::fs::File> {
    std::fs::File::open(archive).map_err(|error| Failure::io(&error, "open", Some(archive)))
}

/// `extractZipTree(archive, destination, root, message)`: every entry under one of the roots.
pub async fn extract_zip_tree(archive: &Path, destination: &Path, roots: &[&str], message: &str) -> Result<()> {
    let archive = archive.to_path_buf();
    let destination = destination.to_path_buf();
    let roots: Vec<String> = roots.iter().map(|root| (*root).to_owned()).collect();
    let message = message.to_owned();
    blocking(move || {
        let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
        let mut file = open_archive(&archive)?;
        let entries = read_zip_directory(&mut file, &archive, &|name| is_zip_tree_name(name, &roots), &message)?;
        for entry in &entries {
            let mut path = destination.clone();
            for part in entry.name.trim_end_matches('/').split('/') {
                path.push(part);
            }
            if entry.name.ends_with('/') {
                std::fs::create_dir_all(&path).map_err(|error| Failure::io(&error, "mkdir", Some(&path)))?;
                continue;
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|error| Failure::io(&error, "mkdir", Some(parent)))?;
            }
            let data_start = zip_data_offset(&mut file, &archive, entry)?;
            extract_zip_entry(&mut file, &archive, data_start, entry, &path)?;
        }
        Ok(())
    })
    .await
}

/// `extractZipFiles(archive, destination, names, message)`: exactly the named entries.
pub async fn extract_zip_files(archive: &Path, destination: &Path, names: &[&str], message: &str) -> Result<()> {
    let archive = archive.to_path_buf();
    let destination = destination.to_path_buf();
    let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    let message = message.to_owned();
    blocking(move || {
        let mut file = open_archive(&archive)?;
        let entries = read_zip_directory(&mut file, &archive, &|name| names.iter().any(|n| n == name), &message)?;
        if entries.len() != names.len() {
            return Err(Failure::message(message.clone()));
        }
        for entry in &entries {
            let data_start = zip_data_offset(&mut file, &archive, entry)?;
            extract_zip_entry(&mut file, &archive, data_start, entry, &destination.join(&entry.name))?;
        }
        Ok(())
    })
    .await
}

/// `rejectNonRegularFiles(root, { links })`.
pub async fn reject_non_regular_files(root: &Path, links: bool) -> Result<()> {
    let root = root.to_path_buf();
    blocking(move || reject_non_regular_files_now(&root, links)).await
}

fn reject_non_regular_files_now(root: &Path, links: bool) -> Result<()> {
    let entries = std::fs::read_dir(root).map_err(|error| Failure::io(&error, "scandir", Some(root)))?;
    for entry in entries {
        let entry = entry.map_err(|error| Failure::io(&error, "scandir", Some(root)))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| Failure::io(&error, "lstat", Some(&path)))?;
        let safe_link = kind.is_symlink() && links && {
            let target = std::fs::read_link(&path).map_err(|error| Failure::io(&error, "readlink", Some(&path)))?;
            is_safe_link_target(&target.to_string_lossy())
        };
        if !safe_link && (kind.is_symlink() || (!kind.is_file() && !kind.is_dir())) {
            return Err(Failure::text("error.provider.runtimeSpecialFile"));
        }
        if kind.is_dir() {
            reject_non_regular_files_now(&path, links)?;
        }
    }
    Ok(())
}

/// Runs blocking file work on the blocking pool.
pub async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|_| Err(Failure::message("The file task stopped.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip_with(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut data = Vec::new();
        let mut directory = Vec::new();
        for (name, content, deflate) in entries {
            let offset = data.len() as u32;
            let crc = crc32fast::hash(content);
            let (method, stored): (u16, Vec<u8>) = if *deflate {
                let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                encoder.write_all(content).unwrap();
                (8, encoder.finish().unwrap())
            } else {
                (0, content.to_vec())
            };
            data.extend(0x0403_4b50u32.to_le_bytes());
            data.extend([20, 0, 0, 0]);
            data.extend(method.to_le_bytes());
            data.extend([0; 4]);
            data.extend(crc.to_le_bytes());
            data.extend((stored.len() as u32).to_le_bytes());
            data.extend((content.len() as u32).to_le_bytes());
            data.extend((name.len() as u16).to_le_bytes());
            data.extend([0, 0]);
            data.extend(name.as_bytes());
            data.extend(&stored);
            directory.extend(0x0201_4b50u32.to_le_bytes());
            directory.extend([20, 3, 20, 0, 0, 0]);
            directory.extend(method.to_le_bytes());
            directory.extend([0; 4]);
            directory.extend(crc.to_le_bytes());
            directory.extend((stored.len() as u32).to_le_bytes());
            directory.extend((content.len() as u32).to_le_bytes());
            directory.extend((name.len() as u16).to_le_bytes());
            directory.extend([0; 8]);
            let mode: u32 = if name.ends_with('/') { 0o040755 } else { 0o100644 };
            directory.extend((mode << 16).to_le_bytes());
            directory.extend(offset.to_le_bytes());
            directory.extend(name.as_bytes());
        }
        let directory_offset = data.len() as u32;
        data.extend(&directory);
        data.extend(0x0605_4b50u32.to_le_bytes());
        data.extend([0; 4]);
        data.extend((entries.len() as u16).to_le_bytes());
        data.extend((entries.len() as u16).to_le_bytes());
        data.extend((directory.len() as u32).to_le_bytes());
        data.extend(directory_offset.to_le_bytes());
        data.extend([0, 0]);
        data
    }

    #[tokio::test]
    async fn zip_trees_extract_with_checks() {
        let folder = tempfile::tempdir().unwrap();
        let archive = folder.path().join("a.zip");
        std::fs::write(&archive, zip_with(&[("kimi/", b"", false), ("kimi/kimi.exe", b"binary data binary data", true), ("kimi/x.txt", b"x", false)])).unwrap();
        let out = folder.path().join("out");
        std::fs::create_dir(&out).unwrap();
        extract_zip_tree(&archive, &out, &["kimi"], "wrong root").await.unwrap();
        assert_eq!(std::fs::read(out.join("kimi/kimi.exe")).unwrap(), b"binary data binary data");
        let other = folder.path().join("other");
        std::fs::create_dir(&other).unwrap();
        assert_eq!(extract_zip_tree(&archive, &other, &["bin"], "wrong root").await.unwrap_err().message, "wrong root");
        let unsafe_archive = folder.path().join("b.zip");
        std::fs::write(&unsafe_archive, zip_with(&[("kimi/../x", b"x", false)])).unwrap();
        assert_eq!(extract_zip_tree(&unsafe_archive, &other, &["kimi"], "wrong root").await.unwrap_err().message, "wrong root");
        let broken = folder.path().join("c.zip");
        std::fs::write(&broken, b"not a zip").unwrap();
        assert_eq!(
            extract_zip_tree(&broken, &other, &["kimi"], "wrong root").await.unwrap_err().message,
            crate::texts::text("error.provider.archiveUnreadable")
        );
    }

    #[test]
    fn link_targets_stay_inside() {
        assert!(is_safe_link_target("lib/x.so"));
        assert!(!is_safe_link_target("../x"));
        assert!(!is_safe_link_target("/etc/passwd"));
        assert!(!is_safe_link_target("C:x"));
        assert!(!is_safe_link_target(""));
        assert_eq!(archive_entry_name("././bin/x"), "bin/x");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn tar_archives_are_checked_before_extraction() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("src");
        std::fs::create_dir_all(source.join("package/bin")).unwrap();
        std::fs::write(source.join("package/bin/tool"), b"x").unwrap();
        let archive = folder.path().join("a.tgz");
        let status = std::process::Command::new("tar").arg("-czf").arg(&archive).arg("-C").arg(&source).arg("package").status().unwrap();
        assert!(status.success());
        assert_safe_archive(&archive, &["package"], "wrong root", false).await.unwrap();
        assert_eq!(assert_safe_archive(&archive, &["bin"], "wrong root", false).await.unwrap_err().message, "wrong root");
        std::os::unix::fs::symlink("/etc/passwd", source.join("package/link")).unwrap();
        let linked = folder.path().join("b.tgz");
        std::process::Command::new("tar").arg("-czf").arg(&linked).arg("-C").arg(&source).arg("package").status().unwrap();
        assert_eq!(
            assert_safe_archive(&linked, &["package"], "wrong root", true).await.unwrap_err().message,
            crate::texts::text("error.provider.archiveSpecialFile")
        );
        let out = folder.path().join("out");
        std::fs::create_dir(&out).unwrap();
        extract_archive(&archive, &out).await.unwrap();
        assert_eq!(std::fs::read(out.join("package/bin/tool")).unwrap(), b"x");
        reject_non_regular_files(&out, false).await.unwrap();
        std::os::unix::fs::symlink("bin/tool", out.join("package/l")).unwrap();
        assert!(reject_non_regular_files(&out, false).await.is_err());
        reject_non_regular_files(&out, true).await.unwrap();
    }
}
