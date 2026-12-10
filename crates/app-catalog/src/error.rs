//! The error of an app channel as the renderer sees it.
//!
//! Electron main sends a failed call as `Error invoking remote method '<channel>': <name>: <message>`. The name is
//! `Error`, or `Error[ref:<reference>]` when `errorReference` (packages/user-errors/src/reference.ts) finds a
//! reference in the thrown value (`withReference` in src/main/trusted-ipc.ts). The Tauri shell builds the same text
//! from the message and `data.reference` of the core error (`contract::rejection`), so a channel keeps both here.
use std::sync::LazyLock;

use codebot_bridge::protocol::RpcError;
use regex::Regex;
use serde_json::json;

/// The JSON-RPC code of a failed app channel. The renderer reads only the message and the reference.
pub const FAILED: i64 = -32000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelError {
    pub message: String,
    pub reference: Option<String>,
}

pub type Outcome<T> = Result<T, ChannelError>;

/// The fields of a thrown value that `errorReference` reads.
#[derive(Debug, Clone, Default)]
pub struct Thrown<'a> {
    pub message: &'a str,
    pub reference: Option<&'a str>,
    pub status: Option<i64>,
    pub code: Option<&'a str>,
    pub tag: Option<&'a str>,
    /// `error.name`; `None` is `"Error"`.
    pub name: Option<&'a str>,
    pub cause: Option<&'a Thrown<'a>>,
}

impl ChannelError {
    /// `new Error(message)`: the reference is what `errorReference` reads from the text.
    pub fn plain(message: impl Into<String>) -> Self {
        let message = message.into();
        let reference = error_reference(&Thrown { message: &message, ..Thrown::default() });
        Self { message, reference }
    }

    /// A thrown value with more fields than a message.
    pub fn thrown(thrown: &Thrown<'_>) -> Self {
        Self { message: thrown.message.to_owned(), reference: error_reference(thrown) }
    }

    /// A tagged error with a `code` field, as `CrmError` (`_tag`, `code`, `message`).
    pub fn tagged(tag: &str, code: &str, message: impl Into<String>) -> Self {
        let message = message.into();
        let reference =
            error_reference(&Thrown { message: &message, code: Some(code), tag: Some(tag), ..Thrown::default() });
        Self { message, reference }
    }

    pub fn into_rpc(self) -> RpcError {
        let mut error = RpcError::new(FAILED, self.message);
        if let Some(reference) = self.reference {
            error.data = Some(json!({ "reference": reference }));
        }
        error
    }
}

impl From<ChannelError> for RpcError {
    fn from(error: ChannelError) -> Self {
        error.into_rpc()
    }
}

impl std::fmt::Display for ChannelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ChannelError {}

/// JavaScript `\s`.
const SPACE: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

fn regex(pattern: &str) -> Regex {
    Regex::new(&pattern.replace("{SPACE}", SPACE)).unwrap_or_else(|error| panic!("pattern {pattern}: {error}"))
}

