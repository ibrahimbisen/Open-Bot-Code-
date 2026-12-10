//! File writes with the errors of Node's `fs/promises`: `writeFileAtomically` and `writeJsonFileAtomically` of
//! `src/backend/atomic-json-file.ts`. A failed write throws the Node error (`EACCES: permission denied, open
//! '<path>.<uuid>.tmp'`, reference `errno/EACCES`), as the handlers that rethrow its cause show it.
use std::io::Write;
use std::path::Path;

use serde_json::Value;

use crate::error::{ChannelError, Thrown};

/// The libuv code and text of an I/O error (`ENOENT: no such file or directory`).
pub fn node_error_code(error: &std::io::Error) -> (&'static str, &'static str) {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        ErrorKind::AlreadyExists => ("EEXIST", "file already exists"),
        ErrorKind::NotADirectory => ("ENOTDIR", "not a directory"),
        ErrorKind::IsADirectory => ("EISDIR", "illegal operation on a directory"),
        ErrorKind::DirectoryNotEmpty => ("ENOTEMPTY", "directory not empty"),
        ErrorKind::ReadOnlyFilesystem => ("EROFS", "read-only file system"),
        ErrorKind::StorageFull => ("ENOSPC", "no space left on device"),
        ErrorKind::ResourceBusy => ("EBUSY", "resource busy or locked"),
        ErrorKind::InvalidFilename => ("ENAMETOOLONG", "name too long"),
        ErrorKind::CrossesDevices => ("EXDEV", "cross-device link not permitted"),
        ErrorKind::TooManyLinks => ("EMLINK", "too many links"),
        ErrorKind::Interrupted => ("EINTR", "interrupted system call"),
        ErrorKind::OutOfMemory => ("ENOMEM", "not enough memory"),
        _ => match error.raw_os_error() {
            Some(40) if cfg!(target_os = "linux") => ("ELOOP", "too many symbolic links encountered"),
            Some(62) if cfg!(target_os = "macos") => ("ELOOP", "too many symbolic links encountered"),
            Some(1) if cfg!(unix) => ("EPERM", "operation not permitted"),
            _ => ("EIO", "i/o error"),
        },
    }
}

/// A Node file system error: `<CODE>: <text>, <syscall>` and ` '<path>'` (and ` -> '<to>'` for a rename), with the
/// `code` field that gives the reference `errno/<CODE>`.
pub fn io_error(error: &std::io::Error, syscall: &str, path: Option<&Path>, to: Option<&Path>) -> ChannelError {
    let (code, text) = node_error_code(error);
    let mut message = format!("{code}: {text}, {syscall}");
    if let Some(path) = path {
        message.push_str(&format!(" '{}'", path.display()));
    }
    if let Some(to) = to {
        message.push_str(&format!(" -> '{}'", to.display()));
    }
    ChannelError::thrown(&Thrown { message: &message, code: Some(code), ..Thrown::default() })
}

/// `writeJsonFileAtomically(path, value)`: `${JSON.stringify(value)}\n`.
pub fn write_json_file(path: &Path, value: &Value) -> Result<(), ChannelError> {
    let text = format!("{}\n", crate::js::stringify(value));
    write_file_atomically(path, text.as_bytes())
}

/// `writeFileAtomically(path, content)`: `<path>.<uuid>.tmp` (mode 0600), written and flushed, then renamed over the
/// file; the temporary file is removed when a step fails. On Windows the shared writer of the services runs (it tries a
/// rename again while the target is held, then writes in place), and a failure reports the temporary file's `open`.
pub fn write_file_atomically(path: &Path, content: &[u8]) -> Result<(), ChannelError> {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let temporary = std::path::PathBuf::from(name);
    if cfg!(windows) {
        return codebot_services::fsutil::write_bytes_atomically(path, content, false)
            .map_err(|error| io_error(&error, "open", Some(&temporary), None));
    }
    let result = write_and_rename(&temporary, path, content);
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn write_and_rename(temporary: &Path, path: &Path, content: &[u8]) -> Result<(), ChannelError> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(temporary).map_err(|error| io_error(&error, "open", Some(temporary), None))?;
    file.write_all(content).map_err(|error| io_error(&error, "write", None, None))?;
    file.sync_all().map_err(|error| io_error(&error, "fsync", None, None))?;
    drop(file);
    std::fs::rename(temporary, path).map_err(|error| io_error(&error, "rename", Some(temporary), Some(path)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_json_file_is_written_whole_or_fails_as_node_fails() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.json");
        write_json_file(&path, &json!({ "version": 1, "x": [1.5, 2] })).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"version\":1,\"x\":[1.5,2]}\n");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        let missing = folder.path().join("no/a.json");
        let error = write_json_file(&missing, &json!({ "version": 1 })).unwrap_err();
        assert!(error.message.starts_with(&format!("ENOENT: no such file or directory, open '{}.", missing.display())));
        assert!(error.message.ends_with(".tmp'"));
        assert_eq!(error.reference.as_deref(), Some("errno/ENOENT"));
    }
}
