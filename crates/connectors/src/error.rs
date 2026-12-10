use codebot_bridge::protocol::RpcError;
use regex::Regex;
use serde_json::json;
use std::path::Path;
use std::sync::LazyLock;

pub const FAILED: i64 = -32000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnError {
    pub message: String,
    pub reference: Option<String>,
}

impl ConnError {
    pub fn new(message: impl Into<String>) -> Self {
        let message = message.into();
        let reference = message_reference(&message);
        Self { message, reference }
    }

    pub fn text(key: &str) -> Self {
        Self::new(crate::text::text(key))
    }

    pub fn text_with(key: &str, values: &[(&str, &str)]) -> Self {
        Self::new(crate::text::text_with(key, values))
    }

    pub fn named(name: &str, message: impl Into<String>) -> Self {
        let message = message.into();
        let reference = message_reference(&message).or_else(|| reference_from(&["error", name]));
        Self { message, reference }
    }

    pub fn io(error: &std::io::Error, syscall: &str, path: Option<&Path>) -> Self {
        let message = node_io_message(error, syscall, path);
        match errno(error) {
            Some((code, _)) => Self { reference: code_reference(code), message },
            None => Self::new(message),
        }
    }

    pub fn rpc(&self) -> RpcError {
        let mut error = RpcError::new(FAILED, self.message.clone());
        if let Some(reference) = &self.reference {
            error.data = Some(json!({ "reference": reference }));
        }
        error
    }
}

impl std::fmt::Display for ConnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConnError {}

impl From<ConnError> for RpcError {
    fn from(error: ConnError) -> Self {
        error.rpc()
    }
}

pub fn invalid(message: impl Into<String>) -> ConnError {
    ConnError::new(message)
}

static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z][a-z0-9_-]{0,15}(?:/[A-Za-z0-9_.-]{1,40}){1,3}$").expect("reference regex")
});
static REFERENCE_PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.-]{1,40}$").expect("part regex"));
static REFERENCE_CARRIER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|\s)(?:[A-Z][A-Za-z0-9_]*)?Error\[ref:([^\]\s]{1,64})\]:").expect("carrier regex")
});
static REMOTE_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Error invoking remote method '[^']+':\s*").expect("remote prefix regex"));
static ERROR_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[A-Z][A-Za-z0-9_]*)?Error(?:\[ref:[^\]\s]*\])?:\s*").expect("error prefix regex")
});
static ERRNO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[a-z]+\s+)?(E[A-Z_]+)").expect("errno regex"));
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u:\b)(SQLITE_[A-Z_]+|ERR_[A-Z_]+|E(?:CONN|NOT|AI_|TIMEDOUT)[A-Z_]*)(?-u:\b)").expect("token regex")
});
static HTTP_STATUS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:HTTP )?([1-5][0-9][0-9])").expect("http regex"));
static NETWORK_MESSAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:TypeError: )?(?:Failed to fetch|fetch failed|Network request failed|Load failed|NetworkError when attempting to fetch resource\.)$")
        .expect("network regex")
});

pub fn safe_reference(value: &str) -> bool {
    (3..=64).contains(&value.chars().count()) && REFERENCE.is_match(value)
}

pub fn reference_from(parts: &[&str]) -> Option<String> {
    let safe: Vec<&str> = parts.iter().copied().filter(|part| REFERENCE_PART.is_match(part)).collect();
    if safe.is_empty() {
        return None;
    }
    let joined = safe.join("/");
    safe_reference(&joined).then_some(joined)
}

pub fn code_reference(code: &str) -> Option<String> {
    let sqlite = code.strip_prefix("SQLITE_").is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_uppercase() || c == '_'));
    if sqlite {
        return reference_from(&["sqlite", code]);
    }
    let all_upper = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_uppercase() || c == '_');
    let errno = (code.starts_with('E') && all_upper(&code[1..])) || code.strip_prefix("ERR_").is_some_and(all_upper);
    if errno {
        return reference_from(&["errno", code]);
    }
    reference_from(&["code", code])
}

