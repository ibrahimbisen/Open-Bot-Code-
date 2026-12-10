//! The zod 4 schemas of the router's own tools, on top of the runtime validator ([`codebot_runtime::tools::zod::S`]):
//! the leaves (strings, numbers, booleans, enums) are the runtime's; this module adds what the router's schemas use
//! besides: literals, `.regex(pattern, message)`, `.refine(check, message)`, and objects, arrays and unions whose
//! members are these schemas.
//!
//! zod 4 rules kept here:
//! - A check issue (`too_small`, `too_big`, `invalid_format`, `custom`) lets the next checks run; any other issue
//!   (`invalid_type`, `invalid_value`, `invalid_union`, `unrecognized_keys`) aborts them: a `.refine` runs only when
//!   no aborting issue came before it in the same schema.
//! - An array longer than its `.max()` gets only its `too_big` issue, which aborts (zod 4.6 `capSize`); its items are
//!   not parsed.
//! - A union whose options all fail, with exactly one option that did not abort, gives that option's issues; else one
//!   `invalid_union` issue (`Invalid input`) with the issues of every option.
//!
//! A custom issue keeps the runtime's [`Code::InvalidFormat`] (a check issue) and writes `"code": "custom"` in its JSON.
use codebot_runtime::tools::zod::{Code, Issue, Pattern, S, Seg};
use serde_json::{Map, Value, json};

