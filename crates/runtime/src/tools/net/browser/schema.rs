//! The arguments of the `codebot_browser` tools (`browser-tools.ts`): every tool schema and the `run_script` step
//! schema, parsed with the same issues, the same `z.prettifyError` text and the same parsed value as zod 4.6.7.
//!
//! The zod rules this module follows (`node_modules/zod/v4/core`), pinned by the recorded replay
//! (`tests/browser_schema.rs`):
//! - Checks run in declaration order after the type parse. A check without a `when` is skipped once an issue that
//!   does not say `continue: true` exists. The length checks have a `when` (the value has a `length`), so they also
//!   measure a wrong value (an array, or an object with a `length` key), unless an issue says `continue: false` (a
//!   failed `.int()`, or an array that is too long).
//! - Strings are measured in code points; `.trim()` is a check in the chain (`z.string().max(n).trim().min(1)`
//!   measures the untrimmed text first).
//! - An array longer than its `.max()` gets only that issue (`capSize`), with `continue: false`.
//! - Nested issues keep their `continue`, so a failed nested `.int()` stops the length checks of the array around it.
//! - A plain `z.object` (the target kinds, the legacy actions) drops unknown keys; a strict one reports them in the
//!   order `for...in` gives (array indexes first), with `continue: true`, after the issues of its keys.
//! - A discriminated union without a match reports at the discriminator: "Invalid discriminator value. Expected ...".

use super::js::{Js, JsObj};
use crate::js_text::js_trim;
use crate::prompts::turn_context::js_number_string;
use serde_json::Value;
use std::sync::OnceLock;

/// The browser tools, in the order of `BROWSER_TOOL_DEFINITIONS`.
pub const BROWSER_TOOLS: [&str; 33] = [
    "open",
    "list_tabs",
    "status",
    "snapshot",
    "submit_secret",
    "list_logins",
    "list_vault_items",
    "save_vault_item",
    "request_vault_item",
    "delete_vault_item",
    "fill_card",
    "request_takeover",
    "navigate",
    "click",
    "type",
    "fill_fields",
    "press",
    "hover",
    "scroll",
    "select_option",
    "set_checked",
    "drag",
    "upload_files",
    "wait_for",
    "evaluate",
    "set_environment",
    "recording_start",
    "recording_stop",
    "act",
    "screenshot",
    "run_script",
    "handle_dialog",
    "close_tab",
];

/// `CODEBOT_BROWSER_NAMESPACE`.
pub const CODEBOT_BROWSER_NAMESPACE: &str = "codebot_browser";
/// `BROWSER_SCRIPT_MAX_STEPS`.
pub const BROWSER_SCRIPT_MAX_STEPS: usize = 200;
/// `BROWSER_SCRIPT_MAX_SLEEP_MS`.
pub const BROWSER_SCRIPT_MAX_SLEEP_MS: u64 = 25_000;
/// `BROWSER_SCRIPT_DEFAULT_TIMEOUT_MS`.
pub const BROWSER_SCRIPT_DEFAULT_TIMEOUT_MS: u64 = 60_000;
/// `BROWSER_FILL_FIELDS_MAX_TEXT_BYTES`.
pub const FILL_FIELDS_MAX_TEXT_BYTES: usize = 16 * 1024;
/// `BROWSER_FILL_FIELDS_MAX_FIELDS`.
pub const FILL_FIELDS_MAX_FIELDS: usize = 16;
/// `BROWSER_FILL_FIELDS_MAX_TIMEOUT_MS`.
pub const FILL_FIELDS_MAX_TIMEOUT_MS: u64 = 30_000;

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// A path segment of an issue.
#[derive(Debug, Clone, PartialEq)]
pub enum Seg {
    Key(String),
    Idx(usize),
}

/// zod's `continue` of an issue: unset, `true` or `false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cont {
    Unset,
    Yes,
    No,
}

/// One zod issue: where, and the English message.
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    pub path: Vec<Seg>,
    pub message: String,
    cont: Cont,
}

impl Issue {
    fn new(message: impl Into<String>, cont: Cont) -> Self {
        Self {
            path: Vec::new(),
            message: message.into(),
            cont,
        }
    }
}

/// `z.prettifyError(error)`: the issues sorted by path length (stable), `✖ message` and `  → at path` lines.
pub fn prettify(issues: &[Issue]) -> String {
    let mut sorted: Vec<&Issue> = issues.iter().collect();
    sorted.sort_by_key(|issue| issue.path.len());
    let mut lines = Vec::new();
    for issue in sorted {
        lines.push(format!("✖ {}", issue.message));
        if !issue.path.is_empty() {
            lines.push(format!("  → at {}", dot_path(&issue.path)));
        }
    }
    lines.join("\n")
}

/// zod's `toDotPath`: `[0]` for an index, `["key"]` for a key with a character outside `[A-Za-z0-9_$]`.
fn dot_path(path: &[Seg]) -> String {
    let mut segs: Vec<String> = Vec::new();
    for seg in path {
        match seg {
            Seg::Idx(n) => segs.push(format!("[{n}]")),
            Seg::Key(k)
                if k.chars()
                    .any(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')) =>
            {
                segs.push(format!(
                    "[{}]",
                    serde_json::to_string(k).unwrap_or_default()
                ));
            }
            Seg::Key(k) => {
                if !segs.is_empty() {
                    segs.push(".".into());
                }
                segs.push(k.clone());
            }
        }
    }
    segs.concat()
}

// ---------------------------------------------------------------- the schema model

/// zod's `optin`: how a key of an object may be absent.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OptIn {
    Optional,
    Defaulted,
}

