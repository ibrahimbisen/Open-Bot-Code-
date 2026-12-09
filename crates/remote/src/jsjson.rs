//! JSON the way JavaScript reads and writes it, for the action tap: the tap rewrites driver answers and the result has to be
//! byte-equal to what `JSON.stringify` printed in `cua-driver-action-tap.ts`.
//!
//! Differences from plain serde_json that matter here: object keys that look like array indexes come first in ascending order
//! (every JS engine does this), numbers print like `Number.prototype.toString` (`1`, not `1.0`; `1e+21`), and integers beyond
//! 2^53 make `parseAnswerLine` give up (the line is then passed on unchanged). Not matched: lone surrogate escapes (`"\ud800"`)
//! and nesting deeper than serde_json's limit make parsing fail, so such a line is passed on unchanged.

use serde_json::{Map, Number, Value};

pub const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// UTF-16 length, the `.length` of a JS string.
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

pub fn is_record(value: &Value) -> bool {
    value.is_object()
}

/// `typeof value === "number" && Number.isFinite(value)`.
pub fn number_in(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(n)) => n.as_f64().filter(|f| f.is_finite()),
        _ => None,
    }
}

/// A number as a JSON value: integer-valued doubles become integers, so they print like in JS.
pub fn num_value(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() <= MAX_SAFE_INTEGER {
        Value::Number(Number::from(value as i64))
    } else {
        Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

/// `String(number)` / `Number.prototype.toString()` for finite values.
pub fn js_number(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    if !value.is_finite() {
        return "null".into();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n = exponent.parse::<i32>().unwrap_or(0) + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let exp = format!("e{}{}", if e < 0 { '-' } else { '+' }, e.abs());
        if k == 1 { format!("{digits}{exp}") } else { format!("{}.{}{exp}", &digits[..1], &digits[1..]) }
    };
    format!("{sign}{body}")
}

fn number_text(n: &Number) -> String {
    if let Some(i) = n.as_i64() {
        i.to_string()
    } else if let Some(u) = n.as_u64() {
        u.to_string()
    } else {
        js_number(n.as_f64().unwrap_or(0.0))
    }
}

/// Canonical array index keys: "0", "1", ... up to 2^32 - 2.
fn array_index(key: &str) -> Option<u32> {
    if key.is_empty() || key.len() > 10 || (key.len() > 1 && key.starts_with('0')) || !key.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    key.parse::<u64>().ok().filter(|n| *n < u64::from(u32::MAX)).map(|n| n as u32)
}

/// Own keys in JS order: array indexes ascending, then the other keys in insertion order.
pub fn ordered_entries(map: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut indexed: Vec<(u32, &String, &Value)> = vec![];
    let mut rest = vec![];
    for (key, value) in map {
        match array_index(key) {
            Some(i) => indexed.push((i, key, value)),
            None => rest.push((key, value)),
        }
    }
    indexed.sort_by_key(|(i, _, _)| *i);
    indexed.into_iter().map(|(_, k, v)| (k, v)).chain(rest).collect()
}

/// The same value with every object in JS key order.
pub fn normalize(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            let entries: Vec<(String, Value)> = {
                let order: Vec<String> = ordered_entries(&map).into_iter().map(|(k, _)| k.clone()).collect();
                let mut map = map;
                order.into_iter().filter_map(|k| map.remove(&k).map(|v| (k, v))).collect()
            };
            for (k, v) in entries {
                out.insert(k, normalize(v));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(normalize).collect()),
        other => other,
    }
}

/// `JSON.parse`, with object keys in JS order.
pub fn parse(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text).ok().map(normalize)
}

fn has_unsafe_integer(value: &Value) -> bool {
    match value {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                (i as f64).abs() > MAX_SAFE_INTEGER
            } else if let Some(u) = n.as_u64() {
                (u as f64) > MAX_SAFE_INTEGER
            } else {
                n.as_f64().is_some_and(|f| f.is_finite() && f.fract() == 0.0 && f.abs() > MAX_SAFE_INTEGER)
            }
        }
        Value::Array(items) => items.iter().any(has_unsafe_integer),
        Value::Object(map) => map.values().any(has_unsafe_integer),
        _ => false,
    }
}

/// `parseAnswerLine`: an object, or nothing when the text is not JSON or holds an integer JS cannot keep exactly.
pub fn parse_answer_line(line: &str) -> Option<Map<String, Value>> {
    let value = serde_json::from_str::<Value>(line).ok()?;
    if has_unsafe_integer(&value) {
        return None;
    }
    match normalize(value) {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn write_string(text: &str, out: &mut String) {
    // serde_json escapes the same characters as JSON.stringify (`"`, `\`, control characters; lower-case \u00xx).
    out.push_str(&serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into()));
}

fn write_value(value: &Value, strings: Option<&dyn Fn(&str) -> String>, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number_text(n)),
        Value::String(s) => match strings {
            Some(map) => write_string(&map(s), out),
            None => write_string(s, out),
        },
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(item, strings, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (key, item)) in ordered_entries(map).into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(key, out);
                out.push(':');
                write_value(item, strings, out);
            }
            out.push('}');
        }
    }
}

/// `JSON.stringify(value)`.
pub fn stringify(value: &Value) -> String {
    let mut out = String::new();
    write_value(value, None, &mut out);
    out
}

/// `JSON.stringify(value, (key, v) => typeof v === "string" ? map(v) : v)`.
pub fn stringify_with(value: &Value, strings: &dyn Fn(&str) -> String) -> String {
    let mut out = String::new();
    write_value(value, Some(strings), &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_print_like_javascript() {
        let cases = [
            (1.0, "1"),
            (-0.0, "0"),
            (0.1, "0.1"),
            (1e21, "1e+21"),
            (1.5e-7, "1.5e-7"),
            (123456789012345680000.0, "123456789012345680000"),
            (1e-6, "0.000001"),
            (0.000001234, "0.000001234"),
            (-12.5, "-12.5"),
            (4.35, "4.35"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
        ];
        for (value, text) in cases {
            assert_eq!(js_number(value), text, "{value}");
        }
    }

    #[test]
    fn index_keys_come_first_in_ascending_order() {
        let value = parse(r#"{"b":1,"10":2,"2":3,"a":4,"01":5}"#).unwrap();
        assert_eq!(stringify(&value), r#"{"2":3,"10":2,"b":1,"a":4,"01":5}"#);
    }

    #[test]
    fn unsafe_integers_stop_parse_answer_line() {
        assert!(parse_answer_line(r#"{"a":9007199254740993}"#).is_none());
        assert!(parse_answer_line(r#"{"a":9007199254740991}"#).is_some());
        assert!(parse_answer_line(r#"{"a":[1e30]}"#).is_none());
        assert!(parse_answer_line(r#"{"a":1.5}"#).is_some());
        assert!(parse_answer_line("[1]").is_none());
        assert!(parse_answer_line("nope").is_none());
    }

    #[test]
    fn whole_numbers_print_without_a_fraction() {
        let value = parse(r#"{"a":2.0,"b":1e2,"c":"x\u0001\n"}"#).unwrap();
        assert_eq!(stringify(&value), r#"{"a":2,"b":100,"c":"x\u0001\n"}"#);
        assert_eq!(stringify(&json!({"n": num_value(3.0)})), r#"{"n":3}"#);
    }
}