pub fn normalize_message(raw: &str) -> String {
    let mut text = codebot_catalog::skills::js_trim(raw);
    loop {
        if let Some(found) = REMOTE_PREFIX.find(text) {
            text = &text[found.end()..];
            continue;
        }
        if ["TypeError:", "SyntaxError:", "ReferenceError:", "RangeError:"].iter().any(|name| text.starts_with(name)) {
            break;
        }
        match ERROR_PREFIX.find(text) {
            Some(found) if found.end() > 0 => text = &text[found.end()..],
            _ => break,
        }
    }
    text.to_owned()
}

pub fn errno_code(message: &str) -> Option<&str> {
    let found = ERRNO.captures(message)?;
    let code = found.get(1)?;
    let next = message[code.end()..].chars().next();
    match next {
        None => Some(code.as_str()),
        Some(c) if c == ':' || c.is_whitespace() => Some(code.as_str()),
        _ => None,
    }
}

pub fn message_reference(raw: &str) -> Option<String> {
    if let Some(carried) = REFERENCE_CARRIER.captures(raw).and_then(|found| found.get(1)) {
        if safe_reference(carried.as_str()) {
            return Some(carried.as_str().to_owned());
        }
    }
    let message = normalize_message(raw);
    let token = errno_code(&message).map(str::to_owned).or_else(|| TOKEN.captures(&message).map(|found| found[1].to_owned()));
    if let Some(token) = token {
        return code_reference(&token);
    }
    if let Some(found) = HTTP_STATUS.captures(&message) {
        let rest = &message[found.get(0).map_or(0, |m| m.end())..];
        let boundary = rest.chars().next().is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
        if boundary || rest.starts_with(':') {
            return reference_from(&["http", &found[1]]);
        }
    }
    if NETWORK_MESSAGE.is_match(&message) {
        return Some("network/fetch".to_owned());
    }
    None
}

pub fn errno(error: &std::io::Error) -> Option<(&'static str, &'static str)> {
    use std::io::ErrorKind as Kind;
    #[cfg(unix)]
    if let Some(raw) = error.raw_os_error() {
        if let Some(found) = unix_errno(raw) {
            return Some(found);
        }
    }
    Some(match error.kind() {
        Kind::NotFound => ("ENOENT", "no such file or directory"),
        Kind::PermissionDenied => ("EACCES", "permission denied"),
        Kind::AlreadyExists => ("EEXIST", "file already exists"),
        Kind::IsADirectory => ("EISDIR", "illegal operation on a directory"),
        Kind::NotADirectory => ("ENOTDIR", "not a directory"),
        Kind::DirectoryNotEmpty => ("ENOTEMPTY", "directory not empty"),
        Kind::ReadOnlyFilesystem => ("EROFS", "read-only file system"),
        Kind::StorageFull => ("ENOSPC", "no space left on device"),
        Kind::InvalidInput => ("EINVAL", "invalid argument"),
        Kind::CrossesDevices => ("EXDEV", "cross-device link not permitted"),
        Kind::Interrupted => ("EINTR", "interrupted system call"),
        Kind::OutOfMemory => ("ENOMEM", "not enough memory"),
        Kind::InvalidFilename => ("ENAMETOOLONG", "name too long"),
        _ => return None,
    })
}