enum Check {
    MinLen(usize),
    MaxLen(usize),
    /// `.trim()`.
    Trim,
    /// `.refine(fn, message)`; the default message is "Invalid input".
    Refine(fn(&Js) -> bool, &'static str),
    /// `.regex(pattern)`: the test, and the source zod prints.
    Regex(fn(&str) -> bool, &'static str),
    /// `.int()` (a safe integer).
    Int,
    Gte(f64),
    Lte(f64),
}

enum Schema {
    Str(Vec<Check>),
    Num(Vec<Check>),
    Bool,
    Literal(&'static str),
    Enum(&'static [&'static str]),
    Arr(Box<Schema>, Vec<Check>),
    Obj {
        shape: Vec<(&'static str, Schema)>,
        strict: bool,
        checks: Vec<Check>,
    },
    /// `z.discriminatedUnion(key, options)`: each option is an object whose `key` is a literal.
    Union {
        key: &'static str,
        options: Vec<Schema>,
    },
    Opt(Box<Schema>),
    ExactOpt(Box<Schema>),
    Nullable(Box<Schema>),
    Default(Box<Schema>, Js),
}

struct Payload {
    value: Js,
    issues: Vec<Issue>,
}

impl Schema {
    fn optin(&self) -> Option<OptIn> {
        match self {
            Schema::Opt(inner) | Schema::ExactOpt(inner) => Some(match inner.optin() {
                Some(OptIn::Defaulted) => OptIn::Defaulted,
                _ => OptIn::Optional,
            }),
            Schema::Nullable(inner) => inner.optin(),
            Schema::Default(..) => Some(OptIn::Defaulted),
            _ => None,
        }
    }

    /// zod's `optout === "optional"`.
    fn optout(&self) -> bool {
        match self {
            Schema::Opt(_) | Schema::ExactOpt(_) => true,
            Schema::Nullable(inner) => inner.optout(),
            _ => false,
        }
    }

    fn run(&self, input: &Js) -> Payload {
        let mut payload = Payload {
            value: input.clone(),
            issues: Vec::new(),
        };
        match self {
            Schema::Opt(inner) => {
                if !input.is_undefined() {
                    return inner.run(input);
                }
                if inner.optin() == Some(OptIn::Defaulted) {
                    let result = inner.run(input);
                    payload.value = if result.issues.is_empty() {
                        result.value
                    } else {
                        Js::Undefined
                    };
                }
            }
            Schema::ExactOpt(inner) => return inner.run(input),
            Schema::Nullable(inner) => {
                if !matches!(input, Js::Null) {
                    return inner.run(input);
                }
            }
            Schema::Default(inner, default) => {
                if input.is_undefined() {
                    payload.value = default.clone();
                    return payload;
                }
                let mut result = inner.run(input);
                if result.value.is_undefined() {
                    result.value = default.clone();
                }
                return result;
            }
            Schema::Str(checks) => {
                if !matches!(input, Js::Str(_)) {
                    payload.issues.push(invalid_type("string", input));
                }
                run_checks(&mut payload, checks);
            }
            Schema::Num(checks) => {
                if !matches!(input, Js::Num(x) if x.is_finite()) {
                    payload.issues.push(invalid_type("number", input));
                }
                run_checks(&mut payload, checks);
            }
            Schema::Bool => {
                if !matches!(input, Js::Bool(_)) {
                    payload.issues.push(invalid_type("boolean", input));
                }
            }
            Schema::Literal(literal) => {
                if input.as_str() != Some(literal) {
                    payload.issues.push(invalid_value(&[literal]));
                }
            }
            Schema::Enum(options) => {
                if !input.as_str().is_some_and(|text| options.contains(&text)) {
                    payload.issues.push(invalid_value(options));
                }
            }
            Schema::Arr(item, checks) => {
                let Js::Arr(items) = input else {
                    payload.issues.push(invalid_type("array", input));
                    run_checks(&mut payload, checks);
                    return payload;
                };
                if let Some(issue) = cap_size(items.len(), checks) {
                    payload.issues.push(issue);
                    return payload;
                }
                let mut out = Vec::with_capacity(items.len());
                for (index, element) in items.iter().enumerate() {
                    let result = item.run(element);
                    payload
                        .issues
                        .extend(prefixed(Seg::Idx(index), result.issues));
                    out.push(result.value);
                }
                payload.value = Js::Arr(out);
                run_checks(&mut payload, checks);
            }
            Schema::Obj {
                shape,
                strict,
                checks,
            } => {
                let Js::Obj(object) = input else {
                    payload.issues.push(invalid_type("object", input));
                    return payload;
                };
                let mut out = JsObj::new();
                for (key, child) in shape {
                    // `handlePropertyResult`.
                    let present = object.has(key);
                    let result = child.run(object.at(key));
                    let optin = child.optin();
                    let optout = child.optout();
                    if !present && optout && optin == Some(OptIn::Optional) {
                        continue;
                    }
                    let failed = !result.issues.is_empty();
                    if failed {
                        if optin.is_some() && optout && !present {
                            continue;
                        }
                        payload
                            .issues
                            .extend(prefixed(Seg::Key((*key).to_string()), result.issues));
                    }
                    if !present && optin.is_none() {
                        if !failed {
                            let mut issue = Issue::new(
                                "Invalid input: expected nonoptional, received undefined",
                                Cont::Unset,
                            );
                            issue.path = vec![Seg::Key((*key).to_string())];
                            payload.issues.push(issue);
                        }
                        continue;
                    }
                    if !result.value.is_undefined()
                        || present
                        || (optin == Some(OptIn::Defaulted) && !optout)
                    {
                        out.set(*key, result.value);
                    }
                }
                if *strict {
                    let unknown: Vec<String> = object
                        .keys()
                        .into_iter()
                        .filter(|k| !shape.iter().any(|(name, _)| name == k))
                        .map(|k| format!("\"{k}\""))
                        .collect();
                    if !unknown.is_empty() {
                        let plural = if unknown.len() > 1 { "s" } else { "" };
                        payload.issues.push(Issue::new(
                            format!("Unrecognized key{plural}: {}", unknown.join(", ")),
                            Cont::Yes,
                        ));
                    }
                }
                payload.value = Js::Obj(out);
                run_checks(&mut payload, checks);
            }
            Schema::Union { key, options } => {
                let Js::Obj(object) = input else {
                    payload.issues.push(invalid_type("object", input));
                    return payload;
                };
                let chosen = object.at(key).as_str().and_then(|kind| {
                    options
                        .iter()
                        .find(|option| option.literal_of(key) == Some(kind))
                });
                if let Some(option) = chosen {
                    return option.run(input);
                }
                let names: Vec<String> = options
                    .iter()
                    .filter_map(|option| option.literal_of(key))
                    .map(|name| format!("'{name}'"))
                    .collect();
                let mut issue = Issue::new(
                    format!(
                        "Invalid discriminator value. Expected {}",
                        names.join(" | ")
                    ),
                    Cont::Unset,
                );
                issue.path = vec![Seg::Key((*key).to_string())];
                payload.issues.push(issue);
            }
        }
        payload
    }

    /// The literal of `key` in an option of a discriminated union.
    fn literal_of(&self, key: &str) -> Option<&'static str> {
        match self {
            Schema::Obj { shape, .. } => shape.iter().find_map(|(name, schema)| match schema {
                Schema::Literal(literal) if *name == key => Some(*literal),
                _ => None,
            }),
            _ => None,
        }
    }

    fn safe_parse(&self, input: &Js) -> Result<Js, Vec<Issue>> {
        let payload = self.run(input);
        if payload.issues.is_empty() {
            Ok(payload.value)
        } else {
            Err(payload.issues)
        }
    }
}

/// zod's `capSize` for an array: past the smallest `.max()` of the leading length checks, only the first exceeded
/// `.max()` reports, with `continue: false`, and nothing else runs.
fn cap_size(len: usize, checks: &[Check]) -> Option<Issue> {
    let caps: Vec<usize> = checks
        .iter()
        .take_while(|check| matches!(check, Check::MinLen(_) | Check::MaxLen(_)))
        .filter_map(|check| match check {
            Check::MaxLen(max) => Some(*max),
            _ => None,
        })
        .collect();
    let cap = caps.iter().min()?;
    if len <= *cap {
        return None;
    }
    let max = caps.iter().find(|max| len > **max)?;
    Some(Issue::new(
        format!("Too big: expected array to have <={max} items"),
        Cont::No,
    ))
}

fn prefixed(seg: Seg, issues: Vec<Issue>) -> Vec<Issue> {
    issues
        .into_iter()
        .map(|mut issue| {
            issue.path.insert(0, seg.clone());
            issue
        })
        .collect()
}

/// The `received` of an `invalid_type` message: `util.parsedType` through the en locale's `getTypeName`.
fn received(value: &Js) -> String {
    match value {
        Js::Num(x) if x.is_nan() => "NaN".into(),
        Js::Num(x) if x.is_infinite() => js_number_string(*x),
        Js::Null => "null".into(),
        Js::Arr(_) => "array".into(),
        other => other.type_of().into(),
    }
}

fn invalid_type(expected: &str, value: &Js) -> Issue {
    Issue::new(
        format!(
            "Invalid input: expected {expected}, received {}",
            received(value)
        ),
        Cont::Unset,
    )
}

fn invalid_value(values: &[&str]) -> Issue {
    let message = if values.len() == 1 {
        format!("Invalid input: expected \"{}\"", values[0])
    } else {
        let list: Vec<String> = values.iter().map(|v| format!("\"{v}\"")).collect();
        format!("Invalid option: expected one of {}", list.join("|"))
    };
    Issue::new(message, Cont::Unset)
}

/// `runChecks`: see the module notes for the `when` and abort rules.
fn run_checks(payload: &mut Payload, checks: &[Check]) {
    let mut aborted = payload.issues.iter().any(|i| i.cont != Cont::Yes);
    for check in checks {
        if matches!(check, Check::MinLen(_) | Check::MaxLen(_)) {
            if payload.issues.iter().any(|i| i.cont == Cont::No) || !has_length(&payload.value) {
                continue;
            }
        } else if aborted {
            continue;
        }
        let before = payload.issues.len();
        run_check(payload, check);
        if payload.issues.len() != before && !aborted {
            aborted = payload.issues[before..].iter().any(|i| i.cont != Cont::Yes);
        }
    }
}

/// `_whenHasLength`: not null or undefined, and `value.length !== undefined`.
fn has_length(value: &Js) -> bool {
    match value {
        Js::Str(_) | Js::Arr(_) => true,
        Js::Obj(object) => !object.at("length").is_undefined(),
        _ => false,
    }
}

enum Measure<'a> {
    Text(&'a str),
    Count(f64),
}

/// The origin and the length of a value with a `length` (an object's `length` as a comparison reads it).
fn measured(value: &Js) -> (&'static str, Measure<'_>) {
    match value {
        Js::Str(text) => ("string", Measure::Text(text)),
        Js::Arr(items) => ("array", Measure::Count(items.len() as f64)),
        Js::Obj(object) => ("unknown", Measure::Count(object.at("length").to_number())),
        _ => ("unknown", Measure::Count(f64::NAN)),
    }
}

fn sizing(origin: &str) -> Option<&'static str> {
    match origin {
        "string" => Some("characters"),
        "array" => Some("items"),
        _ => None,
    }
}

fn run_check(payload: &mut Payload, check: &Check) {
    match check {
        Check::MaxLen(max) => {
            let (origin, measure) = measured(&payload.value);
            let fits = match measure {
                Measure::Text(text) => text.chars().count() <= *max,
                Measure::Count(n) => n <= *max as f64,
            };
            if !fits {
                let message = match sizing(origin) {
                    Some(unit) => format!("Too big: expected {origin} to have <={max} {unit}"),
                    None => format!("Too big: expected {origin} to be <={max}"),
                };
                payload.issues.push(Issue::new(message, Cont::Yes));
            }
        }
        Check::MinLen(min) => {
            let (origin, measure) = measured(&payload.value);
            let fits = match measure {
                Measure::Text(text) => text.chars().count() >= *min,
                Measure::Count(n) => n >= *min as f64,
            };
            if !fits {
                let message = match sizing(origin) {
                    Some(unit) => format!("Too small: expected {origin} to have >={min} {unit}"),
                    None => format!("Too small: expected {origin} to be >={min}"),
                };
                payload.issues.push(Issue::new(message, Cont::Yes));
            }
        }
        Check::Trim => {
            if let Js::Str(text) = &payload.value {
                payload.value = Js::Str(js_trim(text).to_string());
            }
        }
        Check::Refine(test, message) => {
            if !test(&payload.value) {
                payload.issues.push(Issue::new(*message, Cont::Yes));
            }
        }
        Check::Regex(test, source) => {
            if !test(payload.value.as_str().unwrap_or_default()) {
                payload.issues.push(Issue::new(
                    format!("Invalid string: must match pattern {source}"),
                    Cont::Yes,
                ));
            }
        }
        Check::Int => {
            let x = payload.value.to_number();
            if !(x.is_finite() && x.fract() == 0.0) {
                payload.issues.push(Issue::new(
                    "Invalid input: expected int, received number",
                    Cont::No,
                ));
            } else if x > MAX_SAFE_INTEGER {
                payload.issues.push(Issue::new(
                    "Too big: expected int to be <=9007199254740991",
                    Cont::Yes,
                ));
            } else if x < -MAX_SAFE_INTEGER {
                payload.issues.push(Issue::new(
                    "Too small: expected int to be >=-9007199254740991",
                    Cont::Yes,
                ));
            }
        }
        // `!(a >= b)`: NaN fails the check too.
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        Check::Gte(minimum) => {
            if !(payload.value.to_number() >= *minimum) {
                payload.issues.push(Issue::new(
                    format!(
                        "Too small: expected number to be >={}",
                        js_number_string(*minimum)
                    ),
                    Cont::Yes,
                ));
            }
        }
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        Check::Lte(maximum) => {
            if !(payload.value.to_number() <= *maximum) {
                payload.issues.push(Issue::new(
                    format!(
                        "Too big: expected number to be <={}",
                        js_number_string(*maximum)
                    ),
                    Cont::Yes,
                ));
            }
        }
    }
}

// ---------------------------------------------------------------- the schemas of browser-tools.ts

const IDENTIFIER: usize = 128;
const BROWSER_URL: usize = 8_192;
const BROWSER_ACTION_TEXT: usize = 50_000;
const BROWSER_COORDINATE: f64 = 100_000.0;
const BROWSER_DIMENSION: f64 = 16_384.0;
const VAULT_LOGIN_ID: usize = 520;
const PATH_LIMIT: usize = 4_096;
const ATTACHMENTS: usize = 10;
const VAULT_TEXT_LIMIT: usize = 512;
const VAULT_PASSWORD_LIMIT: usize = 1024;
const TWO_STEP_KEY_LIMIT: usize = 1024;
const UI_BLOCK_TITLE: usize = 200;
const BROWSER_SCRIPT_MAX_CHARS: usize = 20_000;
const BROWSER_SCRIPT_MAX_TIMEOUT_MS: f64 = 120_000.0;

fn trimmed_not_empty(value: &Js) -> bool {
    value.as_str().is_some_and(|text| !js_trim(text).is_empty())
}

fn opt(schema: Schema) -> Schema {
    Schema::Opt(Box::new(schema))
}

fn exact_opt(schema: Schema) -> Schema {
    Schema::ExactOpt(Box::new(schema))
}

/// `z.string().min(1).max(INPUT_LIMITS.identifier)`.
fn identifier() -> Schema {
    Schema::Str(vec![Check::MinLen(1), Check::MaxLen(IDENTIFIER)])
}

/// `requiredString(max)`: `z.string().min(1).max(max).refine((value) => value.trim().length > 0)`.
fn required_string(max: usize) -> Schema {
    Schema::Str(vec![
        Check::MinLen(1),
        Check::MaxLen(max),
        Check::Refine(trimmed_not_empty, "Invalid input"),
    ])
}

fn tab_id() -> Schema {
    required_string(IDENTIFIER)
}

/// `z.number().int().nonnegative()`.
fn revision() -> Schema {
    Schema::Num(vec![Check::Int, Check::Gte(0.0)])
}

fn int_range(min: f64, max: f64) -> Schema {
    Schema::Num(vec![Check::Int, Check::Gte(min), Check::Lte(max)])
}

/// `z.number().int().min(0).max(30_000).optional()`.
fn timeout() -> Schema {
    opt(int_range(0.0, 30_000.0))
}

/// `nonBlankString(max)`: `z.string().max(max).trim().min(1)`.
fn non_blank(max: usize) -> Schema {
    Schema::Str(vec![Check::MaxLen(max), Check::Trim, Check::MinLen(1)])
}

fn modifiers() -> Schema {
    opt(Schema::Arr(
        Box::new(Schema::Enum(&["Alt", "Control", "Meta", "Shift"])),
        vec![Check::MinLen(1), Check::MaxLen(4)],
    ))
}

/// `nth`: `z.number().int().min(0).max(MAX_TARGET_NTH - 1).exactOptional()`.
fn nth() -> Schema {
    exact_opt(int_range(0.0, 49.0))
}

fn object(shape: Vec<(&'static str, Schema)>) -> Schema {
    Schema::Obj {
        shape,
        strict: false,
        checks: Vec::new(),
    }
}

fn strict(shape: Vec<(&'static str, Schema)>) -> Schema {
    Schema::Obj {
        shape,
        strict: true,
        checks: Vec::new(),
    }
}

/// `browserTargetSchema`.
fn target() -> Schema {
    let coordinate = || Schema::Num(vec![Check::Gte(0.0), Check::Lte(BROWSER_COORDINATE)]);
    Schema::Union {
        key: "kind",
        options: vec![
            object(vec![
                ("kind", Schema::Literal("ref")),
                ("ref", identifier()),
                ("revision", revision()),
            ]),
            object(vec![
                ("kind", Schema::Literal("role")),
                ("role", non_blank(64)),
                ("name", exact_opt(non_blank(500))),
                ("exact", exact_opt(Schema::Bool)),
                ("nth", nth()),
            ]),
            object(vec![
                ("kind", Schema::Literal("text")),
                ("text", non_blank(500)),
                ("exact", exact_opt(Schema::Bool)),
                ("nth", nth()),
            ]),
            object(vec![
                ("kind", Schema::Literal("css")),
                ("selector", non_blank(2_000)),
                ("nth", nth()),
            ]),
            object(vec![
                ("kind", Schema::Literal("point")),
                ("x", coordinate()),
                ("y", coordinate()),
            ]),
        ],
    }
}

fn vault_text() -> Schema {
    opt(Schema::Str(vec![Check::MaxLen(VAULT_TEXT_LIMIT)]))
}

/// `/^[A-Za-z]{2}$|^$/u`.
fn country_code(text: &str) -> bool {
    text.is_empty() || (text.len() == 2 && text.bytes().all(|b| b.is_ascii_alphabetic()))
}

fn contact_shape() -> Vec<(&'static str, Schema)> {
    vec![
        ("fullName", vault_text()),
        ("address", vault_text()),
        ("address2", vault_text()),
        ("city", vault_text()),
        ("region", vault_text()),
        ("postalCode", vault_text()),
        (
            "country",
            opt(Schema::Str(vec![Check::Regex(
                country_code,
                "/^[A-Za-z]{2}$|^$/u",
            )])),
        ),
        ("phone", vault_text()),
        ("email", vault_text()),
    ]
}

fn navigate_fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("url", opt(required_string(BROWSER_URL))),
        (
            "direction",
            opt(Schema::Enum(&["back", "forward", "reload"])),
        ),
        ("timeoutMs", timeout()),
    ]
}

fn click_fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("target", target()),
        ("timeoutMs", timeout()),
        ("button", opt(Schema::Enum(&["left", "middle", "right"]))),
        ("clickCount", opt(int_range(1.0, 2.0))),
        ("modifiers", modifiers()),
    ]
}

