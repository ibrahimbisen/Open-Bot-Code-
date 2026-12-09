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

/// A leaf check: the checks of `if (...) throw` in the TypeScript closure, all with one message.
#[derive(Debug, Default)]
pub struct Check {
    pub text: bool,
    /// The value must be `true`.
    pub literal_true: bool,
    /// A number from this list.
    pub choices: Option<Vec<f64>>,
    pub message: String,
    /// `isInteger`, `isSafeInteger` or `isFinite`.
    pub numeric: Option<String>,
    pub min: Option<f64>,
    pub min_exclusive: Option<f64>,
    pub max: Option<f64>,
    pub abs_max: Option<f64>,
    pub regex: Option<Regex>,
    pub non_empty: bool,
    pub non_blank: bool,
    pub max_length: Option<usize>,
    /// `Number.isNaN(Date.parse(text))` fails the check.
    pub date_parse: bool,
}

/// `String.prototype.trim` white space (differs from `char::is_whitespace`: no U+0085, with U+FEFF).
pub(crate) fn js_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

impl Check {
    fn run(&self, value: Option<&Value>) -> bool {
        if self.literal_true {
            return matches!(value, Some(Value::Bool(true)));
        }
        if self.text {
            let Some(text) = value.and_then(Value::as_str) else { return false };
            if self.regex.as_ref().is_some_and(|r| !r.is_match(text)) {
                return false;
            }
            if self.non_empty && text.is_empty() {
                return false;
            }
            if self.non_blank && text.trim_matches(js_space).is_empty() {
                return false;
            }
            if self.date_parse && crate::jsdate::parse(text).is_none() {
                return false;
            }
            return self.max_length.is_none_or(|max| utf16_len(text) <= max);
        }
        let Some(n) = value.and_then(as_number) else { return false };
        let class_ok = match self.numeric.as_deref() {
            Some("isInteger") => n.is_finite() && n.fract() == 0.0,
            Some("isSafeInteger") => is_safe_integer(n),
            Some("isFinite") => n.is_finite(),
            _ => true,
        };
        class_ok
            && self.choices.as_ref().is_none_or(|list| list.contains(&n))
            && self.min.is_none_or(|m| n >= m)
            && self.min_exclusive.is_none_or(|m| n > m)
            && self.max.is_none_or(|m| n <= m)
            && self.abs_max.is_none_or(|m| n.abs() <= m)
    }
}

/// A JavaScript regular expression source in the Rust dialect (`\d` is ASCII only in JavaScript).
fn js_regex(source: &str, flags: &str) -> std::result::Result<Regex, String> {
    let mut text = String::new();
    let (mut in_class, mut chars) = (false, source.chars());
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('d') => text.push_str(if in_class { "0-9" } else { "[0-9]" }),
                Some('/') => text.push('/'),
                Some(next) => {
                    text.push('\\');
                    text.push(next);
                }
                None => text.push('\\'),
            },
            '[' if in_class => text.push_str("\\["),
            '[' => {
                in_class = true;
                text.push('[');
            }
            ']' if in_class => {
                in_class = false;
                text.push(']');
            }
            '&' | '~' if in_class => {
                text.push('\\');
                text.push(c);
            }
            other => text.push(other),
        }
    }
    if flags.contains('i') {
        text = format!("(?i){text}");
    }
    Regex::new(&text).map_err(|e| e.to_string())
}

/// The entries of an object in JavaScript order: integer-like keys (ascending) first, then the rest as inserted.
pub(crate) fn js_entries(map: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let index = |name: &str| -> Option<u32> { (name == "0" || (!name.starts_with('0') && !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()))).then(|| name.parse().ok()).flatten().filter(|n| *n < u32::MAX) };
    let mut numbered: Vec<(u32, &String, &Value)> = map.iter().filter_map(|(k, v)| index(k).map(|n| (n, k, v))).collect();
    numbered.sort_by_key(|(n, _, _)| *n);
    let mut out: Vec<(&String, &Value)> = numbered.into_iter().map(|(_, k, v)| (k, v)).collect();
    out.extend(map.iter().filter(|(k, _)| index(k).is_none()));
    out
}

