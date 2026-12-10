//! A failed call of a `prefs` channel, as the renderer sees it. Electron main sends the message of the error that the
//! handler threw, and the reference that `errorReference` (packages/user-errors/src/reference.ts) finds for it
//! (`withReference` in src/main/trusted-ipc.ts). The Tauri shell reads the reference from `data.reference`
//! (`contract::rejection`). The fixed texts of these handlers carry no reference (the fixtures record it); a Node file
//! system error carries `errno/<CODE>`, a `node:sqlite` error `errno/ERR_SQLITE_ERROR`.
use std::path::Path;

use codebot_bridge::protocol::{RpcError, code};
use serde_json::json;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    pub reference: Option<String>,
    /// A payload that the decoder refused (`INVALID_PARAMS`); every other failure is `INTERNAL`. The renderer sees only
    /// the message and the reference.
    pub invalid: bool,
}

pub type Outcome<T> = Result<T, Failure>;

impl Failure {
    /// `new Error(message)` with a fixed text.
    pub fn text(message: impl Into<String>) -> Self {
        Self { message: message.into(), reference: None, invalid: false }
    }

    /// The error of a payload decoder.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self { invalid: true, ..Self::text(message) }
    }

    pub fn with_reference(message: impl Into<String>, reference: impl Into<String>) -> Self {
        Self { message: message.into(), reference: Some(reference.into()), invalid: false }
    }

    /// A Node file system error: `<CODE>: <text>, <syscall> '<path>'`, reference `errno/<CODE>`.
    pub fn io(error: &std::io::Error, syscall: &str, path: &Path) -> Self {
        let (code, text) = node_error_code(error);
        Self::with_reference(format!("{code}: {text}, {syscall} '{}'", path.display()), format!("errno/{code}"))
    }

    /// The same for a call without a path (`read` and `write` of an open file).
    pub fn io_bare(error: &std::io::Error, syscall: &str) -> Self {
        let (code, text) = node_error_code(error);
        Self::with_reference(format!("{code}: {text}, {syscall}"), format!("errno/{code}"))
    }

    /// `rename(from, to)`: `<CODE>: <text>, rename '<from>' -> '<to>'`.
    pub fn io_rename(error: &std::io::Error, from: &Path, to: &Path) -> Self {
        let (code, text) = node_error_code(error);
        Self::with_reference(
            format!("{code}: {text}, rename '{}' -> '{}'", from.display(), to.display()),
            format!("errno/{code}"),
        )
    }

    /// A failed `node:sqlite` statement (`code: "ERR_SQLITE_ERROR"`).
    pub fn sqlite(error: &rusqlite::Error) -> Self {
        let message = match error {
            rusqlite::Error::SqliteFailure(_, Some(text)) => text.clone(),
            rusqlite::Error::SqliteFailure(failure, None) => failure.to_string(),
            other => other.to_string(),
        };
        Self::with_reference(message, "errno/ERR_SQLITE_ERROR")
    }

    pub fn into_rpc(self) -> RpcError {
        let mut error = RpcError::new(if self.invalid { code::INVALID_PARAMS } else { code::INTERNAL }, self.message);
        if let Some(reference) = self.reference {
            error.data = Some(json!({ "reference": reference }));
        }
        error
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

impl From<Failure> for RpcError {
    fn from(failure: Failure) -> Self {
        failure.into_rpc()
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_messages_and_references() {
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let failure = Failure::io(&denied, "open", Path::new("/x/a.json"));
        assert_eq!(failure.message, "EACCES: permission denied, open '/x/a.json'");
        assert_eq!(failure.reference.as_deref(), Some("errno/EACCES"));
        let rpc = failure.into_rpc();
        assert_eq!(rpc.code, code::INTERNAL);
        assert_eq!(rpc.data, Some(json!({ "reference": "errno/EACCES" })));
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(
            Failure::io_rename(&missing, Path::new("/a"), Path::new("/b")).message,
            "ENOENT: no such file or directory, rename '/a' -> '/b'"
        );
        assert_eq!(Failure::io_bare(&missing, "read").message, "ENOENT: no such file or directory, read");
        let invalid = Failure::invalid("Invalid agent request.").into_rpc();
        assert_eq!((invalid.code, invalid.data), (code::INVALID_PARAMS, None));
    }
}