fn type_fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("target", opt(target())),
        ("timeoutMs", timeout()),
        (
            "text",
            Schema::Str(vec![Check::MaxLen(BROWSER_ACTION_TEXT)]),
        ),
        ("mode", opt(Schema::Enum(&["replace", "append"]))),
        ("submit", opt(Schema::Bool)),
    ]
}

fn press_fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("key", required_string(128)),
        ("target", opt(target())),
        ("timeoutMs", timeout()),
    ]
}

fn hover_fields() -> Vec<(&'static str, Schema)> {
    vec![("target", target()), ("timeoutMs", timeout())]
}

fn scroll_fields() -> Vec<(&'static str, Schema)> {
    let delta = || {
        opt(Schema::Num(vec![
            Check::Gte(-100_000.0),
            Check::Lte(100_000.0),
        ]))
    };
    vec![
        ("target", opt(target())),
        ("deltaX", delta()),
        ("deltaY", delta()),
        ("timeoutMs", timeout()),
    ]
}

fn select_option_fields() -> Vec<(&'static str, Schema)> {
    let mut fields = hover_fields();
    fields.push((
        "values",
        Schema::Arr(
            Box::new(Schema::Str(vec![Check::MaxLen(1_000)])),
            vec![Check::MinLen(1), Check::MaxLen(100)],
        ),
    ));
    fields
}

