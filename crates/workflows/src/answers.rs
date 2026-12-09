//! Answer fields, templates and checks of workflows. Port of `packages/contracts/src/ipc-workflow-answers.ts` (spec
//! parser, value check, last JSON object, template names and fill, `check` parser and test, answer sources, the node
//! problems without paths), `ipc-workflow-trigger-fields.ts` (built-in trigger fields) and
//! `src/backend/workflows/workflow-answers.ts` (step answer, template values, answer gap, readable inputs, the ask
//! texts, reading an answer). Replayed against cases recorded from the real TypeScript functions
//! (`tests/fixtures/answers.json`, `tests/ts/record-answers.ts`).
//!
//! JavaScript rules kept here: `trim` and `\s` are the JS white space set (not U+0085), object keys come in JS order
//! (integer-like keys first), numbers print like `String(n)`, `JSON.stringify` of text and lists. Not covered: JSON
//! numbers above the f64 range (JS reads `Infinity`, `serde_json` refuses the object), lone UTF-16 surrogates in JSON
//! text, and objects nested deeper than 128 levels (the `serde_json` limit).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::events::workflow_schedule_record;
use crate::graph::{Edge, Graph, Node, Step, js_trim};
use crate::nodes::template_fields;
use crate::schedule::{is_js_space, js_number};

pub const ANSWER_FIELD: &str = "answer";
pub const CHECK_FIELD: &str = "check";
pub const MAX_FIELDS: usize = 20;
pub const ANSWER_TOOL: &str = "workflow_answer";

/// The JS `\s` class (WhiteSpace and LineTerminator), for regex character classes.
const JS_SPACE: &str =
    r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";
/// The JS `.` without the `s` flag: anything but a line terminator.
const JS_DOT: &str = r"[^\n\r\x{2028}\x{2029}]";

fn regex(cell: &'static OnceLock<Regex>, pattern: impl FnOnce() -> String) -> &'static Regex {
    cell.get_or_init(|| Regex::new(&pattern()).expect("answer regex"))
}

fn template_regex() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    regex(&CELL, || format!(r"\{{\{{[{JS_SPACE}]*([A-Za-z_][A-Za-z0-9_]{{0,39}})[{JS_SPACE}]*\}}\}}"))
}

fn comparison_regex() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    regex(&CELL, || {
        format!(
            r"^([A-Za-z_][A-Za-z0-9_]{{0,39}})[{JS_SPACE}]*(!=|>=|<=|==|=|>|<)[{JS_SPACE}]*([^{JS_SPACE}=<>!]{JS_DOT}*)$"
        )
    })
}

fn worded_regex() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    regex(&CELL, || {
        format!(r"(?i)^([A-Za-z_][A-Za-z0-9_]{{0,39}})[{JS_SPACE}]+(contains|is not|is)[{JS_SPACE}]+({JS_DOT}+)$")
    })
}

fn bare_regex() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    regex(&CELL, || format!(r"(?i)^(not[{JS_SPACE}]+)?([A-Za-z_][A-Za-z0-9_]{{0,39}})$"))
}

fn joiner_regex(word: &str) -> &'static Regex {
    static OR: OnceLock<Regex> = OnceLock::new();
    static AND: OnceLock<Regex> = OnceLock::new();
    if word == "or" {
        regex(&OR, || format!(r"(?i)^[{JS_SPACE}]+or[{JS_SPACE}]+"))
    } else {
        regex(&AND, || format!(r"(?i)^[{JS_SPACE}]+and[{JS_SPACE}]+"))
    }
}

fn decimal_regex() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    regex(&CELL, || r"^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?$".to_owned())
}

// ------------------------------------------------------------------------------------------------ JS number text

/// `String(n)` (`Number.prototype.toString()`).
pub fn js_number_text(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if n == 0.0 {
        return "0".into();
    }
    let sign = if n < 0.0 { "-" } else { "" };
    let scientific = format!("{:e}", n.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n10 = exponent.parse::<i32>().unwrap_or(0) + 1;
    let body = if k <= n10 && n10 <= 21 {
        format!("{digits}{}", "0".repeat((n10 - k) as usize))
    } else if 0 < n10 && n10 <= 21 {
        format!("{}.{}", &digits[..n10 as usize], &digits[n10 as usize..])
    } else if -6 < n10 && n10 <= 0 {
        format!("0.{}{digits}", "0".repeat((-n10) as usize))
    } else {
        let e = n10 - 1;
        let sign_e = if e < 0 { "-" } else { "+" };
        if k == 1 {
            format!("{digits}e{sign_e}{}", e.abs())
        } else {
            format!("{}.{}e{sign_e}{}", &digits[..1], &digits[1..], e.abs())
        }
    };
    format!("{sign}{body}")
}

/// A JS number as a JSON value, the way `JSON.stringify` writes it and `JSON.parse` reads it back (whole numbers are
/// integers, -0 is 0).
pub fn js_number_value(n: f64) -> Value {
    // `JSON.stringify` writes whole numbers below 1e21 as digits, which `serde_json` reads as an integer when it fits.
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e21 {
        if n == 0.0 {
            return json!(0);
        }
        if n > 0.0 && n < 18_446_744_073_709_551_616.0 {
            return json!(n as u64);
        }
        if (-9_223_372_036_854_775_808.0..0.0).contains(&n) {
            return json!(n as i64);
        }
    }
    serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number)
}

/// A parsed JSON value with its numbers written the way JS holds them (`1.0` is `1`, `-0` is `0`), so that a value
/// copied into an answer or a record prints like `JSON.stringify`.
pub fn js_normalize(value: Value) -> Value {
    match value {
        Value::Number(n) => match (n.as_u64(), n.as_i64()) {
            (Some(_), _) | (_, Some(_)) => Value::Number(n),
            _ => js_number_value(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::Array(items) => Value::Array(items.into_iter().map(js_normalize).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(key, item)| (key, js_normalize(item))).collect()),
        other => other,
    }
}

/// `Object.keys(record)`: integer-like keys first in number order, then the others in insertion order.
pub fn js_keys(record: &Map<String, Value>) -> Vec<&String> {
    let index = |key: &str| -> Option<u32> {
        if key.is_empty() || (key.len() > 1 && key.starts_with('0')) || !key.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        key.parse::<u32>().ok().filter(|n| *n != u32::MAX)
    };
    let mut numbered: Vec<(u32, &String)> = record.keys().filter_map(|key| index(key).map(|n| (n, key))).collect();
    numbered.sort_by_key(|(n, _)| *n);
    let mut keys: Vec<&String> = numbered.into_iter().map(|(_, key)| key).collect();
    keys.extend(record.keys().filter(|key| index(key).is_none()));
    keys
}

fn js_lower(text: &str) -> String {
    text.to_lowercase()
}

fn json_text(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

// ------------------------------------------------------------------------------------------------ fields and specs

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnswerType {
    Text,
    Number,
    Integer,
    YesNo,
    List,
    Choice,
}

impl AnswerType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Number => "number",
            Self::Integer => "integer",
            Self::YesNo => "yes/no",
            Self::List => "list",
            Self::Choice => "choice",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "text" => Self::Text,
            "number" => Self::Number,
            "integer" => Self::Integer,
            "yes/no" => Self::YesNo,
            "list" => Self::List,
            "choice" => Self::Choice,
            _ => return None,
        })
    }

    /// `numberKind`: integer and number fields fit each other.
    fn number_kind(self) -> &'static str {
        if self == Self::Integer { "number" } else { self.as_str() }
    }
}

