//! The JavaScript value rules that the input checks of the contracts use (`runtime-values.ts`,
//! `ipc-bounded-values.ts`), for values that came through `JSON.parse` or a structured clone.
use serde_json::{Map, Value};

/// `INPUT_LIMITS.identifier`.
pub const IDENTIFIER_LIMIT: usize = 128;
/// `Number.MAX_SAFE_INTEGER`.
pub const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// JavaScript `String.length`: UTF-16 code units.
pub fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn is_js_space(c: char) -> bool {
    codebot_catalog::is_js_space(c)
}

/// `String.prototype.trim`.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// `text.slice(0, end)` in UTF-16 code units. A cut inside a surrogate pair keeps the lone half in JavaScript; a Rust
/// string cannot hold it, so the whole character is left out.
pub fn js_slice_to(text: &str, end: usize) -> &str {
    let mut units = 0;
    for (index, c) in text.char_indices() {
        units += c.len_utf16();
        if units > end {
            return &text[..index];
        }
    }
    text
}

/// `text.slice(-count)` in UTF-16 code units (the last `count` units).
pub fn js_slice_last(text: &str, count: usize) -> &str {
    let total = js_len(text);
    if count >= total {
        return text;
    }
    let skip = total - count;
    let mut units = 0;
    for (index, c) in text.char_indices() {
        if units >= skip {
            return &text[index..];
        }
        units += c.len_utf16();
    }
    ""
}

/// `isBoundedString(value, maximum)`.
pub fn is_bounded_string(value: Option<&Value>, maximum: usize) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| js_len(text) <= maximum)
}

/// `isIdentifier(value)`.
pub fn is_identifier(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| !text.is_empty() && js_len(text) <= IDENTIFIER_LIMIT)
}

/// `integerInRange(value, minimum, maximum)`.
pub fn integer_in_range(value: Option<&Value>, minimum: f64, maximum: f64) -> bool {
    value.and_then(Value::as_f64).is_some_and(|n| n.is_finite() && n.fract() == 0.0 && n >= minimum && n <= maximum)
}

/// `isOneOf(values, value)` for string lists.
pub fn is_one_of(values: &[&str], value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| values.contains(&text))
}

/// `value === undefined`: a key that is not there. (A structured clone and `JSON.parse` never give `undefined` as
/// a value.)
pub fn is_undefined(value: Option<&Value>) -> bool {
    value.is_none()
}

/// `value === null`.
pub fn is_null(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Null))
}

/// `hasOnly(value, keys)`.
pub fn has_only(value: &Map<String, Value>, keys: &[&str]) -> bool {
    value.keys().all(|key| keys.contains(&key.as_str()))
}

/// The number of a JS number value as `f64`.
pub fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64)
}

/// A JS number as JSON: whole numbers as integers.
pub fn number_value(value: f64) -> Value {
    codebot_services::js::number_value(value)
}

/// `JSON.stringify(value)`.
pub fn stringify(value: &Value) -> String {
    codebot_services::js::stringify(value)
}

/// `isCrmDate`-style `new Date(ms).toISOString()`; `None` when the time is outside the range of a `Date`.
pub fn iso_string(ms: i64) -> Option<String> {
    (ms.abs() <= 8_640_000_000_000_000).then(|| codebot_workflows::schedule::to_iso(ms))
}

/// `Date.parse(text)` in the zone of this computer; `None` is NaN.
pub fn date_parse(text: &str) -> Option<i64> {
    codebot_workflows::jsdate::parse_local(text)
}

/// The current time as `Date.now()`.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

/// `${date.getFullYear()}-${MM}-${DD}` of the local date of `ms` in the zone of this computer (`localCrmDate`).
pub fn local_date(ms: i64) -> String {
    let local = codebot_workflows::zone::Zone::system().local_ms(ms);
    let (year, month, day) = codebot_workflows::schedule::civil_from_days(local.div_euclid(86_400_000));
    format!("{year}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_follow_javascript() {
        assert!(is_identifier(Some(&json!("a"))));
        assert!(!is_identifier(Some(&json!(""))));
        assert!(!is_identifier(Some(&json!("x".repeat(129)))));
        assert!(integer_in_range(Some(&json!(3.0)), 1.0, 5.0));
        assert!(!integer_in_range(Some(&json!(3.5)), 1.0, 5.0));
        assert!(!integer_in_range(Some(&json!("3")), 1.0, 5.0));
        assert_eq!(js_trim("\u{FEFF} a \u{3000}"), "a");
        assert_eq!(js_slice_to("héllo", 2), "hé");
        assert_eq!(js_slice_to("a😀b", 2), "a");
        assert_eq!(js_slice_last("sk_test_abcd", 4), "abcd");
        assert_eq!(js_slice_last("ab", 4), "ab");
        assert_eq!(iso_string(0).as_deref(), Some("1970-01-01T00:00:00.000Z"));
    }
}
