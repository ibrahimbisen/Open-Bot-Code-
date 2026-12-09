//! JavaScript value rules the services need to write files byte for byte like the TypeScript code:
//! `JSON.stringify(value, null, 2)` (key order of JS objects, number text of `Number.prototype.toString`).
use serde_json::Value;

/// True for a key that JS objects order first (an array index: "0", "7", "42", up to 2^32 - 2).
pub fn is_array_index(key: &str) -> bool {
    if key.is_empty() || key.len() > 10 || !key.bytes().all(|b| b.is_ascii_digit()) || (key.len() > 1 && key.starts_with('0')) {
        return false;
    }
    key.parse::<u64>().is_ok_and(|n| n < u64::from(u32::MAX))
}

/// The own keys of a JS object built by assigning `entries` in turn (`object[key] = value`, as `JSON.parse` does):
/// array indexes first in number order, then the other keys in insertion order. A repeated key keeps its first place
/// and takes the last value.
pub fn object_order<T>(entries: Vec<(String, T)>) -> Vec<(String, T)> {
    let mut out: Vec<(String, T)> = Vec::with_capacity(entries.len());
    let mut places = std::collections::HashMap::new();
    for (key, value) in entries {
        match places.get(&key) {
            Some(&place) => out[place] = (key, value),
            None => {
                places.insert(key.clone(), out.len());
                out.push((key, value));
            }
        }
    }
    let (mut indexes, names): (Vec<_>, Vec<_>) = out.into_iter().partition(|(key, _)| is_array_index(key));
    indexes.sort_by_key(|(key, _)| key.parse::<u64>().unwrap_or(0));
    indexes.extend(names);
    indexes
}

/// A JS number as JSON: whole numbers as integers (`3`, not `3.0`), others as doubles, NaN and the infinities as
/// `null` (what `JSON.stringify` writes for them).
pub fn number_value(value: f64) -> Value {
    const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
    if value.fract() == 0.0 && value.abs() <= MAX_SAFE {
        // `-0` prints as `0` in JS too.
        return Value::from(value as i64);
    }
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// `Number.prototype.toString()` for a finite double (`JSON.stringify` writes `null` for the others).
pub fn number_text(value: f64) -> String {
    if !value.is_finite() {
        return "null".to_owned();
    }
    if value == 0.0 {
        return "0".to_owned();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    // `{:e}` gives the shortest digits that read back to the same double, like the JS algorithm.
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((scientific.as_str(), "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i64;
    let n = exponent.parse::<i64>().unwrap_or(0) + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let e_sign = if e >= 0 { "+" } else { "-" };
        if k == 1 { format!("{digits}e{e_sign}{}", e.abs()) } else { format!("{}.{}e{e_sign}{}", &digits[..1], &digits[1..], e.abs()) }
    };
    format!("{sign}{body}")
}

fn number_of(number: &serde_json::Number) -> String {
    number_text(number.as_f64().unwrap_or(0.0))
}

/// `JSON.stringify(value, null, 2)` of a value read with `JSON.parse` (objects in JS key order).
pub fn stringify_pretty(value: &Value) -> String {
    let mut out = String::new();
    write(&mut out, value, 0);
    out
}

fn write(out: &mut String, value: &Value, depth: usize) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number_of(n)),
        Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for (index, item) in items.iter().enumerate() {
                out.push_str(&"  ".repeat(depth + 1));
                write(out, item, depth + 1);
                out.push_str(if index + 1 < items.len() { ",\n" } else { "\n" });
            }
            out.push_str(&"  ".repeat(depth));
            out.push(']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            let ordered = object_order(map.iter().map(|(k, v)| (k.clone(), v)).collect());
            out.push_str("{\n");
            for (index, (key, item)) in ordered.iter().enumerate() {
                out.push_str(&"  ".repeat(depth + 1));
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push_str(": ");
                write(out, item, depth + 1);
                out.push_str(if index + 1 < ordered.len() { ",\n" } else { "\n" });
            }
            out.push_str(&"  ".repeat(depth));
            out.push('}');
        }
    }
}