/// `WorkflowAnswerField`, and `WorkflowTriggerField` when `path` is set.
#[derive(Clone, Debug, PartialEq)]
pub struct AnswerField {
    pub name: String,
    pub ty: AnswerType,
    pub labels: Vec<String>,
    pub optional: bool,
    pub path: Option<Vec<String>>,
}

impl AnswerField {
    pub fn to_value(&self) -> Value {
        let mut value =
            json!({ "name": self.name, "type": self.ty.as_str(), "labels": self.labels, "optional": self.optional });
        if let (Some(path), Some(map)) = (&self.path, value.as_object_mut()) {
            map.insert("path".into(), json!(path));
        }
        value
    }

    /// The field as a TS caller passes it (`{name, type, labels, optional}`).
    pub fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            name: value.get("name")?.as_str()?.to_owned(),
            ty: AnswerType::parse(value.get("type")?.as_str()?)?,
            labels: value
                .get("labels")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|label| label.as_str().map(str::to_owned))
                .collect(),
            optional: value.get("optional").and_then(Value::as_bool).unwrap_or(false),
            path: value
                .get("path")
                .and_then(Value::as_array)
                .map(|path| path.iter().filter_map(|key| key.as_str().map(str::to_owned)).collect()),
        })
    }
}

/// `WorkflowAnswerSpecProblem`.
#[derive(Clone, Debug, PartialEq)]
pub enum SpecProblem {
    Name { line: String },
    Type { name: String, ty: String },
    Labels { name: String },
    Duplicate { name: String },
    Many,
}

impl SpecProblem {
    pub fn to_value(&self) -> Value {
        match self {
            Self::Name { line } => json!({ "code": "name", "line": line }),
            Self::Type { name, ty } => json!({ "code": "type", "name": name, "type": ty }),
            Self::Labels { name } => json!({ "code": "labels", "name": name }),
            Self::Duplicate { name } => json!({ "code": "duplicate", "name": name }),
            Self::Many => json!({ "code": "many" }),
        }
    }
}

/// `FIELD_NAME`: `^(?!__)[A-Za-z_][A-Za-z0-9_]{0,39}$`.
fn is_field_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 40
        && !name.starts_with("__")
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

/// `parseWorkflowAnswerSpec`.
pub fn parse_spec(text: &str) -> (Vec<AnswerField>, Vec<SpecProblem>) {
    let mut fields: Vec<AnswerField> = Vec::new();
    let mut problems = Vec::new();
    for line in text.split(['\n', ';']).map(js_trim).filter(|line| !line.is_empty()) {
        let colon = line.find(':');
        let raw_name = js_trim(colon.map_or(line, |at| &line[..at]));
        let optional = raw_name.ends_with('?');
        let name = if optional { js_trim(&raw_name[..raw_name.len() - 1]) } else { raw_name };
        if !is_field_name(name) {
            problems.push(SpecProblem::Name { line: line.to_owned() });
            continue;
        }
        if fields.iter().any(|field| field.name == name) {
            problems.push(SpecProblem::Duplicate { name: name.to_owned() });
            continue;
        }
        let type_text = colon.map_or("text", |at| js_trim(&line[at + 1..]));
        let Some((ty, labels)) = answer_type(type_text) else {
            problems.push(SpecProblem::Type { name: name.to_owned(), ty: type_text.to_owned() });
            continue;
        };
        if ty == AnswerType::Choice && labels.len() < 2 {
            problems.push(SpecProblem::Labels { name: name.to_owned() });
            continue;
        }
        fields.push(AnswerField { name: name.to_owned(), ty, labels, optional, path: None });
    }
    if fields.len() > MAX_FIELDS {
        problems.push(SpecProblem::Many);
        fields.truncate(MAX_FIELDS);
    }
    (fields, problems)
}

/// `text.toLowerCase().replace(/\s+/gu, " ")`.
fn type_word(text: &str) -> String {
    let mut word = String::new();
    let mut in_space = false;
    for c in js_lower(text).chars() {
        if is_js_space(c) {
            if !in_space {
                word.push(' ');
            }
            in_space = true;
        } else {
            word.push(c);
            in_space = false;
        }
    }
    word
}

/// `label.trim().replace(/^["']|["']$/gu, "")`.
fn strip_label_quotes(label: &str) -> String {
    let mut text = js_trim(label);
    let quote = |c: char| c == '"' || c == '\'';
    let leading = text.starts_with(quote);
    if leading {
        text = &text[1..];
    }
    // The trailing match must start after the leading one (the regex is global, matches do not overlap).
    if text.ends_with(quote) && !(leading && text.is_empty()) {
        text = &text[..text.len() - 1];
    }
    text.to_owned()
}

/// `answerType`.
fn answer_type(text: &str) -> Option<(AnswerType, Vec<String>)> {
    let word = type_word(text);
    let known = match if word.is_empty() { "text" } else { word.as_str() } {
        "text" | "string" => Some(AnswerType::Text),
        "number" | "float" => Some(AnswerType::Number),
        "integer" | "int" => Some(AnswerType::Integer),
        "yes/no" | "yesno" | "boolean" | "bool" => Some(AnswerType::YesNo),
        "list" | "list of text" | "text[]" | "string[]" | "array" => Some(AnswerType::List),
        _ => None,
    };
    if let Some(ty) = known {
        return Some((ty, Vec::new()));
    }
    let one_of = word.starts_with("one of ");
    // `text.trim().slice(7)`: the first seven units are plain BMP characters when the word starts with "one of ".
    let listed: String = if one_of { js_trim(text).chars().skip(7).collect() } else { text.to_owned() };
    let separator = if listed.contains('|') {
        '|'
    } else if one_of {
        ','
    } else {
        return None;
    };
    let mut labels: Vec<String> = Vec::new();
    for label in listed.split(separator).map(strip_label_quotes).filter(|label| !label.is_empty()) {
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    Some((AnswerType::Choice, labels))
}

fn field_string<'a>(node: &'a Node, name: &str) -> &'a str {
    node.fields.get(name).and_then(Value::as_str).unwrap_or("")
}

/// `canGiveWorkflowAnswer`.
pub fn can_give_answer(node: &Node) -> bool {
    node.kind == "agent"
        || node.kind == "llm"
        || (node.kind == "trigger" && node.fields.get("trigger").and_then(Value::as_str) == Some("webhook"))
}

/// `workflowAnswerFieldsOf`.
pub fn answer_fields_of(node: &Node) -> Vec<AnswerField> {
    let spec = field_string(node, ANSWER_FIELD);
    if !can_give_answer(node) || js_trim(spec).is_empty() {
        return Vec::new();
    }
    parse_spec(spec).0
}

