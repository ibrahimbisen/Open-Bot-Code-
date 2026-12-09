//! JavaScript values, for the `codebot_browser` code that the TypeScript runs on JS values rather than on JSON:
//! `undefined` as a value apart from an absent key, the infinities (`Number` of a long digit run), a function read
//! by a lookup in a plain object (`WAIT_STATES[state]` for `state` = `"toString"`), and the property order of a JS
//! object (array-index keys first, in ascending order, then insertion order).
//!
//! [`Js::from_json`] is `JSON.parse`; [`Js::to_json`] is `JSON.parse(JSON.stringify(value))`.

use crate::attention_prompts::js_number;
use crate::js_text::js_trim;
use crate::prompts::turn_context::js_number_string;
use serde_json::{Map, Value};

/// A JS value.
#[derive(Debug, Clone, PartialEq)]
pub enum Js {
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Js>),
    Obj(JsObj),
    /// A function: only the methods of `Object.prototype`, which JSON leaves out.
    Func,
}

static UNDEFINED: Js = Js::Undefined;

/// A plain JS object: its own properties in insertion order; [`JsObj::keys`] gives the JS order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct JsObj(Vec<(String, Js)>);

/// Whether `key` is an array index (a canonical numeric string below 2^32 - 1), which a JS object lists first.
pub fn array_index(key: &str) -> Option<u32> {
    let canonical = key == "0"
        || (!key.is_empty() && !key.starts_with('0') && key.bytes().all(|b| b.is_ascii_digit()));
    if !canonical {
        return None;
    }
    key.parse::<u32>().ok().filter(|n| *n < u32::MAX)
}

impl JsObj {
    pub fn new() -> Self {
        Self::default()
    }

