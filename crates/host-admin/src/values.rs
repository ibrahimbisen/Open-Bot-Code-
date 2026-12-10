//! The value checks of `@codebot/contracts/runtime-values` and the number rules of JavaScript, on JSON values. A JSON
//! number is a JS number: `5`, `5.0` and `5e0` are the same integer, and a whole number is written back without a
//! fraction, as `JSON.stringify` writes it.
use serde_json::{Map, Value};

/// `Number.MAX_SAFE_INTEGER`.
pub const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// `isDynamicRecord`: an object that is not an array (JSON has no other objects).
pub fn record(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

/// `isNumber`: the JS number of a JSON number.
pub fn number(value: &Value) -> Option<f64> {
    value.as_f64()
}

/// `Number.isInteger(value)` (for a number value) as a whole number, or `None`.
pub fn integer(value: &Value) -> Option<f64> {
    number(value).filter(|n| n.is_finite() && n.fract() == 0.0)
}

/// `Number.isSafeInteger(value)`.
pub fn safe_integer(value: &Value) -> Option<i64> {
    integer(value).filter(|n| n.abs() <= MAX_SAFE_INTEGER).map(|n| n as i64)
}

/// `integerInRange(value, minimum, maximum)` (ipc-bounded-values.ts): an integer from `minimum` to `maximum`.
pub fn integer_in_range(value: &Value, minimum: i64, maximum: i64) -> Option<i64> {
    integer(value).filter(|n| *n >= minimum as f64 && *n <= maximum as f64).map(|n| n as i64)
}

/// `isString`.
pub fn string(value: &Value) -> Option<&str> {
    value.as_str()
}

/// `isBoolean`.
pub fn boolean(value: &Value) -> Option<bool> {
    value.as_bool()
}

/// `isOneOf(list, value)` for a list of texts.
pub fn one_of<'a>(list: &[&'static str], value: &'a Value) -> Option<&'a str> {
    value.as_str().filter(|text| list.contains(text))
}

/// `isOneOf(list, value)` for a list of numbers (`===`: `5.0` is `5`).
pub fn one_of_numbers(list: &[i64], value: &Value) -> Option<i64> {
    integer(value).map(|n| n as i64).filter(|n| list.contains(n))
}

/// A field of a record; an absent field is `undefined`, which no check accepts.
pub fn field<'a>(record: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    record.get(name)
}

/// The length of a JS string: UTF-16 code units.
pub fn js_length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// A whole number as JSON writes it.
pub fn int(value: i64) -> Value {
    Value::from(value)
}

/// A JS number as `JSON.stringify` writes it: a whole number without a fraction.
pub fn js_number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() <= MAX_SAFE_INTEGER {
        Value::from(value as i64)
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

/// `{ ...value }` of a JSON value for a copy that keeps whole numbers whole (a value of the renderer may say `5.0`).
pub fn normalized(value: &Value) -> Value {
    match value {
        Value::Number(n) => match n.as_f64() {
            Some(f) if !n.is_i64() && !n.is_u64() => js_number(f),
            _ => value.clone(),
        },
        Value::Array(items) => Value::Array(items.iter().map(normalized).collect()),
        Value::Object(fields) => Value::Object(fields.iter().map(|(k, v)| (k.clone(), normalized(v))).collect()),
        _ => value.clone(),
    }
}

/// Whether a key is an array index of JS (`"0"`, `"17"`; below 2^32 - 1, no leading zero): an object lists these first,
/// in number order.
fn index_key(key: &str) -> Option<u32> {
    if key.is_empty() || (key.len() > 1 && key.starts_with('0')) || !key.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    key.parse::<u32>().ok().filter(|index| *index != u32::MAX)
}

/// The value with the property order of JS objects in every object: the index keys first in number order, then the
/// other keys in the order they were added. Every answer and file of these handlers was a JS object before
/// `JSON.stringify`, and a parsed file is read in this order.
pub fn js_order(value: Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(js_order).collect()),
        Value::Object(fields) => {
            let mut indexed = Vec::new();
            let mut named = Map::new();
            for (key, field) in fields {
                match index_key(&key) {
                    Some(index) => indexed.push((index, key, js_order(field))),
                    None => {
                        named.insert(key, js_order(field));
                    }
                }
            }
            if indexed.is_empty() {
                return Value::Object(named);
            }
            indexed.sort_by_key(|(index, _, _)| *index);
            let mut ordered: Map<String, Value> = indexed.into_iter().map(|(_, key, field)| (key, field)).collect();
            ordered.extend(named);
            Value::Object(ordered)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn javascript_property_order() {
        let ordered = js_order(json!({ "b": 1, "10": 2, "a": { "z": 1, "2": 2, "01": 3 }, "1": 4, "4294967295": 5 }));
        assert_eq!(ordered.to_string(), r#"{"1":4,"10":2,"b":1,"a":{"2":2,"z":1,"01":3},"4294967295":5}"#);
    }

    #[test]
    fn javascript_number_rules() {
        assert_eq!(safe_integer(&json!(5.0)), Some(5));
        assert_eq!(safe_integer(&json!(5.5)), None);
        assert_eq!(safe_integer(&json!(9_007_199_254_740_992u64)), None);
        assert_eq!(safe_integer(&json!("5")), None);
        assert_eq!(integer_in_range(&json!(20), 1, 20), Some(20));
        assert_eq!(integer_in_range(&json!(21), 1, 20), None);
        assert_eq!(one_of_numbers(&[64, 128], &json!(128.0)), Some(128));
        assert_eq!(js_length("a\u{1F600}"), 3);
        assert_eq!(normalized(&json!({ "a": [5.0, 1.5], "b": 3 })).to_string(), r#"{"a":[5,1.5],"b":3}"#);
    }
}