#[cfg(unix)]
fn unix_errno(raw: i32) -> Option<(&'static str, &'static str)> {
    use nix::errno::Errno;
    Some(match Errno::from_raw(raw) {
        Errno::EPERM => ("EPERM", "operation not permitted"),
        Errno::ENOENT => ("ENOENT", "no such file or directory"),
        Errno::EIO => ("EIO", "i/o error"),
        Errno::EACCES => ("EACCES", "permission denied"),
        Errno::EBUSY => ("EBUSY", "resource busy or locked"),
        Errno::EEXIST => ("EEXIST", "file already exists"),
        Errno::EXDEV => ("EXDEV", "cross-device link not permitted"),
        Errno::ENOTDIR => ("ENOTDIR", "not a directory"),
        Errno::EISDIR => ("EISDIR", "illegal operation on a directory"),
        Errno::EINVAL => ("EINVAL", "invalid argument"),
        Errno::EMFILE => ("EMFILE", "too many open files"),
        Errno::ENFILE => ("ENFILE", "file table overflow"),
        Errno::EFBIG => ("EFBIG", "file too large"),
        Errno::ENOSPC => ("ENOSPC", "no space left on device"),
        Errno::EROFS => ("EROFS", "read-only file system"),
        Errno::ENAMETOOLONG => ("ENAMETOOLONG", "name too long"),
        Errno::ENOTEMPTY => ("ENOTEMPTY", "directory not empty"),
        Errno::ELOOP => ("ELOOP", "too many symbolic links encountered"),
        Errno::EDQUOT => ("EDQUOT", "disk quota exceeded"),
        Errno::ETXTBSY => ("ETXTBSY", "text file is busy"),
        Errno::EAGAIN => ("EAGAIN", "resource temporarily unavailable"),
        Errno::ENOMEM => ("ENOMEM", "not enough memory"),
        Errno::EINTR => ("EINTR", "interrupted system call"),
        _ => return None,
    })
}

pub fn node_io_message(error: &std::io::Error, syscall: &str, path: Option<&Path>) -> String {
    match errno(error) {
        Some((code, text)) => match path {
            Some(path) => format!("{code}: {text}, {syscall} '{}'", path.display()),
            None => format!("{code}: {text}, {syscall}"),
        },
        None => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_follow_error_reference() {
        assert_eq!(message_reference("This item is no longer in the Vault."), None);
        assert_eq!(message_reference("EACCES: permission denied, open '/x'").as_deref(), Some("errno/EACCES"));
        assert_eq!(message_reference("Error: ENOENT: no such file").as_deref(), Some("errno/ENOENT"));
        assert_eq!(message_reference("read ECONNRESET").as_deref(), Some("errno/ECONNRESET"));
        assert_eq!(message_reference("failed with getaddrinfo ENOTFOUND x").as_deref(), Some("errno/ENOTFOUND"));
        assert_eq!(message_reference("HTTP 503: down").as_deref(), Some("http/503"));
        assert_eq!(message_reference("404").as_deref(), Some("http/404"));
        assert_eq!(message_reference("4045 things"), None);
        assert_eq!(message_reference("fetch failed").as_deref(), Some("network/fetch"));
        assert_eq!(message_reference("TypeError: Failed to fetch").as_deref(), Some("network/fetch"));
        assert_eq!(message_reference("x FooError[ref:http/429]: y").as_deref(), Some("http/429"));
        assert_eq!(message_reference("Enter a password."), None);
        assert_eq!(message_reference("Enter an API key."), None);
        assert_eq!(message_reference("SQLITE_BUSY: database is locked").as_deref(), Some("sqlite/SQLITE_BUSY"));
        assert_eq!(message_reference("ERR_INVALID_ARG_TYPE thing").as_deref(), Some("errno/ERR_INVALID_ARG_TYPE"));
    }

    #[test]
    fn prefixes_are_removed_like_normalize_message() {
        assert_eq!(normalize_message("  Error invoking remote method 'a:b': Error: x "), "x");
        assert_eq!(normalize_message("FooError[ref:a/b]: y"), "y");
        assert_eq!(normalize_message("TypeError: z"), "TypeError: z");
        assert_eq!(normalize_message("Error: Error: w"), "w");
    }

    #[test]
    fn named_errors_get_an_error_reference() {
        assert_eq!(ConnError::named("AbortError", "This operation was aborted").reference.as_deref(), Some("error/AbortError"));
        assert_eq!(ConnError::new("plain").reference, None);
    }

    #[test]
    fn io_errors_read_like_node() {
        let error = std::io::Error::from(std::io::ErrorKind::NotFound);
        let made = ConnError::io(&error, "open", Some(Path::new("/x/y")));
        assert_eq!(made.message, "ENOENT: no such file or directory, open '/x/y'");
        assert_eq!(made.reference.as_deref(), Some("errno/ENOENT"));
        let rpc = made.rpc();
        assert_eq!(rpc.data, Some(json!({ "reference": "errno/ENOENT" })));
    }
}
