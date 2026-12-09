//! JavaScript semantics that the byte-identical codec needs: `Number#toString`, `JSON.stringify`
//! (key order, string escapes), `Number(text)` and UTF-16 string length.

use serde_json::Value;

/// `string.length` in JavaScript (UTF-16 code units).
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

pub const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

pub fn is_safe_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && value.abs() <= MAX_SAFE_INTEGER
}

/// The number of a JSON value as JavaScript sees it (always a double).
pub fn as_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        _ => None,
    }
}

/// `Number.prototype.toString()` for a finite double.
pub fn format_number(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    if !value.is_finite() {
        return "null".to_string();
    }
    let negative = value < 0.0;
    // Shortest round-trip digits: "d.ddde-7" or "de5".
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let k = digits.len() as i32;
    let n = exponent + 1;
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if k <= n && n <= 21 {
        out.push_str(&digits);
        out.push_str(&"0".repeat((n - k) as usize));
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.push_str(&"0".repeat((-n) as usize));
        out.push_str(&digits);
    } else {
        let e = n - 1;
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if e < 0 { '-' } else { '+' });
        out.push_str(&e.abs().to_string());
    }
    out
}

fn push_json_string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// An "array index" key: a canonical decimal integer below 2^32 - 1. JavaScript lists these first, ascending.
fn array_index(key: &str) -> Option<u32> {
    if key.is_empty() || key.len() > 10 || (key.len() > 1 && key.starts_with('0')) {
        return None;
    }
    if !key.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: u64 = key.parse().ok()?;
    (value < u64::from(u32::MAX)).then_some(value as u32)
}

fn write_value(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => out.push_str(&format_number(number.as_f64().unwrap_or(0.0))),
        Value::String(text) => push_json_string(out, text),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_value(out, item);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut indexed: Vec<(u32, &String, &Value)> = Vec::new();
            let mut named: Vec<(&String, &Value)> = Vec::new();
            for (key, item) in map {
                match array_index(key) {
                    Some(index) => indexed.push((index, key, item)),
                    None => named.push((key, item)),
                }
            }
            indexed.sort_by_key(|(index, _, _)| *index);
            let mut first = true;
            for (key, item) in indexed.iter().map(|(_, k, v)| (*k, *v)).chain(named) {
                if !first {
                    out.push(',');
                }
                first = false;
                push_json_string(out, key);
                out.push(':');
                write_value(out, item);
            }
            out.push('}');
        }
    }
}

/// `JSON.stringify(value)` without indentation.
pub fn stringify(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value);
    out
}

/// `String.prototype.trim` and `Number(text)` white space: WhiteSpace and LineTerminator. Unlike `char::is_whitespace`
/// this has U+FEFF and not U+0085 (NEXT LINE).
pub fn is_js_space(ch: char) -> bool {
    crate::wire::js_space(ch)
}

/// `text.trim()` in JavaScript.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// `Number(text)` for the forms a header can hold. `None` is NaN.
pub fn number_from_text(text: &str) -> Option<f64> {
    let trimmed = text.trim_matches(is_js_space);
    if trimmed.is_empty() {
        return Some(0.0);
    }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            if rest.is_empty() || !rest.chars().all(|c| c.is_digit(radix)) {
                return None;
            }
            return Some(rest.chars().fold(0.0, |acc, c| acc * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or(0))));
        }
    }
    let (sign, body) = match trimmed.as_bytes()[0] {
        b'+' => (1.0, &trimmed[1..]),
        b'-' => (-1.0, &trimmed[1..]),
        _ => (1.0, trimmed),
    };
    if body == "Infinity" {
        return Some(sign * f64::INFINITY);
    }
    // Decimal literal: digits [. digits] [e[+-]digits] or . digits ...
    let bytes = body.as_bytes();
    let mut index = 0;
    let int_digits = count_digits(bytes, &mut index);
    let mut frac_digits = 0;
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        frac_digits = count_digits(bytes, &mut index);
    }
    if int_digits + frac_digits == 0 {
        return None;
    }
    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        index += 1;
        if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
            index += 1;
        }
        if count_digits(bytes, &mut index) == 0 {
            return None;
        }
    }
    if index != bytes.len() {
        return None;
    }
    body.parse::<f64>().ok().map(|value| sign * value)
}

fn count_digits(bytes: &[u8], index: &mut usize) -> usize {
    let start = *index;
    while *index < bytes.len() && bytes[*index].is_ascii_digit() {
        *index += 1;
    }
    *index - start
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_print_like_javascript() {
        for (value, text) in [
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (1e-7, "1e-7"),
            (0.000001, "0.000001"),
            (0.1, "0.1"),
            (123456789012345680000.0, "123456789012345680000"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (-0.5, "-0.5"),
            (100.0, "100"),
            (-0.0, "0"),
            (2.5, "2.5"),
            (1.5e300, "1.5e+300"),
        ] {
            assert_eq!(format_number(value), text);
        }
    }

    #[test]
    fn number_from_text_matches_javascript() {
        assert_eq!(number_from_text("1e1"), Some(10.0));
        assert_eq!(number_from_text("0x10"), Some(16.0));
        assert_eq!(number_from_text(" 7 "), Some(7.0));
        assert_eq!(number_from_text("abc"), None);
        assert_eq!(number_from_text("1_0"), None);
        assert_eq!(number_from_text("."), None);
        assert_eq!(number_from_text("-0x10"), None);
        assert_eq!(number_from_text("inf"), None);
    }
}
