//! The JavaScript rules that the TypeScript handlers rely on: `String.length` (UTF-16 units), `trim()` and `\s`, the
//! `isDynamicRecord` object test, `String.slice` in UTF-16 units, `JSON.stringify` text and `Date#toISOString`.
use serde_json::Value;

/// `String.prototype.length`.
pub fn len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// A character of `\s` and of the set that `String.prototype.trim` removes.
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{b}'
            | '\u{c}'
            | '\r'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

/// `String.prototype.trim`.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `text.replace(/\s+/g, " ")`.
pub fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        if is_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// `String.prototype.toLocaleLowerCase` in the app's locale (English).
pub fn lower(text: &str) -> String {
    text.to_lowercase()
}

/// `text.slice(start, end)` in UTF-16 units. A cut inside a surrogate pair keeps that half as U+FFFD (Rust strings
/// cannot hold a lone surrogate; the page shows a lone surrogate as U+FFFD).
pub fn slice(text: &str, start: usize, end: usize) -> String {
    let mut out = String::new();
    let mut at = 0usize;
    for c in text.chars() {
        if at >= end {
            break;
        }
        let width = c.len_utf16();
        if at >= start && at + width <= end {
            out.push(c);
        } else if at + width > start {
            out.push('\u{fffd}');
        }
        at += width;
    }
    out
}

/// `text.indexOf(needle)` in UTF-16 units, `None` for -1.
pub fn index_of(text: &str, needle: &str) -> Option<usize> {
    text.find(needle).map(|byte| len(&text[..byte]))
}

/// `isDynamicRecord`: an object that is not null and not an array.
pub fn is_record(value: &Value) -> bool {
    value.is_object()
}

/// `isString(value) && value.length <= max`.
pub fn bounded(value: &Value, max: usize) -> bool {
    value.as_str().is_some_and(|text| len(text) <= max)
}

/// `isIdentifier`: a string of 1 to 128 UTF-16 units.
pub fn identifier(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.is_empty() && len(text) <= 128)
}

/// `JSON.stringify(value)` for the values these handlers store (objects keep their key order).
pub fn stringify(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// `new Date(ms).toISOString()`.
pub fn iso(ms: i64) -> String {
    codebot_db::schema::iso_from_millis(ms)
}

/// `Date.now()`.
pub fn now_ms() -> i64 {
    codebot_db::schema::now_millis()
}

/// `String(value)` for a number of a message value.
pub fn number_text(value: usize) -> String {
    value.to_string()
}

/// A JavaScript number as JSON: a whole number is written without `.0` (`JSON.stringify(1)` is `1`), `NaN` is `null`.
pub fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        Value::from(value as i64)
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javascript_text_rules() {
        assert_eq!(len("a😀"), 3);
        assert_eq!(trim("\u{feff} a \u{a0}\n"), "a");
        assert_eq!(trim("\u{85}a"), "\u{85}a");
        assert_eq!(collapse_spaces(" a \t\n b "), " a b ");
        assert_eq!(slice("abcdef", 1, 4), "bcd");
        assert_eq!(slice("a😀b", 0, 2), "a\u{fffd}");
        assert_eq!(slice("a😀b", 2, 4), "\u{fffd}b");
        assert_eq!(slice("a😀b", 1, 3), "😀");
        assert_eq!(index_of("😀ab", "a"), Some(2));
        assert_eq!(index_of("ab", "z"), None);
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
    }
}