/// `workflowAnswerInstruction`.
pub fn answer_instruction(fields: &[AnswerField]) -> String {
    fields
        .iter()
        .map(|field| {
            let hint = match field.ty {
                AnswerType::Choice => {
                    format!(
                        "one of {}",
                        field.labels.iter().map(|label| json_text(label)).collect::<Vec<_>>().join(", ")
                    )
                }
                AnswerType::YesNo => "true or false".to_owned(),
                AnswerType::List => "list of text".to_owned(),
                other => other.as_str().to_owned(),
            };
            format!("- {}: {hint}{}", field.name, if field.optional { ", optional" } else { "" })
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ------------------------------------------------------------------------------------------------ answers

/// `WorkflowAnswerValue`.
#[derive(Clone, Debug, PartialEq)]
pub enum AnswerValue {
    Text(String),
    Number(f64),
    Bool(bool),
    List(Vec<String>),
}

impl AnswerValue {
    pub fn to_value(&self) -> Value {
        match self {
            Self::Text(text) => json!(text),
            Self::Number(n) => js_number_value(*n),
            Self::Bool(flag) => json!(flag),
            Self::List(items) => json!(items),
        }
    }

    /// `JSON.stringify(value)`.
    pub fn json_text(&self) -> String {
        match self {
            Self::Text(text) => json_text(text),
            Self::Number(n) if n.is_finite() => js_number_text(*n),
            Self::Number(_) => "null".to_owned(),
            Self::Bool(flag) => flag.to_string(),
            Self::List(items) => serde_json::to_string(items).unwrap_or_default(),
        }
    }

    /// An answer value as a TS caller passes it.
    pub fn from_value(value: &Value) -> Option<Self> {
        Some(match value {
            Value::String(text) => Self::Text(text.clone()),
            Value::Number(n) => Self::Number(n.as_f64()?),
            Value::Bool(flag) => Self::Bool(*flag),
            Value::Array(items) => {
                Self::List(items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect())
            }
            _ => return None,
        })
    }
}

/// `WorkflowAnswer`: the fields in the order they were set. Setting a name again keeps its place (a JS object).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer(pub Vec<(String, AnswerValue)>);

impl Answer {
    pub fn get(&self, name: &str) -> Option<&AnswerValue> {
        self.0.iter().find(|(key, _)| key == name).map(|(_, value)| value)
    }

    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn set(&mut self, name: &str, value: AnswerValue) {
        match self.0.iter_mut().find(|(key, _)| key == name) {
            Some(entry) => entry.1 = value,
            None => self.0.push((name.to_owned(), value)),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn to_value(&self) -> Value {
        Value::Object(self.0.iter().map(|(name, value)| (name.clone(), value.to_value())).collect())
    }

    /// `JSON.stringify(answer)`.
    pub fn json_text(&self) -> String {
        let fields: Vec<String> =
            self.0.iter().map(|(name, value)| format!("{}:{}", json_text(name), value.json_text())).collect();
        format!("{{{}}}", fields.join(","))
    }

    /// An answer as a TS caller passes it (a JSON object).
    pub fn from_value(value: &Value) -> Self {
        let mut answer = Self::default();
        if let Some(record) = value.as_object() {
            for key in js_keys(record) {
                if let Some(item) = AnswerValue::from_value(&record[key.as_str()]) {
                    answer.set(key, item);
                }
            }
        }
        answer
    }
}

/// `WorkflowAnswerValueProblem`.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueProblem {
    pub name: String,
    pub problem: &'static str,
}

impl ValueProblem {
    pub fn to_value(&self) -> Value {
        json!({ "name": self.name, "problem": self.problem })
    }
}

/// `WorkflowAnswerExtraKeys`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtraKeys {
    Refuse,
    RefuseMiscased,
    Ignore,
}

impl ExtraKeys {
    pub fn parse(text: &str) -> Self {
        match text {
            "refuse" => Self::Refuse,
            "refuseMiscased" => Self::RefuseMiscased,
            _ => Self::Ignore,
        }
    }
}

/// `checkWorkflowAnswer`.
pub fn check_answer(fields: &[AnswerField], value: &Value, extra: ExtraKeys) -> (Answer, Vec<ValueProblem>) {
    let empty = Map::new();
    let record = value.as_object().unwrap_or(&empty);
    let mut answer = Answer::default();
    let mut problems = extra_key_problems(fields, record, extra);
    for field in fields {
        let raw = record.get(&field.name);
        let checked = match raw {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if text.is_empty() => None,
            Some(raw) => Some(answer_value(field, raw)),
        };
        match checked {
            Some(Err(problem)) => problems.push(ValueProblem { name: field.name.clone(), problem }),
            Some(Ok(value)) if !is_blank(&value) => answer.set(&field.name, value),
            _ => {
                if !field.optional {
                    problems.push(ValueProblem { name: field.name.clone(), problem: "missing" });
                }
            }
        }
    }
    (answer, problems)
}

fn extra_key_problems(fields: &[AnswerField], record: &Map<String, Value>, extra: ExtraKeys) -> Vec<ValueProblem> {
    if extra == ExtraKeys::Ignore {
        return Vec::new();
    }
    let names: HashSet<&str> = fields.iter().map(|field| field.name.as_str()).collect();
    let folded: HashSet<String> = fields.iter().map(|field| js_lower(&field.name)).collect();
    js_keys(record)
        .into_iter()
        .filter(|key| !names.contains(key.as_str()) && (extra == ExtraKeys::Refuse || folded.contains(&js_lower(key))))
        .map(|key| ValueProblem { name: key.clone(), problem: "unknown" })
        .collect()
}

fn is_blank(value: &AnswerValue) -> bool {
    match value {
        AnswerValue::Text(text) => text.is_empty(),
        AnswerValue::List(items) => items.is_empty(),
        _ => false,
    }
}

fn is_safe_integer(n: f64) -> bool {
    n.is_finite() && n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0
}

/// `answerValue`.
fn answer_value(field: &AnswerField, raw: &Value) -> Result<AnswerValue, &'static str> {
    match field.ty {
        AnswerType::Text => match raw {
            Value::String(text) => Ok(AnswerValue::Text(js_trim(text).to_owned())),
            Value::Number(n) => Ok(AnswerValue::Text(js_number_text(n.as_f64().unwrap_or(f64::NAN)))),
            Value::Bool(flag) => Ok(AnswerValue::Text(flag.to_string())),
            _ => Err("type"),
        },
        AnswerType::Number | AnswerType::Integer => {
            let number = match raw {
                Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
                Value::String(text) if decimal_regex().is_match(js_trim(text)) => js_number(text),
                _ => f64::NAN,
            };
            let fits = if field.ty == AnswerType::Integer { is_safe_integer(number) } else { number.is_finite() };
            if fits { Ok(AnswerValue::Number(number)) } else { Err("type") }
        }
        AnswerType::YesNo => {
            if let Value::Bool(flag) = raw {
                return Ok(AnswerValue::Bool(*flag));
            }
            let word = raw.as_str().map(|text| js_lower(js_trim(text))).unwrap_or_default();
            match word.as_str() {
                "true" | "yes" => Ok(AnswerValue::Bool(true)),
                "false" | "no" => Ok(AnswerValue::Bool(false)),
                _ => Err("type"),
            }
        }
        AnswerType::List => {
            let Value::Array(items) = raw else { return Err("type") };
            let mut texts = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(text) => texts.push(js_trim(text).to_owned()),
                    Value::Number(n) => texts.push(js_number_text(n.as_f64().unwrap_or(f64::NAN))),
                    _ => return Err("type"),
                }
            }
            texts.retain(|text| !text.is_empty());
            Ok(AnswerValue::List(texts))
        }
        AnswerType::Choice => {
            let Value::String(text) = raw else { return Err("type") };
            let word = js_lower(js_trim(text));
            field
                .labels
                .iter()
                .find(|label| js_lower(label) == word)
                .map(|label| AnswerValue::Text(label.clone()))
                .ok_or("label")
        }
    }
}

