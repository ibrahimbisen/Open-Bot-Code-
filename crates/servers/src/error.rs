//! The failures of the remote workflows and the errors the renderer sees.
//!
//! In Electron a workflow fails with `RemoteWorkflowError { cause }` and `runCauseEffect` throws the cause. The cause
//! is one of `RemoteRequestError` (a host answered with an error status), `RemoteProtocolError` (the host is not
//! compatible or sent data this app cannot use), a `TypeError` (`fetch` could not reach the host), the `DOMException`
//! of a timeout, a `SyntaxError`, or a plain `Error` with a text. [`Failure`] is that cause.
//!
//! `withReference` (`src/main/trusted-ipc.ts`) gives the thrown error the reference of `errorReference`
//! (`packages/user-errors/src/reference.ts`), except for `TypeError`, `SyntaxError`, `ReferenceError` and
//! `RangeError`. [`Failure::into_rpc`] puts that reference in `data.reference`; the shell then gives the renderer
//! `Error[ref:<reference>]: <message>` (`crates/tauri-shell/src/contract.rs`, `rejection`).
use crate::texts;
use codebot_bridge::protocol::{RpcError, code};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::OnceLock;

/// `TeamProtocolSupportV1`: what a host said about itself.
#[derive(Debug, Clone, PartialEq)]
pub struct HostSupport {
    pub app_version: String,
    pub minimum: i64,
    pub maximum: i64,
    pub capabilities: Vec<String>,
}

/// The codes of `RemoteProtocolError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolCode {
    ClientUpdateRequired,
    HostUpdateRequired,
    ProtocolError,
    ServerSafeMode,
}

impl ProtocolCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClientUpdateRequired => "client_update_required",
            Self::HostUpdateRequired => "host_update_required",
            Self::ProtocolError => "protocol_error",
            Self::ServerSafeMode => "server_safe_mode",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "client_update_required" => Some(Self::ClientUpdateRequired),
            "host_update_required" => Some(Self::HostUpdateRequired),
            "protocol_error" => Some(Self::ProtocolError),
            "server_safe_mode" => Some(Self::ServerSafeMode),
            _ => None,
        }
    }
}

/// The cause of a failed remote workflow (see the module notes).
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// `RemoteRequestError(status, message, code, reference)`.
    Request { status: u16, message: String, code: Option<String>, reference: Option<String> },
    /// `RemoteProtocolError(code, message, support)`.
    Protocol { code: ProtocolCode, message: String, support: Option<HostSupport> },
    /// A `TypeError`, mostly `fetch failed` (the host was not reached).
    Type(String),
    /// A `SyntaxError`.
    Syntax(String),
    /// The `DOMException` named `TimeoutError` of `AbortSignal.timeout`.
    Timeout,
    /// `new Error(message)`: the reference comes from the message rules of `errorReference`.
    Plain(String),
    /// An error with a reference of its own (an `Error` with a `reference`, `status`, `code` or `_tag` field, or a
    /// subclass with its own name). `None`: no reference.
    Referenced { message: String, reference: Option<String> },
}

pub type Outcome<T> = Result<T, Failure>;

/// The text of a `DOMException` named `TimeoutError`.
pub const TIMEOUT_MESSAGE: &str = "The operation was aborted due to timeout";

impl Failure {
    /// `new Error(sourceText(key))`.
    pub fn text(key: &str) -> Self {
        Self::Plain(texts::text(key))
    }

    pub fn plain(message: impl Into<String>) -> Self {
        Self::Plain(message.into())
    }

    pub fn request(status: u16, message: impl Into<String>, code: Option<String>) -> Self {
        Self::Request { status, message: message.into(), code, reference: None }
    }

