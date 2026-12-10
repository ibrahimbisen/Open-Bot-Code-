//! The failures of this crate, in the shape that reaches the renderer: the `Error` message that Electron main throws
//! and the reference that `errorReference` (packages/user-errors) finds for it (`Error[ref:<reference>]: ...`).
use crate::texts;
use std::io::ErrorKind;

/// A failed operation: what `runCauseEffect` throws in Electron.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    /// The reference of `errorReference` (`errno/ENOENT`, `error/CredentialFileTooLarge`, ...), when there is one.
    pub reference: Option<String>,
    /// The Node error code (`ENOENT`, ...) of a system error.
    pub code: Option<String>,
    /// A `stderr` of a failed child process, for the disk full and processor checks.
    pub stderr: Option<String>,
    /// The child process ended because of `SIGILL`.
    pub illegal_instruction: bool,
    /// The failure is an `AbortError` (the operation was cancelled).
    pub aborted: bool,
    /// A wrapped failure (`new Error(message, { cause })`).
    pub cause: Option<Box<Failure>>,
}

impl Failure {
    /// `new Error(message)`.
    pub fn message(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            reference: None,
            code: None,
            stderr: None,
            illegal_instruction: false,
            aborted: false,
            cause: None,
        }
    }

    /// `new Error(sourceText(key))`.
    pub fn text(key: &str) -> Self {
        Self::message(texts::text(key))
    }

    /// `new Error(sourceText(key, params))`.
    pub fn text_with(key: &str, params: &[(&str, String)]) -> Self {
        Self::message(texts::text_with(key, params))
    }

    /// An error of a class with its own name (`errorReference`: `error/<name>`).
    pub fn named(name: &str, message: impl Into<String>) -> Self {
        Self { reference: Some(format!("error/{name}")), ..Self::message(message) }
    }

    /// The error's `name`: the class of a named error, else `Error`.
    pub fn name(&self) -> &str {
        self.reference.as_deref().and_then(|reference| reference.strip_prefix("error/")).unwrap_or("Error")
    }

    /// `new DOMException("The operation was aborted.", "AbortError")`.
    pub fn aborted() -> Self {
        Self { aborted: true, ..Self::named("AbortError", "The operation was aborted.") }
    }

    /// `new Error(message, { cause })`.
    pub fn caused(message: impl Into<String>, cause: Failure) -> Self {
        let reference = cause.reference.clone();
        Self { reference, cause: Some(Box::new(cause)), ..Self::message(message) }
    }

    /// A Node system error of `syscall` on `path` (`ENOENT: no such file or directory, open '/x'`).
    pub fn io(error: &std::io::Error, syscall: &str, path: Option<&std::path::Path>) -> Self {
        let code = node_code(error);
        let description = node_description(&code, error);
        let message = match path {
            Some(path) => format!("{code}: {description}, {syscall} '{}'", path.display()),
            None => format!("{code}: {description}, {syscall}"),
        };
        Self { reference: Some(format!("errno/{code}")), code: Some(code), ..Self::message(message) }
    }

    /// A child process that did not start (`spawn <file> ENOENT`).
    pub fn spawn(error: &std::io::Error, file: &std::path::Path) -> Self {
        let code = node_code(error);
        let message = format!("spawn {} {code}", file.display());
        Self { reference: Some(format!("errno/{code}")), code: Some(code), ..Self::message(message) }
    }

    /// This failure or one of its causes (up to three levels, as Electron) is a full disk.
    pub fn disk_full(&self) -> bool {
        fn check(failure: &Failure, depth: u8) -> bool {
            static DISK_FULL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
            let pattern = DISK_FULL.get_or_init(|| {
                regex::Regex::new(r"(?i)no space left on device|not enough space on the disk").expect("disk full pattern")
            });
            matches!(failure.code.as_deref(), Some("ENOSPC" | "EDQUOT"))
                || pattern.is_match(&failure.message)
                || failure.stderr.as_deref().is_some_and(|stderr| pattern.is_match(stderr))
                || (depth < 3 && failure.cause.as_deref().is_some_and(|cause| check(cause, depth + 1)))
        }
        check(self, 0)
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

impl From<codebot_app_services::ServiceError> for Failure {
    fn from(error: codebot_app_services::ServiceError) -> Self {
        Failure { reference: error.reference, ..Failure::message(error.message) }
    }
}

impl From<Failure> for codebot_app_services::ServiceError {
    fn from(failure: Failure) -> Self {
        codebot_app_services::ServiceError { message: failure.message, reference: failure.reference }
    }
}

impl From<Failure> for codebot_bridge::protocol::RpcError {
    fn from(failure: Failure) -> Self {
        codebot_app_services::ServiceError::from(failure).into()
    }
}

/// The Node (libuv) code of an I/O error.
pub fn node_code(error: &std::io::Error) -> String {
    if let Some(code) = error.raw_os_error().and_then(errno_name) {
        return code.to_owned();
    }
    match error.kind() {
        ErrorKind::NotFound => "ENOENT",
        ErrorKind::PermissionDenied => "EACCES",
        ErrorKind::AlreadyExists => "EEXIST",
        ErrorKind::DirectoryNotEmpty => "ENOTEMPTY",
        ErrorKind::StorageFull => "ENOSPC",
        ErrorKind::ResourceBusy => "EBUSY",
        ErrorKind::IsADirectory => "EISDIR",
        ErrorKind::NotADirectory => "ENOTDIR",
        ErrorKind::ReadOnlyFilesystem => "EROFS",
        ErrorKind::CrossesDevices => "EXDEV",
        ErrorKind::InvalidInput => "EINVAL",
        ErrorKind::TimedOut => "ETIMEDOUT",
        _ => "EIO",
    }
    .to_owned()
}

#[cfg(unix)]
fn errno_name(errno: i32) -> Option<&'static str> {
    use nix::errno::Errno;
    Some(match Errno::from_raw(errno) {
        Errno::ENOENT => "ENOENT",
        Errno::EACCES => "EACCES",
        Errno::EPERM => "EPERM",
        Errno::EEXIST => "EEXIST",
        Errno::ENOTEMPTY => "ENOTEMPTY",
        Errno::ENOSPC => "ENOSPC",
        Errno::EDQUOT => "EDQUOT",
        Errno::EBUSY => "EBUSY",
        Errno::EISDIR => "EISDIR",
        Errno::ENOTDIR => "ENOTDIR",
        Errno::EROFS => "EROFS",
        Errno::EXDEV => "EXDEV",
        Errno::EINVAL => "EINVAL",
        Errno::EMFILE => "EMFILE",
        Errno::ELOOP => "ELOOP",
        Errno::ENAMETOOLONG => "ENAMETOOLONG",
        Errno::EIO => "EIO",
        Errno::ETXTBSY => "ETXTBSY",
        Errno::ETIMEDOUT => "ETIMEDOUT",
        _ => return None,
    })
}

