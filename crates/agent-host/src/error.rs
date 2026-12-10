//! Errors of the agent channels, as Electron main gives them to the renderer.
//!
//! In Electron a handler throws an `Error`; `withReference` (`src/main/trusted-ipc.ts`) gives it the reference of
//! `errorReference` (`packages/user-errors/src/reference.ts`) when it has one, and the renderer sees
//! `Error[ref:<reference>]: <message>` or the message alone. The Tauri shell does the same with `data.reference`
//! (`crates/tauri-shell/src/contract.rs` `rejection`). [`AgentError`] carries the message and the reference;
//! [`AgentError::into_rpc`] makes the bridge error.
use codebot_bridge::protocol::{RpcError, code};
use regex::Regex;
use serde_json::json;
use std::sync::OnceLock;

/// The error of one agent channel call.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentError {
    pub message: String,
    pub reference: Option<String>,
    /// The error's `name` when it is not `Error` (a tagged error's tag, an `Error` subclass's name): Electron puts it
    /// before the message. Sent as `data.name`, like `agent_groups::Failure` of the core.
    pub name: Option<String>,
    /// `INVALID_PARAMS` for a payload that the decoder refused; `INTERNAL` for every other failure. The renderer sees
    /// only the message and the reference.
    pub invalid_params: bool,
}

pub type AgentResult<T> = Result<T, AgentError>;

impl AgentError {
    /// A plain `new Error(message)`: the reference comes from the message rules of `errorReference`.
    pub fn new(message: impl Into<String>) -> Self {
        let message = message.into();
        let reference = message_reference(&message);
        Self { message, reference, name: None, invalid_params: false }
    }

    /// `new Error(sourceText(key))`.
    pub fn text(key: &str) -> Self {
        Self::new(crate::texts::text(key))
    }

    /// An error of a payload decoder (`Invalid agent request.`, `agentId must be ...`).
    pub fn invalid(message: impl Into<String>) -> Self {
        Self { invalid_params: true, ..Self::new(message) }
    }

    /// An error with an explicit reference (`error.reference`, or the `_tag` or class name of a typed error). An unsafe
    /// reference is dropped, as `safeReference` does.
    pub fn with_reference(mut self, reference: &str) -> Self {
        self.reference = safe_reference(reference).then(|| reference.to_string());
        self
    }

    /// A typed error (`Schema.TaggedError` with `_tag`, or an `Error` subclass with its own `name`): its name, and the
    /// reference `error/<tag>` unless the message gives one first (the order of `errorReference`).
    pub fn tagged(message: impl Into<String>, tag: &str) -> Self {
        let mut error = Self::new(message);
        error.name = Some(tag.to_string());
        if error.reference.is_none() {
            error.reference = reference_from(&["error", tag]);
        }
        error
    }