pub enum Z {
    /// A leaf of the runtime validator.
    S(S),
    /// `z.string().regex(pattern, message)`.
    Regex(Pattern, &'static str),
    /// `z.literal(value)`.
    Literal(&'static str),
    /// `.refine(check, message)` (with `{ path }` for an object refine that names a member).
    Refine(Box<Z>, fn(&Value) -> bool, &'static str, &'static [&'static str]),
    Opt(Box<Z>),
    Nullable(Box<Z>),
    Arr(Box<Z>, Option<usize>, Option<usize>),
    /// `z.object` (unknown keys are dropped) or `z.strictObject` (unknown keys fail).
    Obj(Vec<(&'static str, Z)>, bool),
    Union(Vec<Z>),
}

impl Z {
    pub fn opt(self) -> Z {
        Z::Opt(Box::new(self))
    }
    pub fn nullable(self) -> Z {
        Z::Nullable(Box::new(self))
    }
    pub fn refine(self, check: fn(&Value) -> bool, message: &'static str) -> Z {
        Z::Refine(Box::new(self), check, message, &[])
    }
    pub fn array(item: Z, min: Option<usize>, max: Option<usize>) -> Z {
        Z::Arr(Box::new(item), min, max)
    }
    pub fn strict(shape: Vec<(&'static str, Z)>) -> Z {
        Z::Obj(shape, true)
    }
    pub fn object(shape: Vec<(&'static str, Z)>) -> Z {
        Z::Obj(shape, false)
    }

    /// `schema.safeParse(value)`.
    pub fn safe_parse(&self, value: Option<&Value>) -> Result<Value, Vec<Issue>> {
        let mut issues = Vec::new();
        let parsed = self.parse(value, &mut Vec::new(), &mut issues);
        match parsed {
            Some(parsed) if issues.is_empty() => Ok(parsed.unwrap_or(Value::Null)),
            _ => Err(issues),
        }
    }

    /// As [`S::parse`].
    pub fn parse(&self, value: Option<&Value>, path: &mut Vec<Seg>, issues: &mut Vec<Issue>) -> Option<Option<Value>> {
        match self {
            Z::S(leaf) => leaf.parse(value, path, issues),
            Z::Opt(inner) => match value {
                None => Some(None),
                Some(_) => inner.parse(value, path, issues),
            },
            Z::Nullable(inner) => match value {
                Some(Value::Null) => Some(Some(Value::Null)),
                _ => inner.parse(value, path, issues),
            },
            Z::Regex(pattern, message) => {
                let Some(Value::String(text)) = value else {
                    return S::string().parse(value, path, issues);
                };
                if (pattern.matches)(text) {
                    return Some(Some(Value::String(text.clone())));
                }
                issues.push(issue(
                    path,
                    Code::InvalidFormat,
                    message,
                    vec![
                        ("origin", json!("string")),
                        ("code", json!("invalid_format")),
                        ("format", json!("regex")),
                        ("pattern", json!(pattern.source)),
                    ],
                ));
                None
            }
            Z::Literal(expected) => {
                if value.and_then(Value::as_str) == Some(*expected) {
                    return Some(Some(Value::String((*expected).to_string())));
                }
                issues.push(issue(
                    path,
                    Code::InvalidValue,
                    &format!("Invalid input: expected {}", json!(expected)),
                    vec![("code", json!("invalid_value")), ("values", json!([expected]))],
                ));
                None
            }
            Z::Refine(inner, check, message, at) => {
                let before = issues.len();
                let parsed = inner.parse(value, path, issues);
                if aborted(&issues[before..]) || capped(inner, value) {
                    return None;
                }
                let checked = match &parsed {
                    Some(Some(parsed)) => Some(parsed.clone()),
                    Some(None) => return parsed,
                    // A check issue came first: zod runs the refine on the value it has.
                    None => value.map(|value| trimmed_like(inner, value)),
                };
                if let Some(checked) = checked
                    && !check(&checked)
                {
                    let mut at_path = path.clone();
                    at_path.extend(at.iter().map(|key| Seg::Key((*key).to_string())));
                    issues.push(issue(&at_path, Code::InvalidFormat, message, vec![("code", json!("custom"))]));
                    return None;
                }
                parsed
            }
            Z::Arr(item, min, max) => {
                let Some(Value::Array(items)) = value else {
                    return S::array(S::Any).parse(value, path, issues);
                };
                // zod 4.6 `capSize`: an array longer than its maximum gets only the `too_big` issue, which aborts; its
                // items are not parsed.
                if let Some(max) = max
                    && items.len() > *max
                {
                    issues.push(size(path, Code::TooBig, "array", "items", *max, "<="));
                    return None;
                }
                let before = issues.len();
                let mut out = Vec::new();
                for (index, entry) in items.iter().enumerate() {
                    path.push(Seg::Idx(index));
                    let parsed = item.parse(Some(entry), path, issues);
                    path.pop();
                    if let Some(Some(parsed)) = parsed {
                        out.push(parsed);
                    }
                }
                // The length checks run after the items (they have a `when`, so item issues do not skip them).
                if let Some(min) = min
                    && items.len() < *min
                {
                    issues.push(size(path, Code::TooSmall, "array", "items", *min, ">="));
                }
                (issues.len() == before).then_some(Some(Value::Array(out)))
            }
            Z::Obj(shape, strict) => {
                let Some(Value::Object(map)) = value else {
                    return S::strict(Vec::new()).parse(value, path, issues);
                };
                let before = issues.len();
                let mut out = Map::new();
                for (key, schema) in shape {
                    path.push(Seg::Key((*key).to_string()));
                    let parsed = schema.parse(map.get(*key), path, issues);
                    path.pop();
                    if let Some(Some(parsed)) = parsed {
                        out.insert((*key).to_string(), parsed);
                    }
                }
                if *strict {
                    let unknown: Vec<&String> = map.keys().filter(|key| !shape.iter().any(|(name, _)| name == key)).collect();
                    if !unknown.is_empty() {
                        let list: Vec<String> = unknown.iter().map(|key| format!("\"{key}\"")).collect();
                        let message = if list.len() == 1 {
                            format!("Unrecognized key: {}", list[0])
                        } else {
                            format!("Unrecognized keys: {}", list.join(", "))
                        };
                        issues.push(issue(
                            path,
                            Code::UnrecognizedKeys,
                            &message,
                            vec![("code", json!("unrecognized_keys")), ("keys", json!(unknown))],
                        ));
                    }
                }
                (issues.len() == before).then_some(Some(Value::Object(out)))
            }
            Z::Union(options) => {
                let mut results: Vec<Vec<Issue>> = Vec::new();
                for option in options {
                    let mut scratch = Vec::new();
                    let parsed = option.parse(value, &mut path.clone(), &mut scratch);
                    if let Some(parsed) = parsed
                        && scratch.is_empty()
                    {
                        return Some(parsed);
                    }
                    results.push(scratch);
                }
                let open: Vec<&Vec<Issue>> = results.iter().filter(|found| !aborted(found)).collect();
                if let [only] = open.as_slice() {
                    issues.extend(only.iter().cloned());
                    return None;
                }
                let errors: Vec<Value> = results
                    .iter()
                    .map(|found| {
                        Value::Array(
                            found
                                .iter()
                                .map(|found| {
                                    let mut relative = found.clone();
                                    relative.path.drain(..path.len().min(relative.path.len()));
                                    relative.to_json()
                                })
                                .collect(),
                        )
                    })
                    .collect();
                issues.push(issue(
                    path,
                    Code::InvalidUnion,
                    "Invalid input",
                    vec![("code", json!("invalid_union")), ("errors", Value::Array(errors))],
                ));
                None
            }
        }
    }
}

/// An array schema whose input is longer than its maximum: its `too_big` issue aborts (zod's `capSize`).
fn capped(schema: &Z, value: Option<&Value>) -> bool {
    match (schema, value) {
        (Z::Arr(_, _, Some(max)), Some(Value::Array(items))) => items.len() > *max,
        _ => false,
    }
}

impl Z {
    /// `schema.safeParse(value, { reportInput: true })`: each issue also carries its `input` (the value that the
    /// failing schema saw, after a trim), which zod's JSON shows after `message`.
    pub fn safe_parse_reporting(&self, value: Option<&Value>) -> Result<Value, Vec<Issue>> {
        self.safe_parse(value).map_err(|mut issues| {
            for found in &mut issues {
                if let Some(input) = self.input_at(value, &found.path) {
                    found.fields.push(("input", input));
                }
            }
            issues
        })
    }

    /// The input of the schema at `path` (`None` is `undefined`, which JSON leaves out).
    fn input_at(&self, value: Option<&Value>, path: &[Seg]) -> Option<Value> {
        let value = value?;
        match (self, path.split_first()) {
            (Z::Opt(inner) | Z::Nullable(inner), _) => inner.input_at(Some(value), path),
            (Z::Refine(inner, ..), _) => inner.input_at(Some(value), path),
            (Z::Obj(shape, _), Some((Seg::Key(key), rest))) => {
                let (_, member) = shape.iter().find(|(name, _)| name == key)?;
                member.input_at(value.get(key.as_str()), rest)
            }
            (Z::Arr(item, ..), Some((Seg::Idx(index), rest))) => item.input_at(value.get(*index), rest),
            (_, None) => Some(trimmed_like(self, value)),
            _ => None,
        }
    }
}

/// The value a leaf gives before its checks (a trimmed string for a trimming string schema).
fn trimmed_like(schema: &Z, value: &Value) -> Value {
    match (schema, value) {
        (Z::S(S::Str { trim: true, .. }), Value::String(text)) => Value::String(js_trim(text).to_string()),
        _ => value.clone(),
    }
}

/// `String.prototype.trim` (JavaScript white space and line ends).
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// zod's `aborted`: an issue that is not a check issue, or an array's `too_big` (zod 4.6 `capSize` sets
/// `continue = false` on it).
fn aborted(issues: &[Issue]) -> bool {
    issues.iter().any(|found| {
        !matches!(found.code, Code::TooSmall | Code::TooBig | Code::InvalidFormat)
            || (found.code == Code::TooBig && found.fields.iter().any(|(key, value)| *key == "origin" && value == "array"))
    })
}

fn issue(path: &[Seg], code: Code, message: &str, fields: Vec<(&'static str, Value)>) -> Issue {
    Issue { path: path.to_vec(), code, message: message.to_string(), string_too_big: None, fields }
}

fn size(path: &[Seg], code: Code, origin: &str, unit: &str, limit: usize, sign: &str) -> Issue {
    let (word, key) = if code == Code::TooSmall { ("Too small", "minimum") } else { ("Too big", "maximum") };
    issue(
        path,
        code,
        &format!("{word}: expected {origin} to have {sign}{limit} {unit}"),
        vec![
            ("origin", json!(origin)),
            ("code", json!(if code == Code::TooSmall { "too_small" } else { "too_big" })),
            (key, json!(limit)),
            ("inclusive", json!(true)),
        ],
    )
}

/// `z.string().min(min).max(max)`.
pub fn text(min: usize, max: usize) -> Z {
    Z::S(S::bounded(min, max))
}

/// `z.string().trim().min(min).max(max)`.
pub fn trimmed(min: usize, max: usize) -> Z {
    Z::S(S::trimmed(min, max))
}

/// `z.string().max(max)`.
pub fn text_max(max: usize) -> Z {
    Z::S(S::Str { trim: false, min: None, max: Some(max), pattern: None })
}

/// `z.boolean()`.
pub fn boolean() -> Z {
    Z::S(S::Bool)
}

/// `z.enum(values)`.
pub fn one_of(values: &'static [&'static str]) -> Z {
    Z::S(S::Enum(values))
}

/// `z.number().int().min(min).max(max)`.
pub fn int_range(min: f64, max: f64) -> Z {
    Z::S(S::Num { int: true, gt: None, gte: Some(min), max: Some(max) })
}
