//! Errors of the messaging channels, as Electron main gives them to the renderer.
//!
//! A TypeScript handler throws an `Error` (`runCauseEffect` throws the cause of a `MessagingOperationFailed`);
//! `withReference` (src/main/trusted-ipc.ts) adds the reference of `errorReference`
//! (packages/user-errors/src/reference.ts) when there is one. The Tauri shell makes `Error[ref:<reference>]: <message>`
//! from `data.reference` (`crates/tauri-shell/src/contract.rs` `rejection`). [`AppError`] carries the message, the
//! reference and, for the direct-mode results, the kind of the error.
use codebot_bridge::protocol::{RpcError, code};
use codebot_messaging::direct::DirectErrorCode;
use regex::Regex;
use serde_json::json;
use std::sync::OnceLock;

use crate::texts;

/// What kind of error it is, where a caller reads that (`directFailure` of messaging-direct-results.ts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorKind {
    /// Any other `Error`.
    Failed,
    /// `DirectModeError` (the Rust direct mode refused the tokens, or its vault failed).
    Direct(DirectErrorCode),
    /// `MessagingDirectPlaceRequired`.
    PlaceRequired,
    /// `MessagingDirectUnavailable`.
    DirectUnavailable,
    /// A payload the decoder refused.
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppError {
    pub message: String,
    pub reference: Option<String>,
    pub kind: ErrorKind,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    /// `new Error(message)`: the reference comes from the message rules of `errorReference`.
    pub fn new(message: impl Into<String>) -> Self {
        let message = message.into();
        let reference = message_reference(&message);
        Self { message, reference, kind: ErrorKind::Failed }
    }

    /// An error with an explicit reference (an `Error` with `reference`, `code` or `status`, from another service).
    /// An unsafe reference is dropped, as `safeReference` does.
    pub fn with_reference(message: impl Into<String>, reference: Option<&str>) -> Self {
        let mut error = Self::new(message);
        if let Some(reference) = reference.filter(|reference| safe_reference(reference)) {
            error.reference = Some(reference.to_string());
        }
        error
    }

    /// A payload the decoder refused (`A messaging request is invalid.`, `Workspace id is required.`).
    pub fn invalid(message: impl Into<String>) -> Self {
        Self { kind: ErrorKind::Invalid, ..Self::new(message) }
    }

    /// `error.app.notReady`: the service this call needs does not run in this app yet.
    pub fn not_ready() -> Self {
        Self::new(texts::NOT_READY)
    }

    /// `DirectModeError`: the reference is `error/DirectModeError` (its `name`), as `errorReference` gives it.
    pub fn direct(code: DirectErrorCode, message: impl Into<String>) -> Self {
        Self { kind: ErrorKind::Direct(code), ..Self::named(message, "DirectModeError") }
    }

    /// `MessagingDirectPlaceRequired`.
    pub fn place_required(message: impl Into<String>) -> Self {
        Self { kind: ErrorKind::PlaceRequired, ..Self::named(message, "MessagingDirectPlaceRequired") }
    }

    /// `MessagingDirectUnavailable`.
    pub fn direct_unavailable() -> Self {
        Self { kind: ErrorKind::DirectUnavailable, ..Self::named(texts::DIRECT_UNAVAILABLE, "MessagingDirectUnavailable") }
    }

    /// An `Error` subclass with its own `name`: the message rules first, then `error/<name>`.
    fn named(message: impl Into<String>, name: &str) -> Self {
        let mut error = Self::new(message);
        if error.reference.is_none() {
            error.reference = reference_from(&["error", name]);
        }
        error
    }

    /// A failed file read or write: Node's error code (`EACCES`, ...) gives the reference `errno/<code>`.
    pub fn io(error: &std::io::Error, syscall: &str, path: &std::path::Path) -> Self {
        let code = errno_name(error);
        let message = match code {
            Some(code) => format!("{code}: {}, {syscall} '{}'", errno_text(code), path.display()),
            None => error.to_string(),
        };
        let mut failure = Self::new(message);
        if let Some(code) = code {
            failure.reference = reference_from(&["errno", code]);
        }
        failure
    }

    /// The bridge error: `INVALID_PARAMS` for a refused payload, `INTERNAL` otherwise; the reference in `data`.
    pub fn into_rpc(self) -> RpcError {
        let mut error = RpcError::new(
            if self.kind == ErrorKind::Invalid { code::INVALID_PARAMS } else { code::INTERNAL },
            self.message,
        );
        if let Some(reference) = self.reference {
            error.data = Some(json!({ "reference": reference }));
        }
        error
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AppError {}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("a valid pattern"))
}