/// `workflowAnswerFixText`.
pub fn fix_text(problems: &[ValueProblem]) -> String {
    problems
        .iter()
        .map(|ValueProblem { name, problem }| match *problem {
            "missing" => format!("{name} is missing"),
            "label" => format!("{name} is not one of the labels"),
            "unknown" => format!("{name} is not one of the fields (names are case-sensitive)"),
            "json" => "the reply has no JSON object".to_owned(),
            _ => format!("{name} has the wrong type"),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// `lastJsonObject`: the last `{...}` in the text that is a JSON object.
pub fn last_json_object(text: &str) -> Option<Value> {
    let mut found = None;
    let mut start = text.find('{');
    while let Some(at) = start {
        let Some(end) = balanced_end(text, at) else {
            start = text[at + 1..].find('{').map(|next| at + 1 + next);
            continue;
        };
        let parsed = serde_json::from_str::<Value>(&text[at..=end]).ok().filter(Value::is_object).map(js_normalize);
        let from = if parsed.is_some() { end + 1 } else { at + 1 };
        if parsed.is_some() {
            found = parsed;
        }
        start = text[from..].find('{').map(|next| from + next);
    }
    found
}

fn balanced_end(text: &str, start: usize) -> Option<usize> {
    let mut depth = 0i64;
    let mut in_string = false;
    let mut escaped = false;
    for (index, byte) in text.bytes().enumerate().skip(start) {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
        } else if byte == b'"' {
            in_string = true;
        } else if byte == b'{' {
            depth += 1;
        } else if byte == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

/// `workflowAnswerTemplateText`.
pub fn template_text(field: &AnswerField, value: Option<&AnswerValue>) -> String {
    let Some(value) = value else { return String::new() };
    if matches!(field.ty, AnswerType::Text | AnswerType::List) { value.json_text() } else { value_text(Some(value)) }
}

/// `workflowAnswerValueText`.
pub fn value_text(value: Option<&AnswerValue>) -> String {
    match value {
        None => String::new(),
        Some(AnswerValue::Bool(flag)) => (if *flag { "yes" } else { "no" }).to_owned(),
        Some(AnswerValue::List(items)) => items.join(", "),
        Some(AnswerValue::Number(n)) => js_number_text(*n),
        Some(AnswerValue::Text(text)) => text.clone(),
    }
}

/// `workflowAnswerLines`.
pub fn answer_lines(answer: &Answer) -> String {
    answer.0.iter().map(|(name, value)| format!("{name}: {}", value_text(Some(value)))).collect::<Vec<_>>().join("\n")
}

/// `workflowTemplateNames`.
pub fn template_names(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for captures in template_regex().captures_iter(text) {
        let name = captures[1].to_owned();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The values a template is filled with: names in the order they were first set (a JS `Map`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TemplateValues(pub Vec<(String, String)>);

impl TemplateValues {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    fn set(&mut self, name: &str, value: String) {
        match self.0.iter_mut().find(|(key, _)| key == name) {
            Some(entry) => entry.1 = value,
            None => self.0.push((name.to_owned(), value)),
        }
    }
}

/// `fillWorkflowTemplate`.
pub fn fill_template(text: &str, values: &TemplateValues) -> String {
    if !text.contains("{{") {
        return text.to_owned();
    }
    template_regex()
        .replace_all(text, |captures: &regex::Captures<'_>| {
            values.get(&captures[1]).map_or_else(|| captures[0].to_owned(), str::to_owned)
        })
        .into_owned()
}

// ------------------------------------------------------------------------------------------------ checks

/// `WorkflowCheckTest`.
#[derive(Clone, Debug, PartialEq)]
pub struct CheckTest {
    pub name: String,
    pub operator: &'static str,
    pub value: String,
}

impl CheckTest {
    pub fn to_value(&self) -> Value {
        json!({ "name": self.name, "operator": self.operator, "value": self.value })
    }
}

/// `WorkflowCheck`: groups joined by `or`, tests in a group joined by `and`.
pub type Check = Vec<Vec<CheckTest>>;

pub fn check_to_value(check: &Check) -> Value {
    Value::Array(check.iter().map(|group| Value::Array(group.iter().map(CheckTest::to_value).collect())).collect())
}

/// `parseWorkflowCheck`.
pub fn parse_check(text: &str) -> Option<Check> {
    let groups: Vec<Vec<String>> =
        split_words(js_trim(text), "or").iter().map(|group| split_words(group, "and")).collect();
    if groups.is_empty() || groups.iter().any(Vec::is_empty) {
        return None;
    }
    let mut check = Vec::new();
    for group in groups {
        let tests: Vec<CheckTest> = group.iter().filter_map(|test| parse_test(test)).collect();
        if tests.len() != group.len() {
            return None;
        }
        check.push(tests);
    }
    Some(check)
}

fn parse_test(text: &str) -> Option<CheckTest> {
    if let Some(bare) = bare_regex().captures(text) {
        let operator = if bare.get(1).is_some() { "unset" } else { "set" };
        return Some(CheckTest { name: bare[2].to_owned(), operator, value: String::new() });
    }
    if let Some(compared) = comparison_regex().captures(text) {
        let operator = match &compared[2] {
            "==" | "=" => "=",
            "!=" => "!=",
            ">" => ">",
            ">=" => ">=",
            "<" => "<",
            "<=" => "<=",
            _ => return None,
        };
        return Some(CheckTest { name: compared[1].to_owned(), operator, value: unquote(&compared[3]) });
    }
    let worded = worded_regex().captures(text)?;
    let operator = match js_lower(&worded[2]).as_str() {
        "contains" => "contains",
        "is" => "=",
        _ => "!=",
    };
    Some(CheckTest { name: worded[1].to_owned(), operator, value: unquote(&worded[3]) })
}

/// `unquote`: `/^(["']).*\1$/u` takes the quotes away.
fn unquote(text: &str) -> String {
    let value = js_trim(text);
    let mut chars = value.chars();
    let (Some(first), Some(last)) = (chars.next(), chars.next_back()) else { return value.to_owned() };
    if (first == '"' || first == '\'') && last == first {
        // Both ends are one-byte quotes here, so the byte slice is on character boundaries.
        let inner = &value[1..value.len() - 1];
        if !inner.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
            return inner.to_owned();
        }
    }
    value.to_owned()
}

/// `splitWords`: split on ` or ` / ` and ` outside quotes; empty when a part is empty.
fn split_words(text: &str, word: &str) -> Vec<String> {
    let pattern = joiner_regex(word);
    let mut parts: Vec<String> = Vec::new();
    let mut quote: Option<char> = None;
    let mut start = 0;
    let mut previous: Option<char> = None;
    let mut index = 0;
    while index < text.len() {
        let character = text[index..].chars().next().unwrap_or_default();
        let width = character.len_utf8();
        if let Some(open) = quote {
            if character == open {
                quote = None;
            }
            previous = Some(character);
            index += width;
            continue;
        }
        let opens = previous.is_none_or(|c| is_js_space(c) || matches!(c, '=' | '<' | '>' | '!'));
        if (character == '"' || character == '\'') && opens {
            quote = Some(character);
            previous = Some(character);
            index += width;
            continue;
        }
        if let Some(found) = pattern.find(&text[index..]) {
            parts.push(js_trim(&text[start..index]).to_owned());
            let end = index + found.end();
            previous = text[..end].chars().next_back();
            index = end;
            start = end;
            continue;
        }
        previous = Some(character);
        index += width;
    }
    parts.push(js_trim(&text[start..]).to_owned());
    if parts.iter().all(|part| !part.is_empty()) { parts } else { Vec::new() }
}

/// `workflowCheckPasses`.
pub fn check_passes(check: &Check, answer: &Answer) -> bool {
    check.iter().any(|group| group.iter().all(|test| test_passes(test, answer.get(&test.name))))
}

fn test_passes(test: &CheckTest, value: Option<&AnswerValue>) -> bool {
    match test.operator {
        "set" => return is_set(value),
        "unset" => return !is_set(value),
        _ => {}
    }
    let Some(value) = value else { return false };
    let wanted = js_trim(&test.value);
    match value {
        AnswerValue::List(items) => {
            let items: Vec<String> = items.iter().map(|item| js_lower(item)).collect();
            let word = js_lower(wanted);
            match test.operator {
                "contains" => items.iter().any(|item| item.contains(&word)),
                "=" => items.contains(&word),
                "!=" => !items.contains(&word),
                operator => compare_numbers(operator, items.len() as f64, js_number(wanted)),
            }
        }
        AnswerValue::Number(n) => {
            if test.operator == "contains" {
                return js_number_text(*n).contains(wanted);
            }
            compare_numbers(test.operator, *n, js_number(wanted))
        }
        AnswerValue::Bool(flag) => {
            let word = js_lower(wanted);
            let wanted_flag = word == "true" || word == "yes";
            match test.operator {
                "=" => *flag == wanted_flag,
                "!=" => *flag != wanted_flag,
                _ => false,
            }
        }
        AnswerValue::Text(text) => {
            let text_lower = js_lower(js_trim(text));
            let word = js_lower(wanted);
            match test.operator {
                "contains" => text_lower.contains(&word),
                "=" => text_lower == word,
                "!=" => text_lower != word,
                operator => compare_numbers(operator, js_number(text), js_number(wanted)),
            }
        }
    }
}

fn is_set(value: Option<&AnswerValue>) -> bool {
    match value {
        None => false,
        Some(AnswerValue::Bool(flag)) => *flag,
        Some(AnswerValue::Number(n)) => *n != 0.0,
        Some(AnswerValue::List(items)) => !items.is_empty(),
        Some(AnswerValue::Text(text)) => !js_trim(text).is_empty(),
    }
}

fn compare_numbers(operator: &str, left: f64, right: f64) -> bool {
    if !left.is_finite() || !right.is_finite() {
        return false;
    }
    match operator {
        "=" => left == right,
        "!=" => left != right,
        ">" => left > right,
        ">=" => left >= right,
        "<" => left < right,
        "<=" => left <= right,
        _ => false,
    }
}

// ------------------------------------------------------------------------------------------------ trigger fields

fn trigger_field(name: &str, ty: AnswerType, path: &[&str], optional: bool) -> AnswerField {
    AnswerField {
        name: name.to_owned(),
        ty,
        labels: Vec::new(),
        optional,
        path: Some(path.iter().map(|key| (*key).to_owned()).collect()),
    }
}

/// `workflowTriggerFields`.
pub fn trigger_fields(node: &Node) -> Vec<AnswerField> {
    use AnswerType::{Integer, List, Text, YesNo};
    if node.kind != "trigger" {
        return Vec::new();
    }
    let f = trigger_field;
    let message = || {
        vec![
            f("text", Text, &["data", "text"], false),
            f("author", Text, &["data", "author"], false),
            f("author_id", Text, &["data", "authorId"], false),
            f("message_id", Text, &["data", "messageId"], false),
        ]
    };
    match node.fields.get("trigger").and_then(Value::as_str).unwrap_or("") {
        "schedule" => vec![
            f("run_time", Text, &["runTime"], false),
            f("local_date", Text, &["localDate"], true),
            f("local_time", Text, &["localTime"], true),
            f("weekday", Text, &["weekday"], true),
        ],
        "github" => vec![
            f("repository", Text, &["data", "repository"], false),
            f("actor", Text, &["data", "actor"], false),
            f("action", Text, &["data", "action"], true),
            f("number", Integer, &["data", "number"], false),
            f("pull_request", YesNo, &["data", "pullRequest"], false),
            f("url", Text, &["data", "url"], false),
            f("title", Text, &["data", "title"], true),
            f("body", Text, &["data", "body"], true),
            f("author", Text, &["data", "author"], true),
            f("state", Text, &["data", "state"], true),
            f("labels", List, &["data", "labels"], true),
            f("label", Text, &["data", "label"], true),
            f("assignee", Text, &["data", "assignee"], true),
            f("reviewer", Text, &["data", "reviewer"], true),
            f("comment_author", Text, &["data", "comment", "author"], true),
            f("comment_body", Text, &["data", "comment", "body"], true),
            f("comment_url", Text, &["data", "comment", "url"], true),
            f("review_author", Text, &["data", "review", "author"], true),
            f("review_state", Text, &["data", "review", "state"], true),
            f("review_body", Text, &["data", "review", "body"], true),
            f("review_url", Text, &["data", "review", "url"], true),
            f("check_conclusion", Text, &["data", "checks", "conclusion"], true),
            f("check_app", Text, &["data", "checks", "app"], true),
            f("head_branch", Text, &["data", "checks", "headBranch"], true),
        ],
        "discord" => {
            let mut fields = message();
            fields.extend([
                f("channel", Text, &["data", "channel"], false),
                f("channel_id", Text, &["data", "channelId"], false),
                f("server", Text, &["data", "server"], false),
            ]);
            fields
        }
        "telegram" => {
            let mut fields = message();
            fields.extend([f("chat", Text, &["data", "chat"], false), f("chat_id", Text, &["data", "chatId"], false)]);
            fields
        }
        "slack" => {
            let mut fields = message();
            fields.extend([
                f("channel", Text, &["data", "channel"], false),
                f("channel_id", Text, &["data", "channelId"], false),
                f("workspace", Text, &["data", "workspace"], false),
                f("thread_id", Text, &["data", "threadId"], true),
            ]);
            fields
        }
        _ => Vec::new(),
    }
}

/// `workflowTriggerRecord`: the values at the paths of the fields, without empty ones.
pub fn trigger_record(fields: &[AnswerField], record: &Value) -> Value {
    let mut out = Map::new();
    for field in fields {
        let mut at = Some(record);
        for key in field.path.iter().flatten() {
            at = at.and_then(Value::as_object).and_then(|map| map.get(key));
        }
        match at {
            None | Some(Value::Null) => {}
            Some(Value::String(text)) if text.is_empty() => {}
            Some(value) => {
                out.insert(field.name.clone(), value.clone());
            }
        }
    }
    Value::Object(out)
}

// ------------------------------------------------------------------------------------------------ sources and problems

/// `WorkflowAnswerSource`.
#[derive(Clone, Debug)]
pub struct AnswerSource<'g> {
    pub node: &'g Node,
    pub fields: Vec<AnswerField>,
    pub built_in: bool,
}

impl AnswerSource<'_> {
    pub fn to_value(&self) -> Value {
        json!({
            "nodeId": self.node.id,
            "fields": self.fields.iter().map(AnswerField::to_value).collect::<Vec<_>>(),
            "builtIn": self.built_in,
        })
    }
}

/// `workflowAnswerSources` over the graph's own edges and the host scope (trigger fields count).
pub fn answer_sources<'g>(graph: &'g Graph, node_id: &str) -> Vec<AnswerSource<'g>> {
    answer_sources_over(graph, node_id, &graph.edges, true)
}

/// `workflowAnswerSources(graph, nodeId, edges, scope)`.
pub fn answer_sources_over<'g>(
    graph: &'g Graph,
    node_id: &str,
    edges: &[Edge],
    trigger_scope: bool,
) -> Vec<AnswerSource<'g>> {
    let nodes: HashMap<&str, &'g Node> = graph.nodes.iter().map(|node| (node.id.as_str(), node)).collect();
    let mut sources = Vec::new();
    let mut seen: HashSet<String> = HashSet::from([node_id.to_owned()]);
    visit_sources(node_id, edges, &nodes, trigger_scope, &mut seen, &mut sources);
    sources
}

