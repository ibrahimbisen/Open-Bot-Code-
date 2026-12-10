//! JavaScript string and number rules that the TypeScript code relies on.
use serde_json::Value;

/// `String.prototype.trim` white space: the Unicode `White_Space` set plus U+FEFF.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
            | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

/// `text.trim()`.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// `text.length`: UTF-16 code units.
pub fn length(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// `text.slice(0, units)` in UTF-16 code units. A cut inside a surrogate pair keeps the lone half in JavaScript; a
/// Rust string cannot hold it, so U+FFFD stands for it (as `Buffer.from(text)` would write it).
pub fn slice_units(text: &str, units: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let width = c.len_utf16();
        if used + width > units {
            if used < units {
                out.push('\u{fffd}');
            }
            break;
        }
        out.push(c);
        used += width;
    }
    out
}

/// `Math.round(value)`: halves go up.
pub fn round(value: f64) -> f64 {
    let floor = value.floor();
    if value - floor >= 0.5 { floor + 1.0 } else { floor }
}

/// A number as `JSON.stringify` writes it: integers without a fraction.
pub fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        Value::from(value as i64)
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

/// `typeof value === "string" ? value : undefined`.
pub fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

/// `(seconds).toFixed(1)` for log lines.
pub fn fixed1(value: f64) -> String {
    format!("{:.1}", round(value * 10.0) / 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_follow_javascript() {
        assert_eq!(trim("\u{feff} a \u{a0}"), "a");
        assert_eq!(length("a😀"), 3);
        assert_eq!(slice_units("ab😀c", 3), "ab\u{fffd}");
        assert_eq!(slice_units("ab😀c", 4), "ab😀");
    }

    #[test]
    fn numbers_follow_javascript() {
        assert_eq!(round(-0.5), 0.0);
        assert_eq!(round(2.5), 3.0);
        assert_eq!(round(-2.5), -2.0);
        assert_eq!(number(1.0).to_string(), "1");
        assert_eq!(number(0.75).to_string(), "0.75");
    }
}