/// The value with its numbers as JS keeps them (`number_value`: `7.0` becomes `7`), for results built from `f64`s.
pub fn js_numbers(value: Value) -> Value {
    match value {
        Value::Number(n) => n.as_f64().map_or(Value::Number(n), number_value),
        Value::Array(items) => Value::Array(items.into_iter().map(js_numbers).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, js_numbers(v))).collect()),
        other => other,
    }
}

/// `JSON.stringify(value)` (no spaces) of a value read with `JSON.parse` (objects in JS key order).
pub fn stringify(value: &Value) -> String {
    let mut out = String::new();
    write_compact(&mut out, value);
    out
}

fn write_compact(out: &mut String, value: &Value) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_compact(out, item);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (index, (key, item)) in object_order(map.iter().map(|(k, v)| (k.clone(), v)).collect()).into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(&key).unwrap_or_default());
                out.push(':');
                write_compact(out, item);
            }
            out.push('}');
        }
        scalar => write(out, scalar, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compact_stringify_matches_json_stringify() {
        let value: Value = serde_json::from_str(r#"{"b":1.0,"10":[1e21,0.5,{}],"a":{"x":null,"y":"\u0001\"é"},"2":true}"#).expect("json");
        assert_eq!(stringify(&value), r#"{"2":true,"10":[1e+21,0.5,{}],"b":1,"a":{"x":null,"y":"\u0001\"é"}}"#);
        assert_eq!(stringify(&json!([])), "[]");
    }

    #[test]
    fn numbers_print_like_javascript() {
        let cases: [(f64, &str); 14] = [
            (1.0, "1"),
            (1.5, "1.5"),
            (-2.25, "-2.25"),
            (100.0, "100"),
            (0.1, "0.1"),
            (0.000001, "0.000001"),
            (1e-7, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (1e21, "1e+21"),
            (1.2345e22, "1.2345e+22"),
            (123456789012345680000.0, "123456789012345680000"),
            (-0.0, "0"),
            (9007199254740993.0, "9007199254740992"),
            (0.30000000000000004, "0.30000000000000004"),
        ];
        for (value, text) in cases {
            assert_eq!(number_text(value), text, "{value}");
        }
    }

    #[test]
    fn objects_put_array_indexes_first() {
        assert!(is_array_index("0") && is_array_index("42") && is_array_index("4294967294"));
        assert!(!is_array_index("") && !is_array_index("01") && !is_array_index("-1") && !is_array_index("4294967295") && !is_array_index("1.5"));
        let value: Value = serde_json::from_str(r#"{"b":1,"10":2,"a":{"x":[1,{}],"y":[]},"2":"\u0001\n"}"#).expect("json");
        assert_eq!(
            stringify_pretty(&value),
            "{\n  \"2\": \"\\u0001\\n\",\n  \"10\": 2,\n  \"b\": 1,\n  \"a\": {\n    \"x\": [\n      1,\n      {}\n    ],\n    \"y\": []\n  }\n}"
        );
        assert_eq!(stringify_pretty(&json!({"v": 1.0, "w": "é/\u{2028}"})), "{\n  \"v\": 1,\n  \"w\": \"é/\u{2028}\"\n}");
        assert_eq!((number_value(3.0), number_value(-0.0), number_value(2.5), number_value(f64::NAN)), (json!(3), json!(0), json!(2.5), Value::Null));
        let owned = |pairs: &[(&str, i32)]| pairs.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect::<Vec<_>>();
        let assigned = object_order(owned(&[("b", 1), ("7", 2), ("b", 3), ("a", 4), ("3", 5)]));
        assert_eq!(assigned, owned(&[("3", 5), ("7", 2), ("b", 3), ("a", 4)]));
    }
}