fn set_checked_fields() -> Vec<(&'static str, Schema)> {
    let mut fields = hover_fields();
    fields.push(("checked", Schema::Bool));
    fields
}

fn wait_for_fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("target", opt(target())),
        ("text", opt(required_string(2_000))),
        ("url", opt(required_string(BROWSER_URL))),
        (
            "state",
            opt(Schema::Enum(&["load", "domcontentloaded", "dom-quiet"])),
        ),
        ("timeoutMs", timeout()),
    ]
}

fn evaluate_fields() -> Vec<(&'static str, Schema)> {
    vec![
        (
            "expression",
            Schema::Str(vec![
                Check::MinLen(1),
                Check::MaxLen(64_000),
                Check::Refine(trimmed_not_empty, "expression must not be blank"),
            ]),
        ),
        ("awaitPromise", opt(Schema::Bool)),
        ("timeoutMs", timeout()),
    ]
}

/// `{ tabId, ...fields, snapshot }`.
fn with_tab(fields: Vec<(&'static str, Schema)>, snapshot: bool) -> Vec<(&'static str, Schema)> {
    let mut shape = vec![("tabId", tab_id())];
    shape.extend(fields);
    if snapshot {
        shape.push(("snapshot", opt(Schema::Bool)));
    }
    shape
}

/// SameValueZero of two primitives; objects and arrays are distinct (every parsed one is a new object).
fn same_value_zero(a: &Js, b: &Js) -> bool {
    match (a, b) {
        (Js::Num(x), Js::Num(y)) => x == y || (x.is_nan() && y.is_nan()),
        (Js::Arr(_) | Js::Obj(_) | Js::Func, _) | (_, Js::Arr(_) | Js::Obj(_) | Js::Func) => false,
        _ => a == b,
    }
}

/// `new Set(fields.map((field) => field.ref)).size === fields.length`.
fn distinct_refs(value: &Js) -> bool {
    let Js::Arr(fields) = value else {
        return true;
    };
    let mut seen: Vec<&Js> = Vec::new();
    for field in fields {
        let reference = match field {
            Js::Obj(object) => object.at("ref"),
            _ => &Js::Undefined,
        };
        if !seen.iter().any(|known| same_value_zero(known, reference)) {
            seen.push(reference);
        }
    }
    seen.len() == fields.len()
}

/// The combined UTF-8 size of the field texts is at most 16 KiB.
fn text_bytes_fit(value: &Js) -> bool {
    let Js::Arr(fields) = value else {
        return true;
    };
    let bytes: usize = fields
        .iter()
        .map(|field| match field {
            Js::Obj(object) => match object.at("text") {
                Js::Str(text) => text.len(),
                Js::Undefined => 0,
                other => other.to_js_string().len(),
            },
            _ => 0,
        })
        .sum();
    bytes <= FILL_FIELDS_MAX_TEXT_BYTES
}

/// `!(targets.expiry && (targets.expMonth || targets.expYear))`.
fn one_expiry(value: &Js) -> bool {
    let Js::Obj(targets) = value else {
        return true;
    };
    !(targets.at("expiry").truthy()
        && (targets.at("expMonth").truthy() || targets.at("expYear").truthy()))
}

fn tool_shape(tool: &str) -> Option<Vec<(&'static str, Schema)>> {
    let shape = match tool {
        "open" => vec![
            ("url", required_string(BROWSER_URL)),
            ("browser", opt(Schema::Literal("chrome"))),
        ],
        "list_tabs" | "status" | "list_vault_items" => Vec::new(),
        "snapshot" => with_tab(
            vec![("image", opt(Schema::Enum(&["auto", "always", "never"])))],
            false,
        ),
        "submit_secret" => with_tab(
            vec![
                (
                    "method",
                    Schema::Enum(&["password", "otp", "authenticator"]),
                ),
                (
                    "targets",
                    Schema::Arr(
                        Box::new(target()),
                        vec![Check::MinLen(1), Check::MaxLen(12)],
                    ),
                ),
                (
                    "digits",
                    Schema::Default(Box::new(int_range(0.0, 12.0)), Js::Num(6.0)),
                ),
                ("submission", Schema::Enum(&["click", "enter", "on_input"])),
                ("submitTarget", opt(target())),
                (
                    "loginId",
                    opt(Schema::Str(vec![
                        Check::MinLen(1),
                        Check::MaxLen(VAULT_LOGIN_ID),
                    ])),
                ),
                (
                    "username",
                    opt(Schema::Str(vec![Check::MaxLen(VAULT_TEXT_LIMIT)])),
                ),
            ],
            false,
        ),
        "list_logins" | "recording_start" | "recording_stop" | "close_tab" => {
            with_tab(Vec::new(), false)
        }
        "save_vault_item" => {
            let mut shape = vec![
                ("kind", Schema::Enum(&["contact", "login", "card"])),
                ("id", opt(identifier())),
                ("label", vault_text()),
            ];
            shape.extend(contact_shape());
            shape.extend([
                ("website", vault_text()),
                ("username", vault_text()),
                (
                    "password",
                    opt(Schema::Str(vec![Check::MaxLen(VAULT_PASSWORD_LIMIT)])),
                ),
                (
                    "twoStepKey",
                    opt(Schema::Str(vec![Check::MaxLen(TWO_STEP_KEY_LIMIT)])),
                ),
                ("nameOnCard", vault_text()),
                ("expMonth", opt(int_range(1.0, 12.0))),
                ("expYear", opt(int_range(2000.0, 2099.0))),
                (
                    "billingContactId",
                    opt(Schema::Nullable(Box::new(identifier()))),
                ),
            ]);
            shape
        }
        "request_vault_item" => {
            let mut shape = vec![
                ("kind", Schema::Enum(&["login", "card", "contact"])),
                ("title", required_string(UI_BLOCK_TITLE)),
                ("label", vault_text()),
            ];
            shape.extend(contact_shape());
            shape.extend([
                ("website", vault_text()),
                ("username", vault_text()),
                ("nameOnCard", vault_text()),
                ("expMonth", opt(int_range(1.0, 12.0))),
                ("expYear", opt(int_range(2000.0, 2099.0))),
            ]);
            shape
        }
        "delete_vault_item" => vec![("id", identifier())],
        "fill_card" => with_tab(
            vec![
                ("cardId", identifier()),
                (
                    "targets",
                    Schema::Obj {
                        shape: vec![
                            ("number", target()),
                            ("securityCode", opt(target())),
                            ("expiry", opt(target())),
                            ("expMonth", opt(target())),
                            ("expYear", opt(target())),
                            ("nameOnCard", opt(target())),
                        ],
                        strict: true,
                        checks: vec![Check::Refine(
                            one_expiry,
                            "Use expiry, or expMonth and expYear, not both.",
                        )],
                    },
                ),
                ("timeoutMs", timeout()),
            ],
            false,
        ),
        "request_takeover" => with_tab(
            vec![("reason", opt(Schema::Enum(&["sign-in-blocked"])))],
            false,
        ),
        "navigate" => with_tab(navigate_fields(), false),
        "click" => with_tab(click_fields(), true),
        "type" => with_tab(type_fields(), true),
        "fill_fields" => with_tab(
            vec![
                ("revision", revision()),
                (
                    "fields",
                    Schema::Arr(
                        Box::new(strict(vec![
                            ("ref", identifier()),
                            (
                                "text",
                                Schema::Str(vec![Check::MaxLen(FILL_FIELDS_MAX_TEXT_BYTES)]),
                            ),
                        ])),
                        vec![
                            Check::MinLen(1),
                            Check::MaxLen(FILL_FIELDS_MAX_FIELDS),
                            Check::Refine(distinct_refs, "Duplicate field refs."),
                            Check::Refine(
                                text_bytes_fit,
                                "Combined field text exceeds 16 KiB UTF-8.",
                            ),
                        ],
                    ),
                ),
                (
                    "timeoutMs",
                    opt(int_range(1.0, FILL_FIELDS_MAX_TIMEOUT_MS as f64)),
                ),
            ],
            false,
        ),
        "press" => with_tab(press_fields(), true),
        "hover" => with_tab(hover_fields(), true),
        "scroll" => with_tab(scroll_fields(), true),
        "select_option" => with_tab(select_option_fields(), true),
        "set_checked" => with_tab(set_checked_fields(), true),
        "drag" => with_tab(
            vec![
                ("source", target()),
                ("target", target()),
                ("timeoutMs", timeout()),
            ],
            true,
        ),
        "upload_files" => {
            let mut shape = with_tab(vec![("target", target()), ("timeoutMs", timeout())], true);
            shape.push((
                "paths",
                Schema::Arr(
                    Box::new(Schema::Str(vec![
                        Check::MinLen(1),
                        Check::MaxLen(PATH_LIMIT),
                    ])),
                    vec![Check::MinLen(1), Check::MaxLen(ATTACHMENTS)],
                ),
            ));
            shape
        }
        "wait_for" => with_tab(wait_for_fields(), false),
        "evaluate" => with_tab(evaluate_fields(), false),
        "set_environment" => with_tab(
            vec![
                (
                    "preset",
                    opt(Schema::Enum(&[
                        "fill", "desktop", "tablet", "mobile", "custom",
                    ])),
                ),
                ("width", opt(int_range(320.0, BROWSER_DIMENSION))),
                ("height", opt(int_range(240.0, BROWSER_DIMENSION))),
                (
                    "deviceScaleFactor",
                    opt(Schema::Num(vec![Check::Gte(0.5), Check::Lte(4.0)])),
                ),
                (
                    "colorScheme",
                    opt(Schema::Enum(&["light", "dark", "system"])),
                ),
                ("reducedMotion", opt(Schema::Bool)),
            ],
            false,
        ),
        "act" => with_tab(
            vec![("revision", revision()), ("action", legacy_action())],
            false,
        ),
        "screenshot" => with_tab(
            vec![("ref", opt(identifier())), ("save", opt(Schema::Bool))],
            false,
        ),
        "run_script" => with_tab(
            vec![
                ("script", required_string(BROWSER_SCRIPT_MAX_CHARS)),
                ("finalSnapshot", opt(Schema::Bool)),
                (
                    "timeoutMs",
                    opt(int_range(1_000.0, BROWSER_SCRIPT_MAX_TIMEOUT_MS)),
                ),
            ],
            false,
        ),
        "handle_dialog" => with_tab(
            vec![("dialogId", identifier()), ("accept", Schema::Bool)],
            false,
        ),
        _ => return None,
    };
    Some(shape)
}

/// `legacyActionSchema`: `{ ...legacyActionFields, type, <override> }` keeps the key order of the fields.
fn legacy_action() -> Schema {
    let option = |kind: &'static str| {
        let reference = if matches!(kind, "click" | "type") {
            tab_id()
        } else {
            opt(identifier())
        };
        let text = if kind == "type" {
            required_string(BROWSER_ACTION_TEXT)
        } else {
            opt(Schema::Str(vec![Check::MaxLen(BROWSER_ACTION_TEXT)]))
        };
        let key = if kind == "key" {
            required_string(32)
        } else {
            opt(Schema::Str(vec![Check::MaxLen(128)]))
        };
        let delta = if kind == "scroll" {
            Schema::Num(Vec::new())
        } else {
            opt(Schema::Num(Vec::new()))
        };
        object(vec![
            ("ref", reference),
            ("text", text),
            ("submit", opt(Schema::Bool)),
            ("key", key),
            ("deltaY", delta),
            ("type", Schema::Literal(kind)),
        ])
    };
    Schema::Union {
        key: "type",
        options: [
            "click", "type", "key", "scroll", "back", "forward", "reload",
        ]
        .into_iter()
        .map(option)
        .collect(),
    }
}

