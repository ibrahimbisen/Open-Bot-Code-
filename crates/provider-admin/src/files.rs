//! File work with the errors of `node:fs/promises`: each helper fails as the Node call of the same name.
use crate::failure::{Failure, Result};
use sha2::Digest;
use std::io::Read;
use std::path::{Path, PathBuf};

fn io<'a>(syscall: &'static str, path: &'a Path) -> impl FnOnce(std::io::Error) -> Failure + 'a {
    move |error| Failure::io(&error, syscall, Some(path))
}

/// `mkdir(path, { recursive: true })`.
pub fn mkdir_p(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).map_err(io("mkdir", path))
}

/// `rm(path, { recursive: true, force: true })`.
pub fn rm_rf(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Failure::io(&error, "lstat", Some(path))),
        Ok(info) if info.is_dir() => match std::fs::remove_dir_all(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other.map_err(io("rm", path)),
        },
        Ok(_) => match std::fs::remove_file(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other.map_err(io("rm", path)),
        },
    }
}

/// `rm(path, { recursive: true, force: true, maxRetries })`: tries again after a short wait when a file is busy.
pub fn rm_rf_retrying(path: &Path, retries: u32) -> Result<()> {
    let mut attempt = 0;
    loop {
        match rm_rf(path) {
            Err(failure)
                if attempt < retries
                    && matches!(failure.code.as_deref(), Some("EBUSY" | "EMFILE" | "ENFILE" | "ENOTEMPTY" | "EPERM")) =>
            {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(100 * u64::from(attempt)));
            }
            other => return other,
        }
    }
}

/// `copyFile(from, to)`.
pub fn copy_file(from: &Path, to: &Path) -> Result<()> {
    std::fs::copy(from, to).map(|_| ()).map_err(|error| {
        let path = if std::fs::metadata(from).is_err() { from } else { to };
        Failure::io(&error, "copyfile", Some(path))
    })
}

/// `cp(from, to, { recursive: true })` for a tree of folders and regular files.
pub fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    let info = std::fs::metadata(from).map_err(io("stat", from))?;
    if !info.is_dir() {
        if let Some(parent) = to.parent() {
            mkdir_p(parent)?;
        }
        return copy_file(from, to);
    }
    mkdir_p(to)?;
    for entry in std::fs::read_dir(from).map_err(io("opendir", from))? {
        let entry = entry.map_err(io("readdir", from))?;
        copy_tree(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

/// `rename(from, to)`.
pub fn rename(from: &Path, to: &Path) -> Result<()> {
    std::fs::rename(from, to).map_err(|error| {
        let code = crate::failure::node_code(&error);
        let description_path = format!("{}' -> '{}", from.display(), to.display());
        Failure {
            reference: Some(format!("errno/{code}")),
            code: Some(code.clone()),
            ..Failure::message(format!(
                "{code}: {}, rename '{description_path}'",
                crate::failure::node_description(&code, &error)
            ))
        }
    })
}

/// `writeFile(path, data)`; `mode` is the mode of a new file.
pub fn write_file(path: &Path, data: &[u8], mode: Option<u32>) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode.unwrap_or(0o666));
    }
    #[cfg(not(unix))]
    let _ = mode;
    let mut file = options.open(path).map_err(io("open", path))?;
    std::io::Write::write_all(&mut file, data).map_err(io("write", path))
}

/// `readFile(path, "utf8")`.
pub fn read_text(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).map_err(io("open", path))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `access(path)`.
pub fn access(path: &Path) -> Result<()> {
    std::fs::metadata(path).map(|_| ()).map_err(io("access", path))
}

/// `access(path)` as a yes or no (`pathExists`).
pub fn exists(path: &Path) -> bool {
    std::fs::metadata(path).is_ok()
}

/// `chmod(path, mode)`; nothing on Windows (Node keeps only the read-only bit there).
pub fn chmod(path: &Path, mode: u32) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(io("chmod", path))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(())
    }
}

/// `link(existing, new)`.
pub fn hard_link(existing: &Path, new: &Path) -> Result<()> {
    std::fs::hard_link(existing, new).map_err(io("link", existing))
}

/// `sha256File(path)`: the hex SHA-256 of the file.
pub fn sha256_file(path: &Path) -> Result<String> {
    digest_file(path, "sha256")
}

/// The hex digest (`sha256` or `sha512`) of a file.
pub fn digest_file(path: &Path, algorithm: &str) -> Result<String> {
    let mut file = std::fs::File::open(path).map_err(io("open", path))?;
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut sha256 = sha2::Sha256::new();
    let mut sha512 = sha2::Sha512::new();
    loop {
        let read = file.read(&mut buffer).map_err(io("read", path))?;
        if read == 0 {
            break;
        }
        if algorithm == "sha512" {
            sha512.update(&buffer[..read]);
        } else {
            sha256.update(&buffer[..read]);
        }
    }
    Ok(if algorithm == "sha512" { hex::encode(sha512.finalize()) } else { hex::encode(sha256.finalize()) })
}

/// The names of a folder's entries (`readdir(path)`), or none when it cannot be read.
pub fn names(path: &Path) -> Vec<String> {
    std::fs::read_dir(path)
        .map(|entries| entries.filter_map(|entry| entry.ok()).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

/// The folders among a folder's entries (`readdir(path, { withFileTypes: true })` with `isDirectory()`), or none when
/// it cannot be read.
pub fn folder_names(path: &Path) -> Vec<String> {
    std::fs::read_dir(path)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// `stat(path).mtimeMs`, or `None`.
pub fn modified_ms(path: &Path) -> Option<f64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(system_time_ms(modified))
}

/// Milliseconds since 1970 of a time (negative before).
pub fn system_time_ms(time: std::time::SystemTime) -> f64 {
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(after) => after.as_secs_f64() * 1000.0,
        Err(before) => -(before.duration().as_secs_f64() * 1000.0),
    }
}

/// `Date.now()`.
pub fn now_ms() -> f64 {
    system_time_ms(std::time::SystemTime::now())
}

/// `join(root, ...relative.split("/"))`.
pub fn join_relative(root: &Path, relative: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in relative.split('/') {
        path.push(part);
    }
    path
}

/// Four random bytes as hex (`randomBytes(4).toString("hex")`).
pub fn random_hex() -> String {
    hex::encode(rand::random::<[u8; 4]>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_fail_like_node() {
        let folder = tempfile::tempdir().unwrap();
        let missing = folder.path().join("missing");
        let error = read_text(&missing).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("ENOENT"));
        assert!(error.message.starts_with("ENOENT: no such file or directory, open '"), "{}", error.message);
        rm_rf(&missing).unwrap();
        write_file(&missing, b"abc", None).unwrap();
        assert_eq!(sha256_file(&missing).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let tree = folder.path().join("tree");
        mkdir_p(&tree.join("a/b")).unwrap();
        write_file(&tree.join("a/b/c"), b"x", None).unwrap();
        copy_tree(&tree, &folder.path().join("copy")).unwrap();
        assert_eq!(read_text(&folder.path().join("copy/a/b/c")).unwrap(), "x");
        rm_rf(&tree).unwrap();
        assert!(!exists(&tree));
    }
}