/// `safeReference`: `^(?=.{3,64}$)[a-z][a-z0-9_-]{0,15}(?:\/[A-Za-z0-9_.-]{1,40}){1,3}$`.
pub fn safe_reference(value: &str) -> bool {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    (3..=64).contains(&value.chars().count())
        && regex(&PATTERN, r"^[a-z][a-z0-9_-]{0,15}(?:/[A-Za-z0-9_.-]{1,40}){1,3}$").is_match(value)
}

/// `referenceFrom(...parts)`.
pub fn reference_from(parts: &[&str]) -> Option<String> {
    static PART: OnceLock<Regex> = OnceLock::new();
    let safe: Vec<&str> =
        parts.iter().copied().filter(|part| regex(&PART, r"^[A-Za-z0-9_.-]{1,40}$").is_match(part)).collect();
    if safe.is_empty() {
        return None;
    }
    let joined = safe.join("/");
    safe_reference(&joined).then_some(joined)
}

fn code_reference(code: &str) -> Option<String> {
    if code.starts_with("SQLITE_") && code[7..].chars().all(|c| c.is_ascii_uppercase() || c == '_') && code.len() > 7 {
        return reference_from(&["sqlite", code]);
    }
    static ERRNO: OnceLock<Regex> = OnceLock::new();
    if regex(&ERRNO, r"^(?:E[A-Z_]+|ERR_[A-Z_]+)$").is_match(code) {
        return reference_from(&["errno", code]);
    }
    reference_from(&["code", code])
}

/// `normalizeMessage`.
fn normalize_message(message: &str) -> String {
    static PREFIX: OnceLock<Regex> = OnceLock::new();
    let mut rest = message.trim();
    loop {
        let before = rest;
        if let Some(after) = rest.strip_prefix("Error invoking remote method '")
            && let Some(close) = after.find("':")
            && close > 0
        {
            rest = after[close + 2..].trim_start();
        }
        let excluded = ["TypeError:", "SyntaxError:", "ReferenceError:", "RangeError:"].iter().any(|name| rest.starts_with(name));
        if !excluded && let Some(found) = regex(&PREFIX, r"^(?:[A-Z][A-Za-z0-9_]*)?Error(?:\[ref:[^\]\s]*\])?:\s*").find(rest) {
            rest = &rest[found.end()..];
        }
        if rest == before {
            return rest.to_string();
        }
    }
}

/// `errnoCode`: `^(?:[a-z]+\s+)?(E[A-Z_]+)(?=[:\s]|$)`.
fn errno_code(message: &str) -> Option<String> {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let captures = regex(&PATTERN, r"^(?:[a-z]+\s+)?(E[A-Z_]+)").captures(message)?;
    let found = captures.get(1)?;
    match message[found.end()..].chars().next() {
        None | Some(':') => Some(found.as_str().to_string()),
        Some(c) if c.is_whitespace() => Some(found.as_str().to_string()),
        _ => None,
    }
}