/// `browserStepSchema`.
fn step_schema() -> Schema {
    let step = |action: &'static str, fields: Vec<(&'static str, Schema)>| {
        let mut shape = vec![("action", Schema::Literal(action))];
        shape.extend(fields);
        strict(shape)
    };
    Schema::Union {
        key: "action",
        options: vec![
            step("navigate", navigate_fields()),
            step("click", click_fields()),
            step("type", type_fields()),
            step("press", press_fields()),
            step("hover", hover_fields()),
            step("scroll", scroll_fields()),
            step("select_option", select_option_fields()),
            step("set_checked", set_checked_fields()),
            step("wait_for", wait_for_fields()),
            step("evaluate", evaluate_fields()),
            step("snapshot", Vec::new()),
            step(
                "sleep",
                vec![("ms", int_range(0.0, BROWSER_SCRIPT_MAX_SLEEP_MS as f64))],
            ),
        ],
    }
}

struct Schemas {
    tools: Vec<(&'static str, Schema)>,
    step: Schema,
}

fn schemas() -> &'static Schemas {
    static SCHEMAS: OnceLock<Schemas> = OnceLock::new();
    SCHEMAS.get_or_init(|| Schemas {
        tools: BROWSER_TOOLS
            .iter()
            .filter_map(|tool| Some((*tool, strict(tool_shape(tool)?))))
            .collect(),
        step: step_schema(),
    })
}