fn visit_sources<'g>(
    id: &str,
    edges: &[Edge],
    nodes: &HashMap<&str, &'g Node>,
    trigger_scope: bool,
    seen: &mut HashSet<String>,
    sources: &mut Vec<AnswerSource<'g>>,
) {
    for edge in edges {
        if edge.to != id || edge.ty != "text" || seen.contains(&edge.from) {
            continue;
        }
        seen.insert(edge.from.clone());
        let Some(node) = nodes.get(edge.from.as_str()).copied() else { continue };
        let fields = answer_fields_of(node);
        let built_in = if fields.is_empty() && trigger_scope { trigger_fields(node) } else { Vec::new() };
        if !fields.is_empty() {
            sources.push(AnswerSource { node, fields, built_in: false });
        } else if !built_in.is_empty() {
            sources.push(AnswerSource { node, fields: built_in, built_in: true });
        } else if node.kind == "condition" || node.kind == "approval" {
            visit_sources(&node.id, edges, nodes, trigger_scope, seen, sources);
        }
    }
}

/// `workflowInputAnswerFields`: every field name a step can read, with the fields that give it.
pub fn input_answer_fields(graph: &Graph, node_id: &str) -> Vec<(String, Vec<AnswerField>)> {
    let mut found: Vec<(String, Vec<AnswerField>)> = Vec::new();
    for source in answer_sources(graph, node_id) {
        for field in source.fields {
            match found.iter_mut().find(|(name, _)| *name == field.name) {
                Some((_, list)) => list.push(field),
                None => found.push((field.name.clone(), vec![field])),
            }
        }
    }
    found
}

