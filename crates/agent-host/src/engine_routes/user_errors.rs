//! The text ports of the drain scheduler's delivery start: `userErrors.classifyUserError` (`classifyUserError` of
//! `packages/user-errors/src/index.ts`, with `normalizeMessage`, `errnoCode` and `errorReference` of `reference.ts`),
//! `i18n.matchingSourceKeys` and `i18n.isFixedSourceText` (`packages/i18n/src/source-text.ts`).
//!
//! The engine sends an error as `{"$error": message}` (the host decodes it to an `Error` with that message), a thrown
//! text as a string, and a tagged error as its record (`{_tag, code, status, reference, ...}`).
//!
//! Owner: AGENT-ENGINES.
use crate::host::AgentHost;
use crate::providers::source_match::matching_source_keys;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::{Arc, LazyLock};

/// Registers `userErrors.classifyUserError`, `i18n.matchingSourceKeys` and `i18n.isFixedSourceText` in `scope`.
pub fn register_ports(host: &Arc<AgentHost>, scope: &'static str) {
    let ports = host.ports();
    ports.answer(scope, "userErrors.classifyUserError", |request| Ok(json!(classify_user_error(request.arg(0)))));
    ports.answer(scope, "i18n.matchingSourceKeys", |request| Ok(json!(matching_source_keys(&js_string(request.arg(0))))));
    ports.answer(scope, "i18n.isFixedSourceText", |request| Ok(json!(is_fixed_source_text(&js_string(request.arg(0))))));
}

/// `String(value)` of a text argument.
pub(super) fn js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".into(),
        other => other.to_string(),
    }
}

/// A JavaScript pattern with the `u` flag: `\w` and `\b` are ASCII, `\s` is JavaScript's white space.
fn pattern(source: &str) -> Regex {
    let source = source
        .replace(r"\w", "[A-Za-z0-9_]")
        .replace(r"\b", r"(?-u:\b)")
        .replace(r"\s", r"[\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]")
        .replace(r"\d", "[0-9]");
    Regex::new(&source).expect("a valid pattern")
}

static NETWORK_MESSAGE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:TypeError: )?(?:Failed to fetch|fetch failed|Network request failed|Load failed|NetworkError when attempting to fetch resource\.)$",
    )
});
/// One `MESSAGE_PREFIX` part; its lookahead (not `TypeError:` and the others) is checked in code.
static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^(?:Error invoking remote method '[^']+':|(?:[A-Z]\w*)?Error(?:\[ref:[^\]\s]*\])?:)\s*")
});
static RUNTIME_PREFIX: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:Type|Syntax|Reference|Range)Error:"));
/// `errnoCode` without its lookahead `(?=[:\s]|$)` (checked in code).
static ERRNO: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:[a-z]+\s+)?(E[A-Z_]+)"));
static REFERENCE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[a-z][a-z0-9_-]{0,15}(?:/[A-Za-z0-9_.-]{1,40}){1,3}$"));
static REFERENCE_PART: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z0-9_.-]{1,40}$"));
static REFERENCE_CARRIER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?:^|\s)(?:[A-Z]\w*)?Error\[ref:([^\]\s]{1,64})\]:"));
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"\b(SQLITE_[A-Z_]+|ERR_[A-Z_]+|E(?:CONN|NOT|AI_|TIMEDOUT)[A-Z_]*)\b"));
static HTTP_STATUS: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:HTTP )?([1-5]\d\d)(?:\b|:)"));
static HTTP_401: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:HTTP )?401(?:\b|:)"));
static HTTP_403: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:HTTP )?403(?:\b|:)"));
static HTTP_429: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:HTTP )?429(?:\b|:)"));
static HTTP_5XX: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:HTTP )?5\d\d(?:\b|:)"));
static AUTH_SIGNALS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?i)\b401\s+unauthorized\b|\bunauthorized\s*\(\s*401\s*\)|\bhttp\s*401\b|"status"\s*:\s*401\b|\bunauthorized_unknown\b|could not parse your authentication token|please try signing in again|please log out and sign in again|\binvalid_api_key\b|\bnot authenticated\b"#,
    )
});
static RATE_LIMIT_SIGNALS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"(?i)\b429\s+too many requests\b|\blast status:\s*429\b|"status"\s*:\s*429\b"#));
static CLOCK_SIGNALS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)\bCERT_NOT_YET_VALID\b|\bcertificate is not yet valid\b"));
static INTERRUPTED_ANSWER: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\bstream disconnected before completion\b"));
static CONTENT_FILTER_STOP: LazyLock<Regex> = LazyLock::new(|| pattern(r"\bcontent_filter\b"));