    pub fn protocol(code: ProtocolCode, message: impl Into<String>) -> Self {
        Self::Protocol { code, message: message.into(), support: None }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Request { message, .. }
            | Self::Protocol { message, .. }
            | Self::Type(message)
            | Self::Syntax(message)
            | Self::Plain(message)
            | Self::Referenced { message, .. } => message.clone(),
            Self::Timeout => TIMEOUT_MESSAGE.to_string(),
        }
    }

    /// `errorReference(error)` as `withReference` applies it (no reference for a `TypeError` or `SyntaxError`).
    pub fn reference(&self) -> Option<String> {
        match self {
            Self::Request { status, message, code, reference } => reference
                .as_deref()
                .filter(|reference| safe_reference(reference))
                .map(str::to_string)
                .or_else(|| carried_reference(message))
                .or_else(|| {
                    let status = status.to_string();
                    match code.as_deref().filter(|code| reference_part(code)) {
                        Some(code) => reference_from(&["http", &status, code]),
                        None => reference_from(&["http", &status]),
                    }
                }),
            Self::Protocol { code, message, .. } => carried_reference(message).or_else(|| code_reference(code.as_str())),
            Self::Type(_) | Self::Syntax(_) => None,
            Self::Timeout => reference_from(&["error", "TimeoutError"]),
            Self::Plain(message) => message_reference(message),
            Self::Referenced { reference, .. } => reference.clone().filter(|reference| safe_reference(reference)),
        }
    }

    /// The bridge error: the message and `data.reference`.
    /// The error class name Electron shows before the text when the error has no reference (`TypeError: ...`); `None`
    /// for an `Error`. The shell can read it from `data.errorName` (AUTH's proposal to CORE3).
    pub fn error_name(&self) -> Option<&'static str> {
        match self {
            Self::Type(_) => Some("TypeError"),
            Self::Syntax(_) => Some("SyntaxError"),
            _ => None,
        }
    }

    pub fn into_rpc(self) -> RpcError {
        let reference = self.reference();
        let name = self.error_name();
        let mut error = RpcError::new(code::INTERNAL, self.message());
        if let Some(reference) = reference {
            error.data = Some(json!({ "reference": reference }));
        } else if let Some(name) = name {
            error.data = Some(json!({ "errorName": name }));
        }
        error
    }
}

