//! JavaScript rules that the account code depends on: the decoders of `@codebot/contracts/ipc-decoding` (with their
//! error texts), `encodeURIComponent`, `new URL(path, base)`, numbers as `JSON.stringify` writes them, `Date.parse` of
//! HTTP dates, and the reference rules of `@codebot/user-errors`.
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde_json::{Map, Value, json};
use url::Url;

use crate::errors::AuthError;

/// `encodeURIComponent` keeps `A-Z a-z 0-9 - _ . ! ~ * ' ( )`.
const URI_COMPONENT: &AsciiSet =
    &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'!').remove(b'~').remove(b'*').remove(b'\'').remove(b'(').remove(b')');

pub fn encode_uri_component(value: &str) -> String {
    utf8_percent_encode(value, URI_COMPONENT).to_string()
}

/// `new URL(path, base).toString()`.
pub fn resolve(path: &str, base: &str) -> Result<Url, AuthError> {
    Url::parse(base).and_then(|base| base.join(path)).map_err(|_| AuthError::Fetch(None))
}

/// `Date.now()`.
pub fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

/// A JavaScript number as `JSON.stringify` writes it: an integer without a fraction.
pub fn number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else if value.is_finite() {
        json!(value)
    } else {
        Value::Null
    }
}

/// `typeof value === "number"` read as f64.
pub fn as_number(value: &Value) -> Option<f64> {
    value.as_f64()
}

/// `Number.isSafeInteger(value)`.
pub fn is_safe_integer(value: &Value) -> bool {
    value.as_f64().is_some_and(|n| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0)
}

/// `decodeRecord(value, label)`: an object that is not an array.
pub fn record<'a>(value: &'a Value, label: &str) -> Result<&'a Map<String, Value>, AuthError> {
    value.as_object().ok_or_else(|| AuthError::message(format!("Invalid {label}.")))
}

/// `requiredString(record, field)`.
pub fn required_string(record: &Map<String, Value>, field: &str) -> Result<String, AuthError> {
    record.get(field).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| AuthError::message(format!("Invalid {field}.")))
}

/// `requiredNumber(record, field)`.
pub fn required_number(record: &Map<String, Value>, field: &str) -> Result<Value, AuthError> {
    match record.get(field) {
        Some(value @ Value::Number(_)) => Ok(value.clone()),
        _ => Err(AuthError::message(format!("Invalid {field}."))),
    }
}

/// `requiredBoolean(record, field)`.
pub fn required_boolean(record: &Map<String, Value>, field: &str) -> Result<bool, AuthError> {
    record.get(field).and_then(Value::as_bool).ok_or_else(|| AuthError::message(format!("Invalid {field}.")))
}

/// `nullableNumber(record, field)`: `undefined` is refused like any other non-number.
pub fn nullable_number(record: &Map<String, Value>, field: &str) -> Result<Value, AuthError> {
    match record.get(field) {
        Some(Value::Null) => Ok(Value::Null),
        Some(value @ Value::Number(_)) => Ok(value.clone()),
        _ => Err(AuthError::message(format!("Invalid {field}."))),
    }
}

/// `record.field` as JavaScript reads it: a missing field is `undefined`.
pub fn field<'a>(record: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    record.get(name)
}

/// `Date.parse(text)` for the HTTP date forms (IMF-fixdate, RFC 850, asctime); NaN otherwise.
pub fn parse_http_date(text: &str) -> f64 {
    httpdate::parse_http_date(text.trim())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as f64)
        .unwrap_or(f64::NAN)
}

static REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9_-]{0,15}(?:/[A-Za-z0-9_.-]{1,40}){1,3}$").unwrap());
static REFERENCE_PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.-]{1,40}$").unwrap());
static REFERENCE_CARRIER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|\s)(?:[A-Z]\w*)?Error\[ref:([^\]\s]{1,64})\]:").unwrap());
static ERRNO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[a-z]+\s+)?(E[A-Z_]+)(?:[:\s]|$)").unwrap());
static CODE_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(SQLITE_[A-Z_]+|ERR_[A-Z_]+|E(?:CONN|NOT|AI_|TIMEDOUT)[A-Z_]*)\b").unwrap());
static HTTP_STATUS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:HTTP )?([1-5]\d\d)(?:\b|:)").unwrap());
static NETWORK_MESSAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:TypeError: )?(?:Failed to fetch|fetch failed|Network request failed|Load failed|NetworkError when attempting to fetch resource\.)$").unwrap()
});
static MESSAGE_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:Error invoking remote method '[^']+':\s*|(?:[A-Z]\w*)?Error(?:\[ref:[^\]\s]*\])?:\s*)").unwrap()
});

/// `safeReference(value)`.
pub fn safe_reference(value: &str) -> bool {
    (3..=64).contains(&value.len()) && REFERENCE.is_match(value)
}

/// `referenceFrom(...parts)`: the valid parts joined with `/`, when the result is a safe reference.
pub fn reference_from(parts: &[&str]) -> Option<String> {
    let safe: Vec<&str> = parts.iter().copied().filter(|part| REFERENCE_PART.is_match(part)).collect();
    if safe.is_empty() {
        return None;
    }
    let joined = safe.join("/");
    safe_reference(&joined).then_some(joined)
}

fn upper_tail(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_uppercase() || c == '_')
}

/// `codeReference(code)`.
fn code_reference(code: &str) -> Option<String> {
    if code.strip_prefix("SQLITE_").is_some_and(upper_tail) {
        return reference_from(&["sqlite", code]);
    }
    if code.strip_prefix("ERR_").is_some_and(upper_tail) || code.strip_prefix('E').is_some_and(upper_tail) {
        return reference_from(&["errno", code]);
    }
    reference_from(&["code", code])
}

/// `normalizeMessage`: the message without the error name prefixes (never a runtime error name).
pub fn normalize_message(text: &str) -> String {
    let mut rest = text.trim();
    loop {
        let runtime = ["TypeError:", "SyntaxError:", "ReferenceError:", "RangeError:"].iter().any(|name| rest.starts_with(name));
        match MESSAGE_PREFIX.find(rest) {
            Some(found) if !runtime && found.start() == 0 && found.end() > 0 => rest = &rest[found.end()..],
            _ => return rest.to_owned(),
        }
    }
}

/// The part of `errorReference(error)` that reads an `Error`'s message (an `Error` named `Error` without a code).
pub fn message_reference(text: &str) -> Option<String> {
    if let Some(carried) = REFERENCE_CARRIER.captures(text).and_then(|c| c.get(1)) {
        if safe_reference(carried.as_str()) {
            return Some(carried.as_str().to_owned());
        }
    }
    let message = normalize_message(text);
    let token = ERRNO
        .captures(&message)
        .and_then(|c| c.get(1))
        .or_else(|| CODE_TOKEN.captures(&message).and_then(|c| c.get(1)))
        .map(|m| m.as_str().to_owned());
    if let Some(token) = token {
        return code_reference(&token);
    }
    if let Some(status) = HTTP_STATUS.captures(&message).and_then(|c| c.get(1)) {
        return reference_from(&["http", status.as_str()]);
    }
    NETWORK_MESSAGE.is_match(&message).then(|| "network/fetch".to_owned())
}