    /// The property, if the object has it (`Some(Js::Undefined)` is a key that holds `undefined`).
    pub fn get(&self, key: &str) -> Option<&Js> {
        self.0
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    /// `object[key]`: `undefined` when absent.
    pub fn at(&self, key: &str) -> &Js {
        self.get(key).unwrap_or(&UNDEFINED)
    }

    /// `key in object`.
    pub fn has(&self, key: &str) -> bool {
        self.0.iter().any(|(name, _)| name == key)
    }

    /// `object[key] = value`: an existing key keeps its place.
    pub fn set(&mut self, key: impl Into<String>, value: Js) {
        let key = key.into();
        match self.0.iter_mut().find(|(name, _)| *name == key) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key, value)),
        }
    }

    /// `delete object[key]`.
    pub fn remove(&mut self, key: &str) -> Option<Js> {
        let index = self.0.iter().position(|(name, _)| name == key)?;
        Some(self.0.remove(index).1)
    }

    /// `const { a, b, ...rest } = object`: the rest.
    pub fn without(&self, keys: &[&str]) -> JsObj {
        let mut rest = JsObj::new();
        for (key, value) in self.entries() {
            if !keys.contains(&key) {
                rest.set(key, value.clone());
            }
        }
        rest
    }

    /// `Object.keys(object)`: array indexes ascending, then the other keys in insertion order.
    pub fn keys(&self) -> Vec<&str> {
        self.entries().into_iter().map(|(key, _)| key).collect()
    }

    /// `Object.entries(object)`, in the order of [`JsObj::keys`].
    pub fn entries(&self) -> Vec<(&str, &Js)> {
        let mut indexes: Vec<(u32, &str, &Js)> = self
            .0
            .iter()
            .filter_map(|(key, value)| array_index(key).map(|n| (n, key.as_str(), value)))
            .collect();
        indexes.sort_by_key(|(n, _, _)| *n);
        let mut out: Vec<(&str, &Js)> = indexes
            .into_iter()
            .map(|(_, key, value)| (key, value))
            .collect();
        out.extend(
            self.0
                .iter()
                .filter(|(key, _)| array_index(key).is_none())
                .map(|(key, value)| (key.as_str(), value)),
        );
        out
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Js {
    /// `JSON.parse` of the JSON text of `value`.
    pub fn from_json(value: &Value) -> Js {
        match value {
            Value::Null => Js::Null,
            Value::Bool(b) => Js::Bool(*b),
            Value::Number(n) => Js::Num(n.as_f64().unwrap_or(f64::NAN)),
            Value::String(text) => Js::Str(text.clone()),
            Value::Array(items) => Js::Arr(items.iter().map(Js::from_json).collect()),
            Value::Object(map) => {
                let mut object = JsObj::new();
                for (key, item) in map {
                    object.set(key.clone(), Js::from_json(item));
                }
                Js::Obj(object)
            }
        }
    }

    /// An optional JSON value: `None` is `undefined`.
    pub fn from_option(value: Option<&Value>) -> Js {
        value.map_or(Js::Undefined, Js::from_json)
    }

    /// `JSON.parse(JSON.stringify(value))`: `None` where JSON has no value (`undefined`, a function).
    pub fn to_json(&self) -> Option<Value> {
        match self {
            Js::Undefined | Js::Func => None,
            Js::Null => Some(Value::Null),
            Js::Bool(b) => Some(Value::Bool(*b)),
            Js::Num(x) if x.is_finite() => Some(js_number(*x)),
            Js::Num(_) => Some(Value::Null),
            Js::Str(text) => Some(Value::String(text.clone())),
            Js::Arr(items) => Some(Value::Array(
                items
                    .iter()
                    .map(|item| item.to_json().unwrap_or(Value::Null))
                    .collect(),
            )),
            Js::Obj(object) => {
                let mut map = Map::new();
                for (key, item) in object.entries() {
                    if let Some(value) = item.to_json() {
                        map.insert(key.to_string(), value);
                    }
                }
                Some(Value::Object(map))
            }
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Js::Str(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_obj(&self) -> Option<&JsObj> {
        match self {
            Js::Obj(object) => Some(object),
            _ => None,
        }
    }

    pub fn is_undefined(&self) -> bool {
        matches!(self, Js::Undefined)
    }

    /// `value === null || value === undefined`.
    pub fn is_nullish(&self) -> bool {
        matches!(self, Js::Undefined | Js::Null)
    }

    /// `isDynamicRecord(value)`: an object that is not null, an array or a function.
    pub fn is_record(&self) -> bool {
        matches!(self, Js::Obj(_))
    }

    /// `typeof value`.
    pub fn type_of(&self) -> &'static str {
        match self {
            Js::Undefined => "undefined",
            Js::Null | Js::Arr(_) | Js::Obj(_) => "object",
            Js::Bool(_) => "boolean",
            Js::Num(_) => "number",
            Js::Str(_) => "string",
            Js::Func => "function",
        }
    }

    /// JS truthiness.
    pub fn truthy(&self) -> bool {
        match self {
            Js::Undefined | Js::Null => false,
            Js::Bool(b) => *b,
            Js::Num(x) => *x != 0.0 && !x.is_nan(),
            Js::Str(text) => !text.is_empty(),
            Js::Arr(_) | Js::Obj(_) | Js::Func => true,
        }
    }

    /// `String(value)`.
    pub fn to_js_string(&self) -> String {
        match self {
            Js::Undefined => "undefined".into(),
            Js::Null => "null".into(),
            Js::Bool(b) => b.to_string(),
            Js::Num(x) => js_number_string(*x),
            Js::Str(text) => text.clone(),
            Js::Arr(items) => items
                .iter()
                .map(|item| {
                    if item.is_nullish() {
                        String::new()
                    } else {
                        item.to_js_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(","),
            Js::Obj(_) => "[object Object]".into(),
            Js::Func => "function () { [native code] }".into(),
        }
    }

    /// `Number(value)` (`ToNumber(ToPrimitive(value))`), as a relational comparison with a number reads it.
    pub fn to_number(&self) -> f64 {
        match self {
            Js::Undefined | Js::Obj(_) | Js::Func => f64::NAN,
            Js::Null => 0.0,
            Js::Bool(b) => f64::from(u8::from(*b)),
            Js::Num(x) => *x,
            Js::Str(text) => string_to_number(text),
            Js::Arr(_) => string_to_number(&self.to_js_string()),
        }
    }
}

/// JS `StringToNumber`: trimmed; empty is 0; a decimal with sign and exponent, `Infinity`, or an unsigned
/// `0x`/`0o`/`0b` integer; anything else is NaN.
pub fn string_to_number(text: &str) -> f64 {
    let text = js_trim(text);
    if text.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(digits) = text.strip_prefix(prefix) {
            if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
                return f64::NAN;
            }
            return digits.chars().fold(0.0, |acc, c| {
                acc * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or(0))
            });
        }
    }
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if unsigned == "Infinity" {
        return if text.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    let bytes = unsigned.as_bytes();
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < bytes.len() && bytes[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start
    };
    let mut i = 0;
    let whole = digits(&mut i);
    let mut fraction = 0;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        fraction = digits(&mut i);
    }
    if whole + fraction == 0 {
        return f64::NAN;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return f64::NAN;
        }
    }
    if i != bytes.len() {
        return f64::NAN;
    }
    text.parse::<f64>().unwrap_or(f64::NAN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn objects_list_array_indexes_first() {
        let Js::Obj(object) =
            Js::from_json(&json!({"b": 1, "10": 2, "a": 3, "2": 4, "01": 5, "4294967295": 6}))
        else {
            panic!("object");
        };
        assert_eq!(object.keys(), ["2", "10", "b", "a", "01", "4294967295"]);
        let mut copy = object.without(&["a"]);
        copy.set("b", Js::Null);
        copy.set("z", Js::Undefined);
        assert_eq!(copy.keys(), ["2", "10", "b", "01", "4294967295", "z"]);
        assert_eq!(
            serde_json::to_string(&Js::Obj(copy).to_json().unwrap()).unwrap(),
            r#"{"2":4,"10":2,"b":null,"01":5,"4294967295":6}"#
        );
    }

    #[test]
    fn numbers_read_and_write_like_javascript() {
        assert_eq!(string_to_number(" 12 "), 12.0);
        assert_eq!(string_to_number(""), 0.0);
        assert_eq!(string_to_number("0x1f"), 31.0);
        assert!(string_to_number("-0x1f").is_nan());
        assert!(string_to_number("abc").is_nan());
        assert_eq!(string_to_number("1e3"), 1000.0);
        assert_eq!(string_to_number(".5"), 0.5);
        assert!(string_to_number(".").is_nan());
        assert_eq!(string_to_number("-Infinity"), f64::NEG_INFINITY);
        assert_eq!(Js::from_json(&json!([5])).to_number(), 5.0);
        assert!(Js::from_json(&json!([1, 2])).to_number().is_nan());
        assert_eq!(Js::from_json(&json!([])).to_number(), 0.0);
        assert!(Js::from_json(&json!({})).to_number().is_nan());
        assert_eq!(Js::Num(f64::INFINITY).to_json(), Some(Value::Null));
        assert_eq!(Js::Num(1e20).to_json(), Some(json!(1e20)));
        assert_eq!(Js::Num(12.0).to_json(), Some(json!(12)));
        assert_eq!(
            Js::from_json(&json!([null, [1, "a"], {}])).to_js_string(),
            ",1,a,[object Object]"
        );
    }
}