const NETWORK_CODES: [&str; 6] =
    ["ECONNREFUSED", "ECONNRESET", "ENOTFOUND", "EAI_AGAIN", "ERR_NETWORK", "ERR_INTERNET_DISCONNECTED"];

/// The error as the TypeScript code sees it.
enum JsError<'a> {
    /// An `Error` with this message (`{"$error": message}`).
    Error(&'a str),
    /// A thrown string.
    Text(&'a str),
    /// Any other value (a tagged error's record, a number, ...).
    Other(&'a Value),
}

fn js_error(value: &Value) -> JsError<'_> {
    if let Some(message) = crate::ports::error_text(value) {
        return JsError::Error(message);
    }
    match value {
        Value::String(text) => JsError::Text(text),
        other => JsError::Other(other),
    }
}

impl JsError<'_> {
    /// `error instanceof Error ? error.message : typeof error === "string" ? error : ""`.
    fn raw(&self) -> &str {
        match self {
            JsError::Error(message) | JsError::Text(message) => message,
            JsError::Other(_) => "",
        }
    }

    fn record(&self) -> Option<&Map<String, Value>> {
        match self {
            JsError::Other(value) => value.as_object(),
            _ => None,
        }
    }

    fn string_field(&self, name: &str) -> Option<&str> {
        self.record()?.get(name)?.as_str()
    }

    /// `statusField(error)`: an integer from 100 to 599.
    fn status(&self) -> Option<i64> {
        let value = self.record()?.get("status")?;
        let number = value.as_f64()?;
        (number.fract() == 0.0 && (100.0..=599.0).contains(&number)).then_some(number as i64)
    }
}

/// `normalizeMessage(error)`.
fn normalize_message(error: &JsError<'_>) -> String {
    let mut rest = codebot_runtime::js_text::js_trim(error.raw());
    loop {
        if RUNTIME_PREFIX.is_match(rest) {
            return rest.to_string();
        }
        match PREFIX.find(rest) {
            Some(found) if found.end() > 0 => rest = &rest[found.end()..],
            _ => return rest.to_string(),
        }
    }
}

/// `errnoCode(message)`.
fn errno_code(message: &str) -> Option<&str> {
    let code = ERRNO.captures(message)?.get(1)?;
    match message[code.end()..].chars().next() {
        None | Some(':') => Some(code.as_str()),
        Some(next) if codebot_runtime::js_text::is_js_space(next) => Some(code.as_str()),
        Some(_) => None,
    }
}

/// `safeReference(value)`.
fn safe_reference(value: &str) -> bool {
    (3..=64).contains(&value.encode_utf16().count()) && REFERENCE.is_match(value)
}

/// `referenceFrom(...parts)`.
fn reference_from(parts: &[&str]) -> Option<String> {
    let safe: Vec<&str> = parts.iter().copied().filter(|part| REFERENCE_PART.is_match(part)).collect();
    if safe.is_empty() {
        return None;
    }
    let joined = safe.join("/");
    safe_reference(&joined).then_some(joined)
}

/// `codeReference(code)`.
fn code_reference(code: &str) -> Option<String> {
    let caps = |rest: &str| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_uppercase() || c == '_');
    if code.strip_prefix("SQLITE_").is_some_and(caps) {
        return reference_from(&["sqlite", code]);
    }
    if code.strip_prefix("ERR_").is_some_and(caps) || code.strip_prefix('E').is_some_and(caps) {
        return reference_from(&["errno", code]);
    }
    reference_from(&["code", code])
}

/// `errorReference(error)` (the error has no `cause`; an `Error` from `$error` is named `Error`).
fn error_reference(error: &JsError<'_>) -> Option<String> {
    if let Some(explicit) = error.string_field("reference").filter(|value| safe_reference(value)) {
        return Some(explicit.to_string());
    }
    if let Some(carried) = REFERENCE_CARRIER.captures(error.raw()).and_then(|found| found.get(1))
        && safe_reference(carried.as_str())
    {
        return Some(carried.as_str().to_string());
    }
    let typed_code = error.string_field("code").filter(|code| REFERENCE_PART.is_match(code));
    if let Some(status) = error.status() {
        let status = status.to_string();
        let mut parts = vec![status.as_str()];
        parts.extend(typed_code);
        return reference_from(&parts);
    }
    if let Some(code) = typed_code {
        return code_reference(code);
    }
    let message = normalize_message(error);
    let token = errno_code(&message)
        .or_else(|| TOKEN.captures(&message).and_then(|found| found.get(1)).map(|token| token.as_str()));
    if let Some(token) = token {
        return code_reference(token);
    }
    if let Some(status) = HTTP_STATUS.captures(&message).and_then(|found| found.get(1)) {
        return reference_from(&["http", status.as_str()]);
    }
    if NETWORK_MESSAGE.is_match(&message) {
        return Some("network/fetch".into());
    }
    error.string_field("_tag").and_then(|tag| reference_from(&["error", tag]))
}