/// `REFERENCE` without its length look-ahead.
static REFERENCE: LazyLock<Regex> = LazyLock::new(|| regex(r"^[a-z][a-z0-9_-]{0,15}(?:/[A-Za-z0-9_.-]{1,40}){1,3}$"));
/// `REFERENCE_PART`.
static REFERENCE_PART: LazyLock<Regex> = LazyLock::new(|| regex(r"^[A-Za-z0-9_.-]{1,40}$"));
/// `REFERENCE_CARRIER`: `(?:^|\s)(?:[A-Z]\w*)?Error\[ref:([^\]\s]{1,64})\]:`.
static REFERENCE_CARRIER: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?:^|[{SPACE}])(?:[A-Z][A-Za-z0-9_]*)?Error\[ref:([^\]{SPACE}]{1,64})\]:"));
/// The first branch of `MESSAGE_PREFIX`.
static REMOTE_PREFIX: LazyLock<Regex> = LazyLock::new(|| regex(r"^Error invoking remote method '[^']+':"));
/// The second branch of `MESSAGE_PREFIX` without its look-ahead.
static NAME_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^(?:[A-Z][A-Za-z0-9_]*)?Error(?:\[ref:[^\]{SPACE}]*\])?:"));
/// The look-ahead of that branch: `(?!(?:Type|Syntax|Reference|Range)Error:)`.
static RUNTIME_PREFIX: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:Type|Syntax|Reference|Range)Error:"));
static LEADING_SPACE: LazyLock<Regex> = LazyLock::new(|| regex(r"^[{SPACE}]*"));
/// `errnoCode` without its look-ahead.
static ERRNO: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:[a-z]+[{SPACE}]+)?(E[A-Z_]+)"));
static CODE_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?-u:\b)(SQLITE_[A-Z_]+|ERR_[A-Z_]+|E(?:CONN|NOT|AI_|TIMEDOUT)[A-Z_]*)(?-u:\b)"));
static HTTP_STATUS: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:HTTP )?([1-5][0-9][0-9])(?:(?-u:\b)|:)"));
/// `NETWORK_MESSAGE`.
static NETWORK_MESSAGE: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)^(?:TypeError: )?(?:Failed to fetch|fetch failed|Network request failed|Load failed|NetworkError when attempting to fetch resource\.)$")
});
static SQLITE_CODE: LazyLock<Regex> = LazyLock::new(|| regex(r"^SQLITE_[A-Z_]+$"));
static ERRNO_CODE: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:E[A-Z_]+|ERR_[A-Z_]+)$"));

fn is_js_space(c: char) -> bool {
    codebot_catalog::is_js_space(c)
}

/// `safeReference`.
pub fn safe_reference(value: &str) -> bool {
    (3..=64).contains(&value.len()) && REFERENCE.is_match(value)
}

/// `referenceFrom(...parts)`.
pub fn reference_from(parts: &[Option<&str>]) -> Option<String> {
    let safe: Vec<&str> = parts.iter().flatten().copied().filter(|part| REFERENCE_PART.is_match(part)).collect();
    if safe.is_empty() {
        return None;
    }
    let joined = safe.join("/");
    safe_reference(&joined).then_some(joined)
}

/// `codeReference(code)`.
pub fn code_reference(code: &str) -> Option<String> {
    let family = if SQLITE_CODE.is_match(code) {
        "sqlite"
    } else if ERRNO_CODE.is_match(code) {
        "errno"
    } else {
        "code"
    };
    reference_from(&[Some(family), Some(code)])
}

/// `normalizeMessage`: the text without its `Error: ` style prefixes.
pub fn normalize_message(raw: &str) -> String {
    let mut text = raw.trim_matches(is_js_space);
    loop {
        let matched = if let Some(found) = REMOTE_PREFIX.find(text) {
            Some(found.end())
        } else if !RUNTIME_PREFIX.is_match(text) {
            NAME_PREFIX.find(text).map(|found| found.end())
        } else {
            None
        };
        let Some(end) = matched else { return text.to_owned() };
        text = &text[end..];
        let spaces = LEADING_SPACE.find(text).map_or(0, |found| found.end());
        text = &text[spaces..];
    }
}

/// `errnoCode(message)`.
fn errno_code(message: &str) -> Option<&str> {
    let captures = ERRNO.captures(message)?;
    let code = captures.get(1)?;
    let next = message[code.end()..].chars().next();
    next.is_none_or(|c| c == ':' || is_js_space(c)).then_some(code.as_str())
}

/// `errorReference(error)`.
pub fn error_reference(error: &Thrown<'_>) -> Option<String> {
    error_reference_at(error, 0)
}