    pub fn into_rpc(self) -> RpcError {
        let mut error = RpcError::new(if self.invalid_params { code::INVALID_PARAMS } else { code::INTERNAL }, self.message);
        let mut data = serde_json::Map::new();
        if let Some(reference) = self.reference {
            data.insert("reference".into(), json!(reference));
        }
        if let Some(name) = self.name {
            data.insert("name".into(), json!(name));
        }
        if !data.is_empty() {
            error.data = Some(serde_json::Value::Object(data));
        }
        error
    }
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AgentError {}

impl From<AgentError> for RpcError {
    fn from(error: AgentError) -> Self {
        error.into_rpc()
    }
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid pattern"))
}

/// `safeReference`: `^(?=.{3,64}$)[a-z][a-z0-9_-]{0,15}(?:\/[A-Za-z0-9_.-]{1,40}){1,3}$`.
pub fn safe_reference(value: &str) -> bool {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let length = value.chars().count();
    (3..=64).contains(&length)
        && regex(&PATTERN, r"^[a-z][a-z0-9_-]{0,15}(?:/[A-Za-z0-9_.-]{1,40}){1,3}$").is_match(value)
}

fn reference_part(part: &str) -> bool {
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

fn code_reference(code: &str) -> Option<String> {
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

/// `normalizeMessage`: the message without the prefixes `Error invoking remote method '...':` and `<Name>Error[ref]:`
/// (but not `TypeError:`, `SyntaxError:`, `ReferenceError:`, `RangeError:`).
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
    for excluded in ["TypeError:", "SyntaxError:", "ReferenceError:", "RangeError:"] {
        if text.starts_with(excluded) {
            return None;
        }
    }
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let found = regex(&PATTERN, r"^(?:[A-Z][A-Za-z0-9_]*)?Error(?:\[ref:[^\]\s]*\])?:\s*").find(text)?;
    Some(&text[found.end()..])
}

/// `errnoCode`: `^(?:[a-z]+\s+)?(E[A-Z_]+)(?=[:\s]|$)`.
pub fn errno_code(message: &str) -> Option<String> {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let captures = regex(&PATTERN, r"^(?:[a-z]+\s+)?(E[A-Z_]+)").captures(message)?;
    let code = captures.get(1)?;
    let next = message[code.end()..].chars().next();
    match next {
        None | Some(':') => Some(code.as_str().to_string()),
        Some(c) if c.is_whitespace() => Some(code.as_str().to_string()),
        _ => None,
    }
}

/// The part of `errorReference` that reads only the message of an `Error` named `Error` (no `reference`, `status`,
/// `code` or `_tag` field): a carried reference, an errno or SQLite or `ERR_` token, an HTTP status, a network failure.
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
    if let Some(captures) = regex(&HTTP, r"^(?:HTTP )?([1-5][0-9][0-9])(?:(?-u:\b)|:)").captures(&message) {
        return reference_from(&["http", captures.get(1).map(|m| m.as_str()).unwrap_or_default()]);
    }
    static NETWORK: OnceLock<Regex> = OnceLock::new();
    let network = regex(
        &NETWORK,
        r"(?i)^(?:TypeError: )?(?:Failed to fetch|fetch failed|Network request failed|Load failed|NetworkError when attempting to fetch resource\.)$",
    );
    if network.is_match(&message) {
        return Some("network/fetch".to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_messages_have_no_reference() {
        assert_eq!(AgentError::new("Agent not found.").reference, None);
        assert_eq!(AgentError::new("Invalid agent request.").reference, None);
    }

    #[test]
    fn message_rules_of_error_reference() {
        assert_eq!(message_reference("ENOENT: no such file").as_deref(), Some("errno/ENOENT"));
        assert_eq!(message_reference("open ENOENT x").as_deref(), Some("errno/ENOENT"));
        assert_eq!(message_reference("database is locked (SQLITE_BUSY)").as_deref(), Some("sqlite/SQLITE_BUSY"));
        assert_eq!(message_reference("HTTP 503: down").as_deref(), Some("http/503"));
        assert_eq!(message_reference("fetch failed").as_deref(), Some("network/fetch"));
        assert_eq!(message_reference("Error[ref:provider/x]: no").as_deref(), Some("provider/x"));
        assert_eq!(message_reference("Error: ENOTDIR: x").as_deref(), Some("errno/ENOTDIR"));
        assert_eq!(message_reference("TypeError: ENOTDIR").as_deref(), Some("errno/ENOTDIR"));
        assert_eq!(message_reference("Not a code: ENOTADIR1"), None);
    }

    #[test]
    fn references_and_tags() {
        assert!(safe_reference("error/AgentLifecycleFailed"));
        assert!(!safe_reference("Error/x"));
        let tagged = AgentError::tagged("x", "StoredStateFailure");
        assert_eq!(tagged.reference.as_deref(), Some("error/StoredStateFailure"));
        assert_eq!(tagged.clone().into_rpc().data, Some(json!({ "reference": "error/StoredStateFailure", "name": "StoredStateFailure" })));
        let rpc = AgentError::new("ENOENT: gone").into_rpc();
        assert_eq!(rpc.data, Some(json!({ "reference": "errno/ENOENT" })));
    }
}