/// Whether `tool` is a browser tool.
pub fn is_browser_tool(tool: &str) -> bool {
    BROWSER_TOOLS.contains(&tool)
}

/// `definition.parse(value)` of an already repaired value: the parsed arguments, or the issues.
pub fn safe_parse_args(tool: &str, value: &Js) -> Option<Result<Js, Vec<Issue>>> {
    let schema = &schemas().tools.iter().find(|(name, _)| *name == tool)?.1;
    Some(schema.safe_parse(value))
}

/// `parseBrowserToolArguments(tool, value)` (`parseBrowserToolCall(tool, value).args`): the repaired and parsed
/// arguments, or the message of the error the TypeScript throws.
pub fn parse_browser_tool_args(tool: &str, value: &Js) -> Result<Js, String> {
    if !is_browser_tool(tool) {
        return Err(format!("Unknown browser tool: {tool}"));
    }
    let repaired = super::repair::repair_browser_tool_input(tool, value);
    match safe_parse_args(tool, &repaired) {
        Some(Ok(args)) => Ok(args),
        Some(Err(issues)) => Err(format!(
            "Invalid browser tool arguments: {}",
            prettify(&issues)
        )),
        None => Err(format!("Unknown browser tool: {tool}")),
    }
}

/// [`parse_browser_tool_args`] of JSON arguments (`None` is `undefined`), with JSON arguments out.
pub fn parse_browser_tool_json(tool: &str, value: Option<&Value>) -> Result<Value, String> {
    parse_browser_tool_args(tool, &Js::from_option(value))
        .map(|args| args.to_json().unwrap_or(Value::Null))
}