impl From<Failure> for RpcError {
    fn from(failure: Failure) -> Self {
        failure.into_rpc()
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for Failure {}

/// A payload decoder refused the payload (`Invalid ...`, `serverId is required.`): a plain error.
pub fn invalid(message: impl Into<String>) -> RpcError {
    let message = message.into();
    let mut error = RpcError::new(code::INVALID_PARAMS, message.clone());
    if let Some(reference) = message_reference(&message) {
        error.data = Some(json!({ "reference": reference }));
    }
    error
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid pattern"))
}

/// `safeReference`: `^(?=.{3,64}$)[a-z][a-z0-9_-]{0,15}(?:\/[A-Za-z0-9_.-]{1,40}){1,3}$`.
pub fn safe_reference(value: &str) -> bool {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    (3..=64).contains(&value.chars().count())
        && regex(&PATTERN, r"^[a-z][a-z0-9_-]{0,15}(?:/[A-Za-z0-9_.-]{1,40}){1,3}$").is_match(value)
}

/// `REFERENCE_PART`.
pub fn reference_part(part: &str) -> bool {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    regex(&PATTERN, r"^[A-Za-z0-9_.-]{1,40}$").is_match(part)
}

/// `referenceFrom(...parts)`: the safe parts joined with `/`, when the result is a safe reference.
pub fn reference_from(parts: &[&str]) -> Option<String> {
    let safe: Vec<&str> = parts.iter().copied().filter(|part| reference_part(part)).collect();
    if safe.is_empty() {
        return None;
    }
    let joined = safe.join("/");
    safe_reference(&joined).then_some(joined)
}

/// `codeReference(code)`.
pub fn code_reference(code: &str) -> Option<String> {
    static SQLITE: OnceLock<Regex> = OnceLock::new();
    static ERRNO: OnceLock<Regex> = OnceLock::new();
    if regex(&SQLITE, r"^SQLITE_[A-Z_]+$").is_match(code) {
        return reference_from(&["sqlite", code]);
    }
    if regex(&ERRNO, r"^(?:E[A-Z_]+|ERR_[A-Z_]+)$").is_match(code) {
        return reference_from(&["errno", code]);
    }
    reference_from(&["code", code])
}

/// `normalizeMessage`: the message without `Error invoking remote method '...':` and `<Name>Error[ref]:` prefixes
/// (but not `TypeError:`, `SyntaxError:`, `ReferenceError:` and `RangeError:`).
pub fn normalize_message(message: &str) -> String {
    let mut rest = message.trim();
    loop {
        let before = rest;
        if let Some(after) = rest.strip_prefix("Error invoking remote method '")
            && let Some(close) = after.find("':")
            && close > 0
            && !after[..close].contains('\'')
        {
            rest = after[close + 2..].trim_start();
        }
        if let Some(stripped) = strip_error_prefix(rest) {
            rest = stripped;
        }
        if rest == before {
            return rest.to_string();
        }
    }
}

fn strip_error_prefix(text: &str) -> Option<&str> {
    if ["TypeError:", "SyntaxError:", "ReferenceError:", "RangeError:"].iter().any(|excluded| text.starts_with(excluded)) {
        return None;
    }
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let found = regex(&PATTERN, r"^(?:[A-Z][A-Za-z0-9_]*)?Error(?:\[ref:[^\]\s]*\])?:\s*").find(text)?;
    Some(&text[found.end()..])
}

/// `errnoCode`: `^(?:[a-z]+\s+)?(E[A-Z_]+)(?=[:\s]|$)`.
pub fn errno_code(message: &str) -> Option<String> {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let captures = regex(&PATTERN, r"^(?:[a-z]+\s+)?(E[A-Z_]+)").captures(message)?;
    let found = captures.get(1)?;
    match message[found.end()..].chars().next() {
        None | Some(':') => Some(found.as_str().to_string()),
        Some(c) if c.is_whitespace() => Some(found.as_str().to_string()),
        _ => None,
    }
}

/// `REFERENCE_CARRIER` in a message.
pub fn carried_reference(raw: &str) -> Option<String> {
    static CARRIER: OnceLock<Regex> = OnceLock::new();
    let captures = regex(&CARRIER, r"(?:^|\s)(?:[A-Z][A-Za-z0-9_]*)?Error\[ref:([^\]\s]{1,64})\]:").captures(raw)?;
    let carried = captures.get(1)?.as_str();
    safe_reference(carried).then(|| carried.to_string())
}

/// The part of `errorReference` that reads only the message of a plain `Error`: a carried reference, an errno,
/// SQLite or `ERR_` token, an HTTP status, a network failure.
pub fn message_reference(raw: &str) -> Option<String> {
    if let Some(carried) = carried_reference(raw) {
        return Some(carried);
    }
    let message = normalize_message(raw);
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    let token = errno_code(&message).or_else(|| {
        regex(&TOKEN, r"(?-u:\b)(SQLITE_[A-Z_]+|ERR_[A-Z_]+|E(?:CONN|NOT|AI_|TIMEDOUT)[A-Z_]*)(?-u:\b)")
            .captures(&message)
            .and_then(|captures| captures.get(1))
            .map(|found| found.as_str().to_string())
    });
    if let Some(token) = token {
        return code_reference(&token);
    }
    static HTTP: OnceLock<Regex> = OnceLock::new();
    if let Some(captures) = regex(&HTTP, r"^(?:HTTP )?([1-5][0-9][0-9])(?:(?-u:\b)|:)").captures(&message) {
        return reference_from(&["http", captures.get(1).map(|m| m.as_str()).unwrap_or_default()]);
    }
    static NETWORK: OnceLock<Regex> = OnceLock::new();
    let network = regex(
        &NETWORK,
        r"(?i)^(?:TypeError: )?(?:Failed to fetch|fetch failed|Network request failed|Load failed|NetworkError when attempting to fetch resource\.)$",
    );
    network.is_match(&message).then(|| "network/fetch".to_string())
}

/// The value of a failed call as the bridge carries it to a Rust caller (`{ message, reference? }`); used by
/// [`crate::manager::RemoteServers::request`] callers that answer the renderer themselves.
pub fn failure_value(failure: &Failure) -> Value {
    match failure.reference() {
        Some(reference) => json!({ "message": failure.message(), "reference": reference }),
        None => json!({ "message": failure.message() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_follow_error_reference() {
        assert_eq!(Failure::request(401, "Unauthorized", Some("unauthorized".into())).reference().as_deref(), Some("http/401/unauthorized"));
        assert_eq!(Failure::request(500, "x", None).reference().as_deref(), Some("http/500"));
        assert_eq!(Failure::request(500, "x", Some("bad code!".into())).reference().as_deref(), Some("http/500"));
        assert_eq!(
            Failure::protocol(ProtocolCode::HostUpdateRequired, "Update").reference().as_deref(),
            Some("code/host_update_required")
        );
        assert_eq!(Failure::Type("fetch failed".into()).reference(), None);
        assert_eq!(Failure::Syntax("Unexpected token".into()).reference(), None);
        assert_eq!(Failure::Timeout.reference().as_deref(), Some("error/TimeoutError"));
        assert_eq!(Failure::plain("Remote server not found.").reference(), None);
        assert_eq!(Failure::plain("connect ECONNREFUSED 127.0.0.1:1").reference().as_deref(), Some("errno/ECONNREFUSED"));
        assert_eq!(Failure::plain("fetch failed").reference().as_deref(), Some("network/fetch"));
    }

    #[test]
    fn the_rpc_error_carries_the_reference() {
        let error = Failure::request(404, "Not found.", Some("not_found".into())).into_rpc();
        assert_eq!(error.message, "Not found.");
        assert_eq!(error.data, Some(json!({ "reference": "http/404/not_found" })));
        assert_eq!(Failure::plain("The server order is incomplete.").into_rpc().data, None);
    }
}