/// The part of `errorReference` for an `Error` named `Error` with no `reference`, `status`, `code` or `_tag`: a
/// carried reference, an errno, SQLite or `ERR_` token, an HTTP status, a network failure.
pub fn message_reference(raw: &str) -> Option<String> {
    static CARRIER: OnceLock<Regex> = OnceLock::new();
    if let Some(captures) = regex(&CARRIER, r"(?:^|\s)(?:[A-Z][A-Za-z0-9_]*)?Error\[ref:([^\]\s]{1,64})\]:").captures(raw) {
        let carried = captures.get(1).map(|m| m.as_str()).unwrap_or_default();
        if safe_reference(carried) {
            return Some(carried.to_string());
        }
    }
    let message = normalize_message(raw);
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    let token = errno_code(&message).or_else(|| {
        regex(&TOKEN, r"(?-u:\b)(SQLITE_[A-Z_]+|ERR_[A-Z_]+|E(?:CONN|NOT|AI_|TIMEDOUT)[A-Z_]*)(?-u:\b)")
            .captures(&message)
            .and_then(|captures| captures.get(1))
            .map(|m| m.as_str().to_string())
    });
    if let Some(token) = token {
        return code_reference(&token);
    }
    static HTTP: OnceLock<Regex> = OnceLock::new();
    if let Some(captures) = regex(&HTTP, r"^(?:HTTP )?([1-5]\d\d)(?:(?-u:\b)|:)").captures(&message) {
        return reference_from(&["http", captures.get(1).map(|m| m.as_str()).unwrap_or_default()]);
    }
    static NETWORK: OnceLock<Regex> = OnceLock::new();
    if regex(
        &NETWORK,
        r"(?i)^(?:TypeError: )?(?:Failed to fetch|fetch failed|Network request failed|Load failed|NetworkError when attempting to fetch resource\.)$",
    )
    .is_match(&message)
    {
        return Some("network/fetch".to_string());
    }
    None
}

/// Node's error code of a failed file call.
fn errno_name(error: &std::io::Error) -> Option<&'static str> {
    use std::io::ErrorKind as K;
    Some(match error.kind() {
        K::NotFound => "ENOENT",
        K::PermissionDenied => "EACCES",
        K::AlreadyExists => "EEXIST",
        K::StorageFull => "ENOSPC",
        K::ReadOnlyFilesystem => "EROFS",
        K::IsADirectory => "EISDIR",
        K::NotADirectory => "ENOTDIR",
        K::ResourceBusy => "EBUSY",
        K::DirectoryNotEmpty => "ENOTEMPTY",
        K::InvalidFilename => "ENAMETOOLONG",
        _ => return None,
    })
}

/// The text Node (libuv) gives each code.
fn errno_text(code: &str) -> &'static str {
    match code {
        "ENOENT" => "no such file or directory",
        "EACCES" => "permission denied",
        "EEXIST" => "file already exists",
        "ENOSPC" => "no space left on device",
        "EROFS" => "read-only file system",
        "EISDIR" => "illegal operation on a directory",
        "ENOTDIR" => "not a directory",
        "EBUSY" => "resource busy or locked",
        "ENOTEMPTY" => "directory not empty",
        "ENAMETOOLONG" => "name too long",
        _ => "unknown error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_follow_error_reference() {
        assert_eq!(AppError::new("This Slack workspace is not connected.").reference, None);
        assert_eq!(AppError::new("EACCES: permission denied, open '/x'").reference.as_deref(), Some("errno/EACCES"));
        assert_eq!(AppError::new("database is locked SQLITE_BUSY").reference.as_deref(), Some("sqlite/SQLITE_BUSY"));
        assert_eq!(AppError::new("503: unavailable").reference.as_deref(), Some("http/503"));
        assert_eq!(AppError::new("fetch failed").reference.as_deref(), Some("network/fetch"));
        assert_eq!(AppError::new("Error[ref:code/x_y]: carried").reference.as_deref(), Some("code/x_y"));
        let direct = AppError::direct(DirectErrorCode::InvalidToken, "Slack refused the token.");
        assert_eq!(direct.reference.as_deref(), Some("error/DirectModeError"));
        assert_eq!(AppError::place_required("Pick.").reference.as_deref(), Some("error/MessagingDirectPlaceRequired"));
        assert_eq!(AppError::with_reference("x", Some("BAD REF")).reference, None);
        assert_eq!(AppError::with_reference("x", Some("http/403")).reference.as_deref(), Some("http/403"));
    }

    #[test]
    fn the_bridge_error_carries_the_reference() {
        let error = AppError::with_reference("Denied.", Some("http/403")).into_rpc();
        assert_eq!(error.code, code::INTERNAL);
        assert_eq!(error.data, Some(json!({ "reference": "http/403" })));
        let invalid = AppError::invalid(texts::INVALID_REQUEST).into_rpc();
        assert_eq!(invalid.code, code::INVALID_PARAMS);
        assert_eq!(invalid.data, None);
    }
}
