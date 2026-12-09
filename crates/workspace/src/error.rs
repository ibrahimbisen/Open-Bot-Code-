//! Errors of the workspace services. They map to bridge errors with `data.reason`.
use codebot_bridge::protocol::{RpcError, code};
use serde_json::json;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Outside,
    Missing,
    Kind,
    Name,
    Exists,
    Root,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Outside => "outside",
            Reason::Missing => "missing",
            Reason::Kind => "kind",
            Reason::Name => "name",
            Reason::Exists => "exists",
            Reason::Root => "root",
        }
    }
}

/// English texts of `error.explorer.*` (packages/i18n/src/messages/en/error/explorer.ts).
pub mod text {
    pub const OUTSIDE: &str = "This path is not in the folders of the project.";
    pub const NOT_FOUND: &str = "The file or folder does not exist.";
    pub const ROOT_PROTECTED: &str = "A project folder cannot be renamed or deleted here.";
    pub const INVALID_NAME: &str = "This name is not valid for a file or a folder.";
    pub const NOT_FILE: &str = "This path is not a file.";
    pub const NOT_DIRECTORY: &str = "This path is not a folder.";
    pub const UNKNOWN_AGENT: &str = "The agent of this file tree does not exist.";
    pub const GIT_TIMEOUT: &str = "A Git command took too long and was stopped.";
    pub const GIT_CLOUD_TIMEOUT: &str = "Git took too long in this cloud folder. Some files are only in the cloud, and Git must wait for them to download. Try again, or keep this folder downloaded on this computer.";
}

#[derive(Debug)]
pub enum Error {
    /// A refused operation (`ExplorerRefused` in TS).
    Refused(Reason, String),
    Io(std::io::Error),
    InvalidParams(String),
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn refused(reason: Reason, message: impl Into<String>) -> Self {
        Error::Refused(reason, message.into())
    }
    pub fn outside() -> Self {
        Self::refused(Reason::Outside, text::OUTSIDE)
    }
    pub fn missing() -> Self {
        Self::refused(Reason::Missing, text::NOT_FOUND)
    }
    pub fn not_file() -> Self {
        Self::refused(Reason::Kind, text::NOT_FILE)
    }
    pub fn not_directory() -> Self {
        Self::refused(Reason::Kind, text::NOT_DIRECTORY)
    }
    pub fn is_missing(&self) -> bool {
        matches!(self, Error::Io(e) if is_missing_io(e))
    }
    pub fn is_refused(&self, reason: Reason) -> bool {
        matches!(self, Error::Refused(r, _) if *r == reason)
    }
}

/// ENOENT or ENOTDIR.
pub fn is_missing_io(error: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    if error.kind() == ErrorKind::NotFound {
        return true;
    }
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(20)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Error::Io(error)
    }
}

impl From<Error> for RpcError {
    fn from(error: Error) -> Self {
        match error {
            Error::Refused(reason, message) => {
                let mut e = RpcError::new(code::INTERNAL, message);
                e.data = Some(json!({ "reason": reason.as_str() }));
                e
            }
            Error::Io(error) => RpcError::new(code::INTERNAL, error.to_string()),
            Error::InvalidParams(message) => RpcError::invalid_params(message),
            Error::Other(message) => RpcError::internal(message),
        }
    }
}
