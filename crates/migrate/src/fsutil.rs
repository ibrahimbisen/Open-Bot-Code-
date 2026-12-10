//! File helpers: relative paths that survive a JSON journal (also names that are not UTF-8), SHA-256 of files, and
//! crash-safe writes (temporary file, sync, rename, sync of the folder).
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// A path below a root, stored as text: components joined with `/`. A `%` is written `%25`; a component that is
/// not valid Unicode keeps its raw bytes (`%XX`, Unix) or UTF-16 units (`%uXXXX`, Windows).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct RelPath(pub String);

impl RelPath {
    pub fn from_components<'a>(parts: impl IntoIterator<Item = &'a OsStr>) -> Self {
        Self(parts.into_iter().map(encode_component).collect::<Vec<_>>().join("/"))
    }

    pub fn from_path(path: &Path) -> Self {
        Self::from_components(path.components().filter_map(|c| match c {
            std::path::Component::Normal(name) => Some(name),
            _ => None,
        }))
    }

    pub fn join_to(&self, root: &Path) -> PathBuf {
        let mut out = root.to_path_buf();
        for part in self.0.split('/').filter(|p| !p.is_empty()) {
            out.push(decode_component(part));
        }
        out
    }

    pub fn first(&self) -> &str {
        self.0.split('/').next().unwrap_or("")
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn encode_component(name: &OsStr) -> String {
    match name.to_str() {
        Some(text) => text.replace('%', "%25"),
        None => encode_raw(name),
    }
}

#[cfg(unix)]
fn encode_raw(name: &OsStr) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for &byte in name.as_bytes() {
        if byte.is_ascii() && byte != b'%' && byte != b'/' {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(windows)]
fn encode_raw(name: &OsStr) -> String {
    use std::os::windows::ffi::OsStrExt;
    let mut out = String::new();
    for unit in name.encode_wide() {
        match char::from_u32(u32::from(unit)) {
            Some(c) if c != '%' && c != '/' && !(0xd800..0xe000).contains(&u32::from(unit)) => out.push(c),
            _ => out.push_str(&format!("%u{unit:04X}")),
        }
    }
    out
}

fn decode_component(part: &str) -> OsString {
    if !part.contains('%') {
        return OsString::from(part);
    }
    decode_raw(part)
}

#[cfg(unix)]
fn decode_raw(part: &str) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    let bytes = part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 3 <= bytes.len() {
            if let Some(byte) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    OsString::from_vec(out)
}

#[cfg(windows)]
fn decode_raw(part: &str) -> OsString {
    use std::os::windows::ffi::OsStringExt;
    let mut units: Vec<u16> = Vec::with_capacity(part.len());
    let mut rest = part;
    while let Some(c) = rest.chars().next() {
        if let Some(hex) = rest.strip_prefix("%u").and_then(|r| r.get(..4)) {
            if let Ok(unit) = u16::from_str_radix(hex, 16) {
                units.push(unit);
                rest = &rest[6..];
                continue;
            }
        }
        if let Some(hex) = rest.strip_prefix('%').and_then(|r| r.get(..2)) {
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                units.push(u16::from(byte));
                rest = &rest[3..];
                continue;
            }
        }
        let mut buffer = [0u16; 2];
        units.extend_from_slice(c.encode_utf16(&mut buffer));
        rest = &rest[c.len_utf8()..];
    }
    OsString::from_wide(&units)
}

pub fn sha256_file(path: &Path) -> std::io::Result<(u64, String)> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
    }
    Ok((total, hex(&hasher.finalize())))
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Syncs a folder so that a rename in it survives a power loss (a no-op on Windows, where folders cannot be opened
/// for this).
pub fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Writes a file so that a crash leaves either the old or the new content: a temporary file beside it, synced,
/// renamed over the target, then the folder synced. Private files (0600) on Unix.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = dir.join(name);
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)?;
        sync_dir(dir)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// Makes a private folder (0700 on Unix) and its parents.
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rel_paths_round_trip_with_unicode_and_percent_signs() {
        let root = Path::new("/root");
        for parts in [vec!["a", "b.json"], vec!["ünïcødé 😀", "100% done.txt"], vec!["x%2Fy"]] {
            let rel = RelPath::from_components(parts.iter().map(OsStr::new));
            let joined = rel.join_to(root);
            let expected: PathBuf = parts.iter().fold(root.to_path_buf(), |p, part| p.join(part));
            assert_eq!(joined, expected, "{rel:?}");
            assert_eq!(RelPath::from_path(Path::new(&parts.join("/"))), rel);
        }
    }

    #[cfg(unix)]
    #[test]
    fn names_that_are_not_utf8_keep_their_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let name = OsStr::from_bytes(b"bad\xff\xfename");
        let rel = RelPath::from_components([name]);
        assert!(rel.as_str().is_ascii());
        assert_eq!(rel.join_to(Path::new("/r")), Path::new("/r").join(name));
    }

    #[test]
    fn atomic_writes_replace_the_file_and_leave_no_temporary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep").join("state.json");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        let (size, hash) = sha256_file(&path).unwrap();
        assert_eq!(size, 3);
        assert_eq!(hash, sha256_bytes(b"two"));
    }
}
