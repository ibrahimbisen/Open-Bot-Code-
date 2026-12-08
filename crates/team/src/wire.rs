//! Generic per-route body decoders of the Team protocol (`admin-wire.ts` and the `*-v1.ts` feature codecs built on it).
//!
//! The TypeScript codecs are small trees of checks (`fields`, `list`, `nullable`, `oneOf`, ...). Each route's tree
//! is recorded from the real TypeScript code into `data/wire-schemas.json` (by `tests/ts/record-wire.ts`) and run
//! here by one interpreter. A decoder rebuilds the value from its known fields (extra keys are dropped), the same
//! as TypeScript. The fixtures in `tests/fixtures/wire-*.json` compare every route with the TypeScript output.

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::error::ProtocolError;
use crate::js::{as_number, is_safe_integer, utf16_len};

type Result<T> = std::result::Result<T, ProtocolError>;

fn fail(message: &str) -> ProtocolError {
    ProtocolError::new(message)
}

/// One check of a decoder tree.
#[derive(Debug)]
pub enum Schema {
    /// A text up to this many UTF-16 units (may be empty).
    Text(usize),
    /// A text of 1 to 128 units.
    Identifier,
    Boolean,
    /// A safe integer, 0 or more.
    Count,
    OneOf(Vec<String>),
    Nullable(Box<Schema>),
    List(Box<Schema>, usize),
    Fields { required: Vec<(String, Schema)>, optional: Vec<(String, Schema)> },
    Variant(Vec<(String, Schema)>),
    /// A text that matches a pattern (`typeof` string and `regex.test`).
    Pattern { regex: Regex, message: String },
    /// A whole number between the limits (`integer`: any integer, else safe integers only).
    Int { min: f64, max: f64, message: String },
    /// A finite number between the limits.
    Number { min: f64, max: f64, message: String },
    /// A fixed text, else the inner check.
    LiteralOr(String, Box<Schema>),
    /// An object whose keys are all in the list, then the inner check.
    ExactKeys { names: Vec<String>, message: String, inner: Box<Schema> },
}

fn parse(value: &Value) -> std::result::Result<Schema, String> {
    let op = value.get("op").and_then(Value::as_str).ok_or("schema without op")?;
    let sub = |key: &str| -> std::result::Result<Box<Schema>, String> { parse(value.get(key).ok_or("missing inner")?).map(Box::new) };
    let message = || value.get("message").and_then(Value::as_str).unwrap_or_default().to_string();
    let limit = |key: &str| value.get(key).and_then(Value::as_f64);
    let pairs = |key: &str| -> std::result::Result<Vec<(String, Schema)>, String> {
        value
            .get(key)
            .and_then(Value::as_object)
            .map(|map| map.iter().map(|(k, v)| parse(v).map(|s| (k.clone(), s))).collect::<std::result::Result<Vec<_>, _>>())
            .transpose()
            .map(Option::unwrap_or_default)
    };
    Ok(match op {
        "string" => Schema::Text(limit("max").ok_or("string max")? as usize),
        "identifier" => Schema::Identifier,
        "boolean" => Schema::Boolean,
        "count" => Schema::Count,
        "oneOf" => Schema::OneOf(
            value.get("choices").and_then(Value::as_array).ok_or("choices")?.iter().filter_map(|c| c.as_str().map(str::to_string)).collect(),
        ),
        "nullable" => Schema::Nullable(sub("inner")?),
        "list" => Schema::List(sub("inner")?, limit("max").ok_or("list max")? as usize),
        "fields" => Schema::Fields { required: pairs("required")?, optional: pairs("optional")? },
        "variant" => Schema::Variant(pairs("cases")?),
        "regex" => Schema::Pattern {
            regex: Regex::new(value.get("pattern").and_then(Value::as_str).ok_or("pattern")?).map_err(|e| e.to_string())?,
            message: message(),
        },
        "int" => Schema::Int { min: limit("min").unwrap_or(f64::NEG_INFINITY), max: limit("max").unwrap_or(f64::INFINITY), message: message() },
        "num" => Schema::Number { min: limit("min").unwrap_or(f64::NEG_INFINITY), max: limit("max").unwrap_or(f64::INFINITY), message: message() },
        "literalOr" => Schema::LiteralOr(value.get("literal").and_then(Value::as_str).ok_or("literal")?.to_string(), sub("inner")?),
        "exactKeys" => Schema::ExactKeys {
            names: value.get("names").and_then(Value::as_array).ok_or("names")?.iter().filter_map(|c| c.as_str().map(str::to_string)).collect(),
            message: message(),
            inner: sub("inner")?,
        },
        other => return Err(format!("unknown schema op {other}")),
    })
}