/// `WorkflowAnswerProblem` (the kinds found without the path walk).
#[derive(Clone, Debug, PartialEq)]
pub enum AnswerProblem {
    Spec(SpecProblem),
    Check,
    Field(String),
    Test(String),
    Template { name: String, field: String },
    Conflict(String),
}

impl AnswerProblem {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Spec(_) => "spec",
            Self::Check => "check",
            Self::Field(_) => "field",
            Self::Test(_) => "test",
            Self::Template { .. } => "template",
            Self::Conflict(_) => "conflict",
        }
    }

    pub fn to_value(&self, node_id: &str) -> Value {
        match self {
            Self::Spec(spec) => json!({ "nodeId": node_id, "code": "spec", "spec": spec.to_value() }),
            Self::Check => json!({ "nodeId": node_id, "code": "check" }),
            Self::Template { name, field } => {
                json!({ "nodeId": node_id, "code": "template", "name": name, "field": field })
            }
            Self::Field(name) | Self::Test(name) | Self::Conflict(name) => {
                json!({ "nodeId": node_id, "code": self.code(), "name": name })
            }
        }
    }

    /// `workflowAnswerProblemName`.
    pub fn name(&self) -> String {
        match self {
            Self::Spec(SpecProblem::Name { line }) => line.clone(),
            Self::Spec(SpecProblem::Many) => ANSWER_FIELD.to_owned(),
            Self::Spec(
                SpecProblem::Type { name, .. } | SpecProblem::Labels { name } | SpecProblem::Duplicate { name },
            ) => name.clone(),
            Self::Check => CHECK_FIELD.to_owned(),
            Self::Field(name) | Self::Test(name) | Self::Conflict(name) | Self::Template { name, .. } => name.clone(),
        }
    }

    /// `workflowAnswerProblemText`.
    pub fn text(&self) -> String {
        match self {
            Self::Spec(SpecProblem::Name { line }) => format!(
                "answer line \"{line}\" has no valid field name. Use letters, digits and _ (up to 40), then \": type\"."
            ),
            Self::Spec(SpecProblem::Type { name, ty }) => format!(
                "answer field {name} has the unknown type \"{ty}\". Use text, number, yes/no, list, or labels like high|normal|low."
            ),
            Self::Spec(SpecProblem::Labels { name }) => {
                format!("answer field {name} needs two or more labels, like high|low.")
            }
            Self::Spec(SpecProblem::Duplicate { name }) => format!("answer field {name} is there twice."),
            Self::Spec(SpecProblem::Many) => format!("an answer has at most {MAX_FIELDS} fields."),
            Self::Check => "check is not valid. Write tests like: priority = high, count > 2, urgent, not done, title contains \"refund\"; join them with and / or.".to_owned(),
            Self::Field(name) => {
                format!("check uses field {name}, but no connected step before it gives that field in its answer.")
            }
            Self::Test(name) => format!(
                "check cannot test field {name} like that: compare a number with = != > >= < <=, a yes/no with = yes or = no, a choice with = and one of its labels, and text or a list with = != or contains."
            ),
            Self::Template { name, field } => format!(
                "{field} uses {{{{{name}}}}}, but no connected step before it gives that field in its answer, so the step fails when it runs."
            ),
            Self::Conflict(name) => {
                format!("two steps before it give the field {name} with different types. Rename one of them.")
            }
        }
    }
}