/// JavaScript's white space and line terminators (`String.prototype.trim`).
pub fn is_js_space(c: char) -> bool {
    matches!(c, '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
        || ('\u{2000}'..='\u{200a}').contains(&c)
}

/// `value.trim()`.
pub fn trim(value: &str) -> &str {
    value.trim_matches(is_js_space)
}

/// `value.trimStart()`.
pub fn trim_start(value: &str) -> &str {
    value.trim_start_matches(is_js_space)
}

/// `value.length`: UTF-16 code units.
pub fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

/// `Buffer.from(text, "base64")`: both alphabets, characters outside them skipped, the end at the first `=`.
pub fn buffer_from_base64(text: &str) -> Vec<u8> {
    let mut bits: u32 = 0;
    let mut count = 0;
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    out
}

/// `buffer.toString("base64")`.
pub fn to_base64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Numbers as JavaScript reads them: every number is a double, so integers past 2^53 lose their low digits.
pub fn js_numbers(value: Value) -> Value {
    match value {
        Value::Number(number) if number.as_f64().is_some_and(|n| n.abs() >= 9_007_199_254_740_992.0) => {
            number.as_f64().map(number_value).unwrap_or(Value::Null)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(js_numbers).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(key, item)| (key, js_numbers(item))).collect()),
        other => other,
    }
}

fn number_value(value: f64) -> Value {
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// `response.json()`: the body as UTF-8 (a byte order mark dropped, bad bytes replaced) through `JSON.parse`, with
/// V8's `SyntaxError` text on failure.
pub fn parse_json_body(body: &[u8]) -> Result<Value, AuthError> {
    let text = String::from_utf8_lossy(body);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    match serde_json::from_str::<Value>(text) {
        Ok(value) => Ok(js_numbers(value)),
        Err(_) => Err(AuthError::Syntax(crate::json_errors::v8_json_error(text))),
    }
}

/// Random bytes as base64url without padding (`randomBytes(n).toString("base64url")`).
pub fn random_base64url(len: usize) -> String {
    use base64::Engine;
    use rand::RngCore;
    let mut bytes = vec![0u8; len];
    rand::rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_components_are_encoded_like_javascript() {
        assert_eq!(encode_uri_component("a b/c?d=e&f"), "a%20b%2Fc%3Fd%3De%26f");
        assert_eq!(encode_uri_component("-_.!~*'()"), "-_.!~*'()");
        assert_eq!(encode_uri_component("é"), "%C3%A9");
    }

    #[test]
    fn urls_resolve_like_new_url() {
        assert_eq!(resolve("/v1/me", "https://api.example.com").unwrap().as_str(), "https://api.example.com/v1/me");
        assert_eq!(resolve("/a?x=1", "http://127.0.0.1:8787").unwrap().as_str(), "http://127.0.0.1:8787/a?x=1");
        assert_eq!(resolve("https://cdn.example/a.png", "https://api.example.com").unwrap().as_str(), "https://cdn.example/a.png");
    }

    #[test]
    fn numbers_are_written_like_json_stringify() {
        assert_eq!(number(1.0).to_string(), "1");
        assert_eq!(number(1.5).to_string(), "1.5");
        assert_eq!(number(1_700_000_000_000.0).to_string(), "1700000000000");
    }

    #[test]
    fn references_follow_user_errors() {
        assert_eq!(reference_from(&["http", "401", "unauthorized"]).as_deref(), Some("http/401/unauthorized"));
        assert_eq!(reference_from(&["http", "404", "has space"]).as_deref(), Some("http/404"));
        assert_eq!(reference_from(&["auth", "network", ""]).as_deref(), Some("auth/network"));
        assert_eq!(message_reference("Invalid id."), None);
        assert_eq!(message_reference("fetch failed").as_deref(), Some("network/fetch"));
        assert_eq!(message_reference("ECONNREFUSED: refused").as_deref(), Some("errno/ECONNREFUSED"));
        assert_eq!(message_reference("Error[ref:auth/x]: y").as_deref(), Some("auth/x"));
        assert_eq!(message_reference("503 Service Unavailable").as_deref(), Some("http/503"));
        assert_eq!(normalize_message("Error invoking remote method 'a:b': Error: TypeError: fetch failed"), "TypeError: fetch failed");
    }

    #[test]
    fn http_dates_parse() {
        assert_eq!(parse_http_date("Thu, 01 Jan 1970 00:00:01 GMT"), 1000.0);
        assert!(parse_http_date("soon").is_nan());
    }
}