#[cfg(windows)]
fn errno_name(errno: i32) -> Option<&'static str> {
    Some(match errno {
        2 | 3 => "ENOENT",
        5 => "EPERM",
        32 | 33 => "EBUSY",
        80 | 183 => "EEXIST",
        112 => "ENOSPC",
        145 => "ENOTEMPTY",
        17 => "EXDEV",
        _ => return None,
    })
}

#[cfg(not(any(unix, windows)))]
fn errno_name(_errno: i32) -> Option<&'static str> {
    None
}

pub fn node_description(code: &str, error: &std::io::Error) -> String {
    let known = match code {
        "ENOENT" => "no such file or directory",
        "EACCES" => "permission denied",
        "EPERM" => "operation not permitted",
        "EEXIST" => "file already exists",
        "ENOTEMPTY" => "directory not empty",
        "ENOSPC" => "no space left on device",
        "EDQUOT" => "disk quota exceeded",
        "EBUSY" => "resource busy or locked",
        "EISDIR" => "illegal operation on a directory",
        "ENOTDIR" => "not a directory",
        "EROFS" => "read-only file system",
        "EXDEV" => "cross-device link not permitted",
        "EINVAL" => "invalid argument",
        "EMFILE" => "too many open files",
        "ELOOP" => "too many symbolic links encountered",
        "ENAMETOOLONG" => "name too long",
        "EIO" => "i/o error",
        "ETXTBSY" => "text file is busy",
        "ETIMEDOUT" => "connection timed out",
        _ => "",
    };
    if known.is_empty() { error.to_string() } else { known.to_owned() }
}

pub type Result<T, E = Failure> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_errors_read_as_node_errors() {
        let error = std::io::Error::from_raw_os_error(2);
        let failure = Failure::io(&error, "open", Some(std::path::Path::new("/x")));
        assert_eq!(failure.message, "ENOENT: no such file or directory, open '/x'");
        assert_eq!(failure.reference.as_deref(), Some("errno/ENOENT"));
        assert!(!failure.disk_full());
        #[cfg(unix)]
        assert!(Failure::io(&std::io::Error::from_raw_os_error(nix::errno::Errno::ENOSPC as i32), "write", None).disk_full());
        let wrapped = Failure::caused("outer", Failure { stderr: Some("No space left on device".into()), ..Failure::message("x") });
        assert!(wrapped.disk_full());
    }
}