/// `parseBrowserToolCall(tool, args)` of JSON arguments: `{ tool, args }`, or the message of the error it throws (the
/// `AttentionPorts::parse_browser_tool_call` port of the attention registry).
pub fn parse_browser_tool_call_json(tool: &str, args: &Value) -> Result<Value, String> {
    let args = parse_browser_tool_json(tool, Some(args))?;
    Ok(serde_json::json!({ "tool": tool, "args": args }))
}

/// `repairBrowserToolInput(tool, args).value` of JSON arguments (the `AttentionPorts::repair_browser_tool_input` port).
/// A value that JSON cannot carry (`undefined`) comes out as `null`.
pub fn repair_browser_tool_input_json(tool: &str, args: &Value) -> Value {
    super::repair::repair_browser_tool_input(tool, &Js::from_json(args))
        .to_json()
        .unwrap_or(Value::Null)
}

/// `parseBrowserStep(value)`: a `run_script` step, or the message of the error it throws.
pub fn parse_browser_step(value: &Js) -> Result<Js, String> {
    let repaired = match value {
        Js::Obj(step) => Js::Obj(super::repair::repair_browser_step(step)),
        other => other.clone(),
    };
    schemas()
        .step
        .safe_parse(&repaired)
        .map_err(|issues| format!("Invalid browser step: {}", prettify(&issues)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_paths() {
        assert_eq!(
            dot_path(&[
                Seg::Key("fields".into()),
                Seg::Idx(0),
                Seg::Key("ref".into())
            ]),
            "fields[0].ref"
        );
        assert_eq!(
            dot_path(&[Seg::Key("a-b".into()), Seg::Key("c".into())]),
            "[\"a-b\"].c"
        );
        assert_eq!(dot_path(&[Seg::Key("".into()), Seg::Key("c".into())]), ".c");
    }

    #[test]
    fn every_tool_has_a_schema() {
        assert_eq!(schemas().tools.len(), BROWSER_TOOLS.len());
    }
}