fn plain_json(value: &Value, nodes: &mut usize, depth: usize, max_depth: usize, max_nodes: usize) -> Option<Value> {
    *nodes += 1;
    if *nodes > max_nodes || depth > max_depth {
        return None;
    }
    match value {
        Value::Array(items) => items.iter().map(|item| plain_json(item, nodes, depth + 1, max_depth, max_nodes)).collect::<Option<Vec<_>>>().map(Value::Array),
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, item) in js_entries(map) {
                let decoded = plain_json(item, nodes, depth + 1, max_depth, max_nodes)?;
                if key != "__proto__" {
                    out.insert(key.clone(), decoded);
                }
            }
            Some(Value::Object(out))
        }
        other => Some(other.clone()),
    }
}

/// One check of a decoder tree.
#[derive(Debug)]
pub enum Schema {
    /// A text up to this many UTF-16 units (may be empty).
    Text(usize, Option<String>),
    /// A text of 1 to 128 units.
    Identifier,
    Boolean,
    /// A safe integer, 0 or more.
    Count,
    OneOf(Vec<String>),
    Nullable(Box<Schema>),
    /// A list up to a limit; the text of the failure when the closure has its own.
    List { inner: Box<Schema>, max: usize, message: Option<String>, empty_message: Option<String> },
    /// A JSON payload with a node and a depth limit (`plainJson`); a `__proto__` key is dropped like TypeScript does.
    PlainJson { message: String, max_depth: usize, max_nodes: usize },
    /// An object whose `key` field names the decoder to run.
    Dispatch { key: String, cases: Vec<(String, Schema)>, message: String },
    /// An object of at most `limit` entries; every key and value is decoded.
    Record { key: Box<Schema>, value: Box<Schema>, limit: usize, not_object: String, too_many: String },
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
    /// A leaf check recorded from the TypeScript source (`typeof`, numeric class, limits, pattern, length).
    Check(Box<Check>),
    /// `string(max)` then a pattern: too long or not text is "Invalid admin text.", a mismatch is the own message.
    TextPattern { max: usize, regex: Regex, message: String },
    /// An array of which only the first `max` items are decoded (the rest is dropped); not an array: the message.
    TruncList { inner: Box<Schema>, max: usize, message: String },
    /// The inner decoder, then: a text that is blank with no attachment draft is refused.
    BlankText { inner: Box<Schema>, message: String },
    /// The inner decoder's object plus one more key decoded from the same input key.
    WithField { inner: Box<Schema>, key: String, value: Box<Schema>, message: String },
    /// The inner decoder, then the decoded object's `key` must equal this text.
    FieldEquals { inner: Box<Schema>, key: String, equals: String, message: String },
    /// `value.kind === kind` takes `then`, anything else `otherwise`.
    KindSwitch { kind: String, then: Box<Schema>, otherwise: Box<Schema> },
    /// `value.ok === true` takes `yes`, `value.ok === false` takes `no`, else the message.
    OkSwitch { yes: Box<Schema>, no: Box<Schema>, message: String },
    /// A hand-ported check with its own code (see `wire_native.rs`).
    Native { params: Value, run: crate::wire_native::NativeFn },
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
        "string" => Schema::Text(limit("max").ok_or("string max")? as usize, value.get("emptyMessage").and_then(Value::as_str).map(str::to_string)),
        "identifier" => Schema::Identifier,
        "boolean" => Schema::Boolean,
        "count" => Schema::Count,
        "oneOf" => Schema::OneOf(
            value.get("choices").and_then(Value::as_array).ok_or("choices")?.iter().filter_map(|c| c.as_str().map(str::to_string)).collect(),
        ),
        "nullable" => Schema::Nullable(sub("inner")?),
        "list" => Schema::List {
            inner: sub("inner")?,
            max: limit("max").ok_or("list max")? as usize,
            message: value.get("message").and_then(Value::as_str).map(str::to_string),
            empty_message: value.get("emptyMessage").and_then(Value::as_str).map(str::to_string),
        },
        "plainJson" => Schema::PlainJson {
            message: message(),
            max_depth: limit("maxDepth").ok_or("maxDepth")? as usize,
            max_nodes: limit("maxNodes").ok_or("maxNodes")? as usize,
        },
        "dispatch" => Schema::Dispatch { key: value.get("key").and_then(Value::as_str).ok_or("key")?.to_string(), cases: pairs("cases")?, message: message() },
        "record" => Schema::Record {
            key: sub("key")?,
            value: sub("value")?,
            limit: limit("limit").ok_or("record limit")? as usize,
            not_object: value.get("notObject").and_then(Value::as_str).unwrap_or_default().to_string(),
            too_many: value.get("tooMany").and_then(Value::as_str).unwrap_or_default().to_string(),
        },
        "fields" => Schema::Fields { required: pairs("required")?, optional: pairs("optional")? },
        "variant" => Schema::Variant(pairs("cases")?),
        "regex" => Schema::Pattern {
            regex: Regex::new(value.get("pattern").and_then(Value::as_str).ok_or("pattern")?).map_err(|e| e.to_string())?,
            message: message(),
        },
        "int" => Schema::Int { min: limit("min").unwrap_or(f64::NEG_INFINITY), max: limit("max").unwrap_or(f64::INFINITY), message: message() },
        "num" => Schema::Number { min: limit("min").unwrap_or(f64::NEG_INFINITY), max: limit("max").unwrap_or(f64::INFINITY), message: message() },
        "check" => Schema::Check(Box::new(Check {
            text: value.get("kind").and_then(Value::as_str) == Some("str"),
            literal_true: value.get("kind").and_then(Value::as_str) == Some("true"),
            choices: value.get("choices").and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_f64).collect()),
            message: message(),
            numeric: value.get("numeric").and_then(Value::as_str).map(str::to_string),
            min: limit("min"),
            min_exclusive: limit("minExclusive"),
            max: limit("max"),
            abs_max: limit("absMax"),
            regex: value
                .get("regex")
                .and_then(Value::as_str)
                .map(|source| js_regex(source, value.get("regexFlags").and_then(Value::as_str).unwrap_or_default()))
                .transpose()?,
            non_empty: value.get("nonEmpty").and_then(Value::as_bool).unwrap_or(false),
            non_blank: value.get("nonBlank").and_then(Value::as_bool).unwrap_or(false),
            max_length: limit("maxLength").map(|n| n as usize),
            date_parse: value.get("dateParse").and_then(Value::as_bool).unwrap_or(false),
        })),
        "textPattern" => Schema::TextPattern {
            max: limit("max").ok_or("textPattern max")? as usize,
            regex: js_regex(value.get("regex").and_then(Value::as_str).ok_or("regex")?, value.get("regexFlags").and_then(Value::as_str).unwrap_or_default())?,
            message: message(),
        },
        "truncList" => Schema::TruncList { inner: sub("inner")?, max: limit("max").ok_or("max")? as usize, message: message() },
        "blankText" => Schema::BlankText { inner: sub("inner")?, message: message() },
        "withField" => Schema::WithField { inner: sub("inner")?, key: value.get("key").and_then(Value::as_str).ok_or("key")?.to_string(), value: sub("value")?, message: message() },
        "fieldEquals" => Schema::FieldEquals { inner: sub("inner")?, key: value.get("key").and_then(Value::as_str).ok_or("key")?.to_string(), equals: value.get("equals").and_then(Value::as_str).ok_or("equals")?.to_string(), message: message() },
        "kindSwitch" => Schema::KindSwitch { kind: value.get("kind").and_then(Value::as_str).ok_or("kind")?.to_string(), then: sub("then")?, otherwise: sub("otherwise")? },
        "okSwitch" => Schema::OkSwitch { yes: sub("yes")?, no: sub("no")?, message: message() },
        "native" => {
            let name = value.get("name").and_then(Value::as_str).ok_or("native name")?;
            Schema::Native { params: value.clone(), run: crate::wire_native::lookup(name).ok_or_else(|| format!("unknown native check {name}"))? }
        }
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
            Schema::Text(max, empty_message) => match value.and_then(Value::as_str) {
                Some("") if empty_message.is_some() => Err(fail(empty_message.as_deref().unwrap_or_default())),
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
            Schema::List { inner, max, message, empty_message } => match value.and_then(Value::as_array) {
                Some(items) if items.len() <= *max => {
                    let decoded = items.iter().map(|item| inner.decode(Some(item))).collect::<Result<Vec<_>>>()?;
                    match empty_message {
                        Some(text) if decoded.is_empty() => Err(fail(text)),
                        _ => Ok(Value::Array(decoded)),
                    }
                }
                _ => Err(fail(message.as_deref().unwrap_or("Invalid admin list."))),
            },
            Schema::PlainJson { message, max_depth, max_nodes } => {
                let mut nodes = 0;
                match value {
                    Some(value) => plain_json(value, &mut nodes, 0, *max_depth, *max_nodes).ok_or_else(|| fail(message)),
                    None => Err(fail(message)),
                }
            }
            Schema::Dispatch { key, cases, message } => {
                let name = value.and_then(Value::as_object).and_then(|map| map.get(key)).and_then(Value::as_str);
                match name.and_then(|name| cases.iter().find(|(case, _)| case == name)) {
                    Some((_, schema)) => schema.decode(value),
                    None => Err(fail(message)),
                }
            }
            Schema::Record { key, value: item, limit, not_object, too_many } => {
                let Some(map) = value.and_then(Value::as_object) else { return Err(fail(not_object)) };
                if map.len() > *limit {
                    return Err(fail(too_many));
                }
                let mut out = Map::new();
                for (name, entry) in js_entries(map) {
                    let key_text = key.decode(Some(&Value::String(name.clone())))?;
                    let decoded = item.decode(Some(entry))?;
                    out.insert(key_text.as_str().unwrap_or(name).to_string(), decoded);
                }
                Ok(Value::Object(out))
            }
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
            Schema::Check(check) => {
                if check.run(value) {
                    Ok(value.cloned().unwrap_or(Value::Null))
                } else {
                    Err(fail(&check.message))
                }
            }
            Schema::TextPattern { max, regex, message } => match value.and_then(Value::as_str) {
                Some(text) if utf16_len(text) <= *max => {
                    if regex.is_match(text) {
                        Ok(text.into())
                    } else {
                        Err(fail(message))
                    }
                }
                _ => Err(fail("Invalid admin text.")),
            },
            Schema::TruncList { inner, max, message } => match value.and_then(Value::as_array) {
                Some(items) => items.iter().take(*max).map(|item| inner.decode(Some(item))).collect::<Result<Vec<_>>>().map(Value::Array),
                None => Err(fail(message)),
            },
            Schema::BlankText { inner, message } => {
                let decoded = inner.decode(value)?;
                let ok = decoded.as_object().and_then(|m| Some((m.get("text")?.as_str()?, m.get("attachmentDraftIds")?.as_array()?)));
                match ok {
                    Some((text, drafts)) if !text.trim_matches(js_space).is_empty() || !drafts.is_empty() => Ok(decoded),
                    _ => Err(fail(message)),
                }
            }
            Schema::WithField { inner, key, value: extra, message } => {
                let decoded = inner.decode(value)?;
                let (Value::Object(mut map), Some(input)) = (decoded, value.and_then(Value::as_object)) else { return Err(fail(message)) };
                map.insert(key.clone(), extra.decode(input.get(key))?);
                Ok(Value::Object(map))
            }
            Schema::FieldEquals { inner, key, equals, message } => {
                let decoded = inner.decode(value)?;
                if decoded.get(key).and_then(Value::as_str) == Some(equals.as_str()) { Ok(decoded) } else { Err(fail(message)) }
            }
            Schema::KindSwitch { kind, then, otherwise } => {
                if value.and_then(Value::as_object).and_then(|m| m.get("kind")).and_then(Value::as_str) == Some(kind.as_str()) {
                    then.decode(value)
                } else {
                    otherwise.decode(value)
                }
            }
            Schema::OkSwitch { yes, no, message } => match value.and_then(Value::as_object).and_then(|m| m.get("ok")) {
                Some(Value::Bool(true)) => yes.decode(value),
                Some(Value::Bool(false)) => no.decode(value),
                _ => Err(fail(message)),
            },
            Schema::Native { params, run } => run(params, value),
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
                required: vec![("error".into(), Schema::Text(100_000, None))],
                optional: vec![("code".into(), Schema::Text(128, None))],
            };
            return envelope.decode(Some(value));
        }
        self.response.decode(Some(value))
    }
}

/// The codec of a route entry (`{ request, response }` trees), for codecs derived from a ported one.
pub fn route_codec_from_json(entry: &Value) -> std::result::Result<RouteCodec, String> {
    let build = |key: &str| parse(entry.get(key).unwrap_or(&Value::Null));
    Ok(RouteCodec { request: build("request")?, response: build("response")? })
}

/// The decoder tree of one JSON description.
pub fn schema_from_json(value: &Value) -> std::result::Result<Schema, String> {
    parse(value)
}

/// The recorded `{ request, response }` description of a ported route.
pub fn route_json(path: &str) -> Option<&'static Value> {
    static JSON: OnceLock<Value> = OnceLock::new();
    JSON.get_or_init(|| serde_json::from_str(include_str!("../data/wire-schemas.json")).expect("wire-schemas.json")).get(path)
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