fn error_reference_at(error: &Thrown<'_>, depth: u8) -> Option<String> {
    if let Some(explicit) = error.reference.filter(|value| safe_reference(value)) {
        return Some(explicit.to_owned());
    }
    if let Some(carried) = REFERENCE_CARRIER.captures(error.message).and_then(|found| found.get(1))
        && safe_reference(carried.as_str())
    {
        return Some(carried.as_str().to_owned());
    }
    let status = error.status.filter(|status| (100..=599).contains(status));
    let typed_code = error.code.filter(|code| REFERENCE_PART.is_match(code));
    if let Some(status) = status {
        return reference_from(&[Some("http"), Some(&status.to_string()), typed_code]);
    }
    if let Some(code) = typed_code {
        return code_reference(code);
    }
    let message = normalize_message(error.message);
    let token = errno_code(&message)
        .map(str::to_owned)
        .or_else(|| CODE_TOKEN.captures(&message).and_then(|found| found.get(1)).map(|code| code.as_str().to_owned()));
    if let Some(token) = token {
        return code_reference(&token);
    }
    if let Some(status) = HTTP_STATUS.captures(&message).and_then(|found| found.get(1)) {
        return reference_from(&[Some("http"), Some(status.as_str())]);
    }
    if NETWORK_MESSAGE.is_match(&message) {
        return Some("network/fetch".to_owned());
    }
    if let Some(cause) = error.cause
        && depth < 3
        && let Some(caused) = error_reference_at(cause, depth + 1)
    {
        return Some(caused);
    }
    if let Some(tag) = error.tag {
        return reference_from(&[Some("error"), Some(tag)]);
    }
    match error.name {
        Some(name) if name != "Error" => reference_from(&[Some("error"), Some(name)]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(message: &str) -> Option<String> {
        ChannelError::plain(message).reference
    }

    #[test]
    fn references_follow_user_errors() {
        assert_eq!(code_reference("refused").as_deref(), Some("code/refused"));
        assert_eq!(code_reference("ENOENT").as_deref(), Some("errno/ENOENT"));
        assert_eq!(code_reference("ERR_INVALID_ARG").as_deref(), Some("errno/ERR_INVALID_ARG"));
        assert_eq!(code_reference("SQLITE_BUSY").as_deref(), Some("sqlite/SQLITE_BUSY"));
        assert_eq!(ChannelError::tagged("CrmError", "missing", "Gone.").reference.as_deref(), Some("code/missing"));
        assert_eq!(plain("Invalid CRM change."), None);
        assert_eq!(plain("ENOENT: no such file or directory, open '/x'").as_deref(), Some("errno/ENOENT"));
        assert_eq!(plain("open ENOENT x").as_deref(), Some("errno/ENOENT"));
        assert_eq!(plain("database is locked SQLITE_BUSY").as_deref(), Some("sqlite/SQLITE_BUSY"));
        assert_eq!(plain("HTTP 404 Not Found").as_deref(), Some("http/404"));
        assert_eq!(plain("503: down").as_deref(), Some("http/503"));
        assert_eq!(plain("5034 rows"), None);
        assert_eq!(plain("fetch failed").as_deref(), Some("network/fetch"));
        assert_eq!(plain("Error: TypeError: Failed to fetch").as_deref(), Some("network/fetch"));
        assert_eq!(plain("Error[ref:code/refused]: No.").as_deref(), Some("code/refused"));
        assert_eq!(normalize_message("Error invoking remote method 'a:b': Error[ref:x/y]: Hello"), "Hello");
        assert_eq!(normalize_message("TypeError: x"), "TypeError: x");
        let status = Thrown { message: "Nope.", status: Some(401), code: Some("unauthorized"), ..Thrown::default() };
        assert_eq!(error_reference(&status).as_deref(), Some("http/401/unauthorized"));
        let named = Thrown { message: "Nope.", name: Some("AbortError"), ..Thrown::default() };
        assert_eq!(error_reference(&named).as_deref(), Some("error/AbortError"));
    }
}
