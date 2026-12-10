//! A failed app channel call, as the renderer sees it. Electron main sends the error's message, plus a reference when
//! `errorReference` (packages/user-errors/src/reference.ts) finds one (`withReference` in src/main/trusted-ipc.ts). The
//! Tauri shell reads the reference from `data.reference` (`contract::rejection`).
use codebot_bridge::protocol::RpcError;
use serde_json::json;

/// The JSON-RPC code of a failed app channel call (the shell uses only the message and the reference).
pub const FAILED: i64 = -32000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    pub reference: Option<String>,
}

pub type Outcome<T> = Result<T, Failure>;

impl Failure {
    /// `new Error(message)`: the reference is what `errorReference` reads from the text alone.
    pub fn text(message: impl Into<String>) -> Self {
        let message = message.into();
        let reference = message_reference(&message);
        Self { message, reference }
    }

    /// An error that carries its own reference (a Node error with a `code`, a tagged error).
    pub fn with_reference(message: impl Into<String>, reference: impl Into<String>) -> Self {
        Self { message: message.into(), reference: Some(reference.into()) }
    }

    /// A failed statement of the database (`node:sqlite` errors carry the code `ERR_SQLITE_ERROR`).
    pub fn sqlite(message: impl Into<String>) -> Self {
        Self::with_reference(message, "errno/ERR_SQLITE_ERROR")
    }
}

impl From<Failure> for RpcError {
    fn from(failure: Failure) -> Self {
        let mut error = RpcError::new(FAILED, failure.message);
        if let Some(reference) = failure.reference {
            error.data = Some(json!({ "reference": reference }));
        }
        error
    }
}

impl From<codebot_db::schema::DbError> for Failure {
    fn from(error: codebot_db::schema::DbError) -> Self {
        let message = error.to_string();
        if codebot_db::endpoints::sqlite_code(&error).is_some() { Failure::sqlite(message) } else { Failure::text(message) }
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
        ErrorKind::AddrInUse => ("EADDRINUSE", "address already in use"),
        ErrorKind::AddrNotAvailable => ("EADDRNOTAVAIL", "address not available"),
        _ => ("EIO", "i/o error"),
    }
}

/// The message-only part of `errorReference`: an errno, SQLite or Node error code in the text, an HTTP status at its
/// start, or a failed fetch.
pub fn message_reference(message: &str) -> Option<String> {
    let text = normalize(message);
    if let Some(code) = errno_code(&text).or_else(|| code_token(&text)) {
        return code_reference(&code);
    }
    let status = text.strip_prefix("HTTP ").unwrap_or(&text);
    let digits: String = status.chars().take(3).collect();
    if digits.len() == 3
        && digits.chars().all(|c| c.is_ascii_digit())
        && ('1'..='5').contains(&digits.chars().next().unwrap_or('0'))
    {
        let after = status[3..].chars().next();
        if after.is_none_or(|c| c == ':' || !(c.is_alphanumeric() || c == '_')) {
            return Some(format!("http/{digits}"));
        }
    }
    let network = [
        "failed to fetch",
        "fetch failed",
        "network request failed",
        "load failed",
        "networkerror when attempting to fetch resource.",
    ];
    let bare = text.strip_prefix("TypeError: ").unwrap_or(&text).to_lowercase();
    if network.contains(&bare.as_str()) {
        return Some("network/fetch".to_owned());
    }
    None
}

/// `normalizeMessage`: the text without `Error: ` style prefixes.
fn normalize(message: &str) -> String {
    let mut text = message.trim();
    loop {
        let before = text;
        if let Some(rest) = text.strip_prefix("Error invoking remote method '")
            && let Some(end) = rest.find("':")
        {
            text = rest[end + 2..].trim_start();
        }
        if let Some(colon) = text.find(':') {
            let head = &text[..colon];
            let is_prefix = head.ends_with("Error")
                && !["TypeError", "SyntaxError", "ReferenceError", "RangeError"].contains(&head)
                && head.chars().next().is_some_and(|c| c.is_ascii_uppercase() || head == "Error")
                && head.chars().all(|c| c.is_alphanumeric() || c == '_');
            let carried = head.starts_with("Error[ref:") && head.ends_with(']');
            if is_prefix || carried {
                text = text[colon + 1..].trim_start();
            }
        }
        if before == text {
            return text.to_owned();
        }
    }
}

/// `errnoCode`: `^(?:[a-z]+\s+)?(E[A-Z_]+)(?=[:\s]|$)`.
fn errno_code(text: &str) -> Option<String> {
    let mut rest = text;
    let lead: String = rest.chars().take_while(char::is_ascii_lowercase).collect();
    if !lead.is_empty() {
        let after = &rest[lead.len()..];
        let spaces = after.len() - after.trim_start().len();
        if spaces > 0 {
            rest = &after[spaces..];
        }
    }
    let code: String = rest.chars().take_while(|c| c.is_ascii_uppercase() || *c == '_').collect();
    if code.len() < 2 || !code.starts_with('E') {
        return None;
    }
    match rest[code.len()..].chars().next() {
        None => Some(code),
        Some(c) if c == ':' || c.is_whitespace() => Some(code),
        _ => None,
    }
}

/// `\b(SQLITE_[A-Z_]+|ERR_[A-Z_]+|E(?:CONN|NOT|AI_|TIMEDOUT)[A-Z_]*)\b`.
fn code_token(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    for start in 0..bytes.len() {
        if start > 0 && word(bytes[start - 1]) {
            continue;
        }
        let token: String =
            text[start..].chars().take_while(|c| c.is_ascii_uppercase() || *c == '_' || c.is_ascii_digit()).collect();
        let end = start + token.len();
        if end < bytes.len() && word(bytes[end]) {
            continue;
        }
        let upper: String = token.chars().take_while(|c| c.is_ascii_uppercase() || *c == '_').collect();
        if upper.len() != token.len() {
            continue;
        }
        let matched = (upper.starts_with("SQLITE_") && upper.len() > 7)
            || (upper.starts_with("ERR_") && upper.len() > 4)
            || ["ECONN", "ENOT", "EAI_", "ETIMEDOUT"].iter().any(|prefix| upper.starts_with(prefix));
        if matched {
            return Some(upper);
        }
    }
    None
}

/// `codeReference`.
fn code_reference(code: &str) -> Option<String> {
    let family = if code.starts_with("SQLITE_") {
        "sqlite"
    } else if (code.starts_with('E') && code.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
        || code.starts_with("ERR_")
    {
        "errno"
    } else {
        "code"
    };
    let reference = format!("{family}/{code}");
    (code.len() <= 40 && reference.len() <= 64).then_some(reference)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_from_the_text_like_error_reference() {
        assert_eq!(message_reference("This project no longer exists."), None);
        assert_eq!(message_reference("ENOENT: no such file or directory, open '/x'").as_deref(), Some("errno/ENOENT"));
        assert_eq!(message_reference("Error: EACCES: permission denied").as_deref(), Some("errno/EACCES"));
        assert_eq!(message_reference("database is locked SQLITE_BUSY").as_deref(), Some("sqlite/SQLITE_BUSY"));
        assert_eq!(message_reference("HTTP 404").as_deref(), Some("http/404"));
        assert_eq!(message_reference("503: down").as_deref(), Some("http/503"));
        assert_eq!(message_reference("fetch failed").as_deref(), Some("network/fetch"));
        assert_eq!(message_reference("The page limit must be between 1 and 100."), None);
        assert_eq!(message_reference("name is too long."), None);
    }
}