impl Schema {
    /// Runs the check; `None` is a missing key (`undefined` in TypeScript).
    pub fn decode(&self, value: Option<&Value>) -> Result<Value> {
        match self {
            Schema::Text(max) => match value.and_then(Value::as_str) {
                Some(text) if utf16_len(text) <= *max => Ok(text.into()),
                _ => Err(fail("Invalid admin text.")),
            },
            Schema::Identifier => match value.and_then(Value::as_str) {
                Some(text) if utf16_len(text) >= 1 && utf16_len(text) <= 128 => Ok(text.into()),
                _ => Err(fail("Invalid admin identifier.")),
            },
            Schema::Boolean => match value {
                Some(Value::Bool(flag)) => Ok((*flag).into()),
                _ => Err(fail("Invalid admin flag.")),
            },
            Schema::Count => match value.and_then(as_number) {
                Some(n) if is_safe_integer(n) && n >= 0.0 => Ok(value.cloned().unwrap_or(Value::Null)),
                _ => Err(fail("Invalid admin count.")),
            },
            Schema::OneOf(choices) => match value.and_then(Value::as_str) {
                Some(text) if choices.iter().any(|c| c == text) => Ok(text.into()),
                _ => Err(fail("Invalid admin value.")),
            },
            Schema::Nullable(inner) => match value {
                Some(Value::Null) => Ok(Value::Null),
                other => inner.decode(other),
            },
            Schema::List(inner, max) => match value.and_then(Value::as_array) {
                Some(items) if items.len() <= *max => Ok(Value::Array(items.iter().map(|item| inner.decode(Some(item))).collect::<Result<_>>()?)),
                _ => Err(fail("Invalid admin list.")),
            },
            Schema::Fields { required, optional } => {
                let Some(map) = value.and_then(Value::as_object) else { return Err(fail("Invalid admin record.")) };
                let mut out = Map::new();
                for (key, schema) in required {
                    out.insert(key.clone(), schema.decode(map.get(key))?);
                }
                for (key, schema) in optional {
                    if let Some(item) = map.get(key) {
                        out.insert(key.clone(), schema.decode(Some(item))?);
                    }
                }
                Ok(Value::Object(out))
            }
            Schema::Variant(cases) => {
                let kind = value.and_then(Value::as_object).and_then(|map| map.get("kind")).and_then(Value::as_str);
                match kind.and_then(|kind| cases.iter().find(|(name, _)| name == kind)) {
                    Some((_, schema)) => schema.decode(value),
                    None => Err(fail("Invalid admin variant.")),
                }
            }
            Schema::Pattern { regex, message } => match value.and_then(Value::as_str) {
                Some(text) if regex.is_match(text) => Ok(text.into()),
                _ => Err(fail(message)),
            },
            Schema::Int { min, max, message } => match value.and_then(as_number) {
                Some(n) if n.is_finite() && n.fract() == 0.0 && n >= *min && n <= *max => Ok(value.cloned().unwrap_or(Value::Null)),
                _ => Err(fail(message)),
            },
            Schema::Number { min, max, message } => match value.and_then(as_number) {
                Some(n) if n.is_finite() && n >= *min && n <= *max => Ok(value.cloned().unwrap_or(Value::Null)),
                _ => Err(fail(message)),
            },
            Schema::LiteralOr(literal, inner) => match value.and_then(Value::as_str) {
                Some(text) if text == literal => Ok(text.into()),
                _ => inner.decode(value),
            },
            Schema::ExactKeys { names, message, inner } => match value.and_then(Value::as_object) {
                Some(map) if map.keys().all(|key| names.contains(key)) => inner.decode(value),
                _ => Err(fail(message)),
            },
        }
    }
}

/// The request and response checks of one route.
#[derive(Debug)]
pub struct RouteCodec {
    pub request: Schema,
    pub response: Schema,
}

impl RouteCodec {
    pub fn decode_request(&self, value: &Value) -> Result<Value> {
        self.request.decode(Some(value))
    }

    /// A status of 400 and above is `{ error, code? }`, else the route's response.
    pub fn decode_response(&self, status: u16, value: &Value) -> Result<Value> {
        if status >= 400 {
            let envelope = Schema::Fields {
                required: vec![("error".into(), Schema::Text(100_000))],
                optional: vec![("code".into(), Schema::Text(128))],
            };
            return envelope.decode(Some(value));
        }
        self.response.decode(Some(value))
    }
}

static TABLE: OnceLock<HashMap<String, RouteCodec>> = OnceLock::new();

fn table() -> &'static HashMap<String, RouteCodec> {
    TABLE.get_or_init(|| {
        let text = include_str!("../data/wire-schemas.json");
        let root: Value = serde_json::from_str(text).expect("wire-schemas.json");
        let routes = root.as_object().expect("wire-schemas.json object");
        routes
            .iter()
            .map(|(path, entry)| {
                let build = |key: &str| parse(entry.get(key).unwrap_or(&Value::Null)).unwrap_or_else(|e| panic!("{path} {key}: {e}"));
                (path.clone(), RouteCodec { request: build("request"), response: build("response") })
            })
            .collect()
    })
}

/// The codec of a route path (`/v1/...`), if a body codec is ported for it.
pub fn route_codec(path: &str) -> Option<&'static RouteCodec> {
    table().get(path)
}

/// All ported route paths.
pub fn route_paths() -> Vec<&'static str> {
    let mut paths: Vec<&str> = table().keys().map(String::as_str).collect();
    paths.sort_unstable();
    paths
}