/// `classifyUserError(error)`.
pub fn classify_user_error(error: &Value) -> &'static str {
    let error = js_error(error);
    let message = normalize_message(&error);
    let code = errno_code(&message);
    if NETWORK_MESSAGE.is_match(&message) || code.is_some_and(|code| NETWORK_CODES.contains(&code)) {
        return "network";
    }
    if matches!(code, Some("ETIMEDOUT" | "ERR_CONNECTION_TIMED_OUT"))
        || error_reference(&error).as_deref() == Some("error/TimeoutError")
    {
        return "timeout";
    }
    match code {
        Some("ENOSPC") => return "storage",
        Some("EACCES" | "EPERM") => return "file-permission",
        Some("ENOENT") => return "not-found",
        Some("EROFS") => return "read-only",
        Some("EEXIST") => return "conflict",
        _ => {}
    }
    if HTTP_401.is_match(&message) {
        return "auth";
    }
    if HTTP_403.is_match(&message) {
        return "permission";
    }
    if HTTP_429.is_match(&message) {
        return "rate-limit";
    }
    if HTTP_5XX.is_match(&message) {
        return "service";
    }
    if RATE_LIMIT_SIGNALS.is_match(&message) {
        return "rate-limit";
    }
    if CLOCK_SIGNALS.is_match(&message) {
        return "clock";
    }
    if AUTH_SIGNALS.is_match(&message) {
        return "auth";
    }
    if INTERRUPTED_ANSWER.is_match(&message) && !CONTENT_FILTER_STOP.is_match(&message) {
        return "interrupted";
    }
    "unknown"
}

/// The English catalog (`packages/i18n/src/messages/en/source.ts`).
fn catalog() -> &'static Map<String, Value> {
    static CATALOG: LazyLock<Map<String, Value>> =
        LazyLock::new(|| serde_json::from_str(include_str!("../source_texts.json")).unwrap_or_default());
    &CATALOG
}

/// `isFixedSourceText(text)`: a catalog text with no placeholder values (its template is the text itself).
pub fn is_fixed_source_text(text: &str) -> bool {
    matching_source_keys(text).iter().any(|key| catalog().get(key).and_then(Value::as_str) == Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(message: &str) -> Value {
        json!({ "$error": message })
    }

    #[test]
    fn classification_follows_the_typescript_rules() {
        assert_eq!(classify_user_error(&error("TypeError: Failed to fetch")), "network");
        assert_eq!(classify_user_error(&error("connect ECONNREFUSED 127.0.0.1:80")), "network");
        assert_eq!(classify_user_error(&error("ECONNREFUSED: connection refused")), "network");
        assert_eq!(classify_user_error(&error("Error: ETIMEDOUT")), "timeout");
        assert_eq!(classify_user_error(&error("ENOSPC: no space left on device, write")), "storage");
        assert_eq!(classify_user_error(&error("EACCES: permission denied, open '/x'")), "file-permission");
        assert_eq!(classify_user_error(&error("ENOENT: no such file or directory")), "not-found");
        assert_eq!(classify_user_error(&error("HTTP 401: Unauthorized")), "auth");
        assert_eq!(classify_user_error(&error("403 Forbidden")), "permission");
        assert_eq!(classify_user_error(&error("429")), "rate-limit");
        assert_eq!(classify_user_error(&error("503 Service Unavailable")), "service");
        assert_eq!(classify_user_error(&error("unexpected status 429 Too Many Requests")), "rate-limit");
        assert_eq!(classify_user_error(&error("certificate is not yet valid")), "clock");
        assert_eq!(classify_user_error(&error("Please try signing in again.")), "auth");
        assert_eq!(classify_user_error(&error("stream disconnected before completion: eof")), "interrupted");
        assert_eq!(
            classify_user_error(&error("stream disconnected before completion: content_filter")),
            "unknown"
        );
        assert_eq!(classify_user_error(&error("TimeoutError[ref:error/TimeoutError]: slow")), "timeout");
        assert_eq!(classify_user_error(&json!({ "_tag": "TimeoutError", "message": "slow" })), "timeout");
        assert_eq!(classify_user_error(&error("TypeError: 401 bad")), "unknown");
        assert_eq!(classify_user_error(&json!("HTTP 401")), "auth");
        assert_eq!(classify_user_error(&Value::Null), "unknown");
    }

    #[test]
    fn a_fixed_source_text_has_no_values() {
        let fixed = crate::texts::text("error.app.notReady");
        assert!(is_fixed_source_text(&fixed), "{fixed}");
        assert!(!is_fixed_source_text("thread 'main' panicked"));
    }
}