/// `nodeAnswerProblemsWithoutPaths` (host scope).
pub fn node_answer_problems(graph: &Graph, node: &Node) -> Vec<AnswerProblem> {
    let mut problems = Vec::new();
    let spec = field_string(node, ANSWER_FIELD);
    if !js_trim(spec).is_empty() && can_give_answer(node) {
        problems.extend(parse_spec(spec).1.into_iter().map(AnswerProblem::Spec));
    }
    let check = if node.kind == "condition" { js_trim(field_string(node, CHECK_FIELD)) } else { "" };
    let names: Vec<(&str, String)> = template_fields(&node.kind)
        .into_iter()
        .flat_map(|field| template_names(field_string(node, field)).into_iter().map(move |name| (field, name)))
        .collect();
    if check.is_empty() && names.is_empty() {
        return problems;
    }
    let available = input_answer_fields(graph, &node.id);
    let options_of = |name: &str| available.iter().find(|(key, _)| key == name).map(|(_, list)| list);
    // `fieldOf`: `None` when nothing gives the name, `Some(None)` when the givers disagree on the type.
    let field_of = |name: &str| -> Option<Option<&AnswerField>> {
        let options = options_of(name)?;
        let kinds: HashSet<String> =
            options.iter().map(|option| format!("{}:{}", option.ty.number_kind(), option.labels.join("|"))).collect();
        Some(if kinds.len() == 1 { options.first() } else { None })
    };
    let mut conflicts: Vec<String> = Vec::new();
    let mut known = |name: &str, problems: &mut Vec<AnswerProblem>| -> Option<AnswerField> {
        let field = field_of(name);
        if matches!(field, Some(None)) && !conflicts.iter().any(|known| known == name) {
            conflicts.push(name.to_owned());
            problems.push(AnswerProblem::Conflict(name.to_owned()));
        }
        field.flatten().cloned()
    };
    for (field, name) in &names {
        if options_of(name).is_none() {
            problems.push(AnswerProblem::Template { name: name.clone(), field: (*field).to_owned() });
        } else {
            known(name, &mut problems);
        }
    }
    let parsed = if check.is_empty() { None } else { parse_check(check) };
    if !check.is_empty() && parsed.is_none() {
        problems.push(AnswerProblem::Check);
    }
    for test in parsed.iter().flatten().flatten() {
        if options_of(&test.name).is_none() {
            problems.push(AnswerProblem::Field(test.name.clone()));
            continue;
        }
        if let Some(field) = known(&test.name, &mut problems)
            && !test_fits(test, &field)
        {
            problems.push(AnswerProblem::Test(test.name.clone()));
        }
    }
    problems
}

/// `testFits`.
fn test_fits(test: &CheckTest, field: &AnswerField) -> bool {
    if test.operator == "set" || test.operator == "unset" {
        return true;
    }
    let ordered = matches!(test.operator, ">" | ">=" | "<" | "<=");
    let value = js_lower(js_trim(&test.value));
    let equality = test.operator == "=" || test.operator == "!=";
    match field.ty {
        AnswerType::Number | AnswerType::Integer => {
            js_number(&value).is_finite() || (test.operator == "contains" && !value.is_empty())
        }
        AnswerType::YesNo => equality && matches!(value.as_str(), "yes" | "no" | "true" | "false"),
        AnswerType::Choice => equality && field.labels.iter().any(|label| js_lower(label) == value),
        AnswerType::List => {
            if ordered {
                js_number(&value).is_finite()
            } else {
                !value.is_empty()
            }
        }
        AnswerType::Text => !ordered && !value.is_empty(),
    }
}

/// `workflowNodeAnswerNames`: the field names the templates and the check of a node read.
pub fn node_answer_names(node: &Node) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for field in template_fields(&node.kind) {
        for name in template_names(field_string(node, field)) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    if node.kind == "condition"
        && let Some(check) = parse_check(field_string(node, CHECK_FIELD))
    {
        for test in check.into_iter().flatten() {
            if !names.contains(&test.name) {
                names.push(test.name);
            }
        }
    }
    names
}

// ------------------------------------------------------------------------------------------------ the host layer

/// `answerFields(step.settings)`.
pub fn answer_fields(settings: Option<&Map<String, Value>>) -> Vec<AnswerField> {
    match settings.and_then(|fields| fields.get(ANSWER_FIELD)).and_then(Value::as_str) {
        Some(spec) if !js_trim(spec).is_empty() => parse_spec(spec).0,
        _ => Vec::new(),
    }
}

/// `givenAnswer`: what the output of a source step gives.
pub fn given_answer(source: &AnswerSource<'_>, output: &str) -> Answer {
    if source.built_in {
        return trigger_answer(source.node, output);
    }
    let Some(record) = last_json_object(output) else { return Answer::default() };
    let given = if source.node.kind == "trigger" { record.get("data").unwrap_or(&record) } else { &record };
    check_answer(&source.fields, given, ExtraKeys::Ignore).0
}

fn trigger_answer(node: &Node, output: &str) -> Answer {
    let fields = trigger_fields(node);
    let record = if node.fields.get("trigger").and_then(Value::as_str) == Some("schedule") {
        Some(workflow_schedule_record(output)).filter(|record| !record.is_null())
    } else {
        last_json_object(output)
    };
    record.map_or_else(Answer::default, |record| {
        check_answer(&fields, &trigger_record(&fields, &record), ExtraKeys::Ignore).0
    })
}

fn given_answers<'g>(
    graph: &'g Graph,
    node_id: &str,
    latest: &HashMap<String, Step>,
) -> Vec<(AnswerSource<'g>, Answer)> {
    let mut given: Vec<(AnswerSource<'g>, i64, String)> = answer_sources(graph, node_id)
        .into_iter()
        .filter_map(|source| {
            let step = latest.get(&source.node.id)?;
            let output = step.output.as_deref().filter(|output| step.status == "done" && !output.is_empty())?;
            Some((source, step.sequence, output.to_owned()))
        })
        .collect();
    given.sort_by_key(|(_, sequence, _)| *sequence);
    given
        .into_iter()
        .map(|(source, _, output)| {
            let answer = given_answer(&source, &output);
            (source, answer)
        })
        .collect()
}

/// `stepAnswer`: everything the done source steps of a node gave, later steps first to win.
pub fn step_answer(graph: &Graph, node_id: &str, latest: &HashMap<String, Step>) -> Answer {
    let mut answer = Answer::default();
    for (_, given) in given_answers(graph, node_id, latest) {
        for (name, value) in given.0 {
            answer.set(&name, value);
        }
    }
    answer
}

/// `TemplateReader`: who reads the filled text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    Model,
    Person,
    Lines,
}

impl Reader {
    pub fn parse(text: &str) -> Self {
        match text {
            "person" => Self::Person,
            "lines" => Self::Lines,
            _ => Self::Model,
        }
    }
}

/// `templateValues`: every name a node can read (empty when no value came), filled for the reader.
pub fn template_values(graph: &Graph, node_id: &str, latest: &HashMap<String, Step>, reader: Reader) -> TemplateValues {
    let mut values = TemplateValues::default();
    for source in answer_sources(graph, node_id) {
        for field in &source.fields {
            values.set(&field.name, String::new());
        }
    }
    for (source, answer) in given_answers(graph, node_id, latest) {
        for field in &source.fields {
            let Some(value) = answer.get(&field.name) else { continue };
            let text = match (reader, value) {
                (Reader::Model, _) => template_text(field, Some(value)),
                (Reader::Lines, AnswerValue::List(items)) => items.join("\n"),
                _ => value_text(Some(value)),
            };
            values.set(&field.name, text);
        }
    }
    values
}

/// `AnswerGap`: why a step cannot read its fields.
#[derive(Clone, Debug, PartialEq)]
pub struct AnswerGap {
    /// `setup` (the workflow is wrong) or `source` (the step that gives the field did not finish).
    pub kind: &'static str,
    pub names: String,
}

/// `stepAnswerGap`.
pub fn step_answer_gap(graph: &Graph, node: &Node, ended_without_answer: &dyn Fn(&str) -> bool) -> Option<AnswerGap> {
    let sources = answer_sources(graph, &node.id);
    let typed = sources.iter().any(|source| !source.built_in);
    let problems: Vec<AnswerProblem> = node_answer_problems(graph, node)
        .into_iter()
        .filter(|problem| typed && *problem != AnswerProblem::Check)
        .collect();
    if !problems.is_empty() {
        let mut names: Vec<String> = Vec::new();
        for name in problems.iter().map(AnswerProblem::name) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        return Some(AnswerGap { kind: "setup", names: names.join(", ") });
    }
    let used = node_answer_names(node);
    if used.is_empty() {
        return None;
    }
    let lost: Vec<String> = used
        .into_iter()
        .filter(|name| {
            let giving: Vec<(&AnswerSource<'_>, &AnswerField)> = sources
                .iter()
                .filter_map(|source| {
                    source.fields.iter().find(|field| field.name == *name).map(|field| (source, field))
                })
                .collect();
            !giving.is_empty()
                && giving.iter().any(|(_, field)| !field.optional)
                && giving.iter().all(|(source, _)| ended_without_answer(&source.node.id))
        })
        .collect();
    (!lost.is_empty()).then(|| AnswerGap { kind: "source", names: lost.join(", ") })
}

/// `readableAnswerInputs`: an input that is the JSON answer of a source step reads as `name: value` lines.
pub fn readable_answer_inputs(
    graph: &Graph,
    node_id: &str,
    latest: &HashMap<String, Step>,
    inputs: &[String],
) -> Vec<String> {
    let mut given: Vec<(String, Answer)> = Vec::new();
    for source in answer_sources(graph, node_id) {
        let Some(output) = latest.get(&source.node.id).and_then(|step| step.output.as_deref()) else { continue };
        if output.is_empty() || source.node.kind == "trigger" {
            continue;
        }
        let key = js_trim(output).to_owned();
        let answer = given_answer(&source, output);
        match given.iter_mut().find(|(known, _)| *known == key) {
            Some(entry) => entry.1 = answer,
            None => given.push((key, answer)),
        }
    }
    if given.is_empty() {
        return inputs.to_vec();
    }
    inputs
        .iter()
        .map(|input| {
            let key = js_trim(input);
            given
                .iter()
                .find(|(known, _)| known == key)
                .map_or_else(|| input.clone(), |(_, answer)| answer_lines(answer))
        })
        .collect()
}

/// `modelAnswerAsk`.
pub fn model_answer_ask(fields: &[AnswerField]) -> String {
    format!("Answer with only one JSON object, with no other text, with these fields:\n{}", answer_instruction(fields))
}

/// `agentAnswerAsk`.
pub fn agent_answer_ask(fields: &[AnswerField]) -> String {
    format!(
        "Give your answer with the codebot.{ANSWER_TOOL} tool, as {{\"answer\":{{…}}}}, with these fields:\n{}\nWhen it is not in your tool list, run it with codebot.tool_call. It checks the fields at once; when it tells you a problem, correct the answer and call it again. When you cannot call it, end your reply with the same JSON object.",
        answer_instruction(fields)
    )
}

/// `toolAnswerFixAsk`.
pub fn tool_answer_fix_ask(fields: &[AnswerField], problems: &[ValueProblem]) -> String {
    format!(
        "The answer did not fit: {}. Call {ANSWER_TOOL} again with the corrected answer, with these fields:\n{}",
        fix_text(problems),
        answer_instruction(fields)
    )
}

/// `answerFixAsk`.
pub fn answer_fix_ask(fields: &[AnswerField], problems: &[ValueProblem]) -> String {
    format!(
        "Your answer did not fit: {}. Send only the corrected JSON object with these fields:\n{}",
        fix_text(problems),
        answer_instruction(fields)
    )
}

fn json_problem(fields: &[AnswerField]) -> Vec<ValueProblem> {
    let names = fields.iter().map(|field| field.name.as_str()).collect::<Vec<_>>().join(", ");
    vec![ValueProblem { name: names, problem: "json" }]
}

/// `readAnswer`: the answer as JSON text, or what is wrong with it.
pub fn read_answer(fields: &[AnswerField], text: &str) -> Result<String, Vec<ValueProblem>> {
    match last_json_object(text) {
        Some(record) => read_given_answer(fields, &record),
        None => Err(json_problem(fields)),
    }
}

/// `readGivenAnswer`.
pub fn read_given_answer(fields: &[AnswerField], value: &Value) -> Result<String, Vec<ValueProblem>> {
    let (answer, problems) = check_answer(fields, value, ExtraKeys::Refuse);
    if problems.is_empty() { Ok(answer.json_text()) } else { Err(problems) }
}

/// `runInputProblems`: what is wrong with the input of a manual run for the answer fields of its trigger.
pub fn run_input_problems(trigger: &Node, input: &str) -> Vec<ValueProblem> {
    let fields = answer_fields_of(trigger);
    if fields.is_empty() {
        return Vec::new();
    }
    let Some(record) = last_json_object(input) else { return json_problem(&fields) };
    let given = record.get("data").unwrap_or(&record);
    check_answer(&fields, given, ExtraKeys::RefuseMiscased).1
}

/// `withRunAnswerSpec`: the node with the answer spec it had when the run started.
pub fn with_run_answer_spec(node: &Node, run_node: Option<&Node>) -> Node {
    let Some(run_node) = run_node.filter(|run_node| run_node.kind == node.kind) else { return node.clone() };
    let mut fields: Map<String, Value> =
        node.fields.iter().filter(|(name, _)| *name != ANSWER_FIELD).map(|(k, v)| (k.clone(), v.clone())).collect();
    if let Some(spec) = run_node.fields.get(ANSWER_FIELD) {
        fields.insert(ANSWER_FIELD.to_owned(), spec.clone());
    }
    Node { fields, ..node.clone() }
}

/// `answerProblemNames`.
pub fn answer_problem_names(problems: &[ValueProblem]) -> String {
    problems.iter().map(|problem| problem.name.as_str()).collect::<Vec<_>>().join(", ")
}

/// `webhookAnswerEvent`: the event with its data cut to the answer fields of the trigger, or the problems.
pub fn webhook_answer_event(trigger: &Node, event: &Value) -> Result<Value, Vec<ValueProblem>> {
    let fields = answer_fields_of(trigger);
    if fields.is_empty() {
        return Ok(event.clone());
    }
    let (answer, problems) = check_answer(&fields, &event["data"], ExtraKeys::RefuseMiscased);
    if !problems.is_empty() {
        return Err(problems);
    }
    let mut next = event.clone();
    if let Some(map) = next.as_object_mut() {
        map.insert("data".into(), answer.to_value());
    }
    Ok(next)
}

/// `workflowAnswerJsonSchema`.
pub fn answer_json_schema(fields: &[AnswerField]) -> Value {
    let properties: Map<String, Value> = fields
        .iter()
        .map(|field| {
            let schema = match field.ty {
                AnswerType::Text => json!({ "type": "string" }),
                AnswerType::Number => json!({ "type": "number" }),
                AnswerType::Integer => json!({ "type": "integer" }),
                AnswerType::YesNo => json!({ "type": "boolean" }),
                AnswerType::List => json!({ "type": "array", "items": { "type": "string" } }),
                AnswerType::Choice => json!({ "type": "string", "enum": field.labels }),
            };
            (field.name.clone(), schema)
        })
        .collect();
    let required: Vec<&str> = fields.iter().filter(|field| !field.optional).map(|field| field.name.as_str()).collect();
    json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false })
}
