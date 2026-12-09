//! Read-side validators: ports of `isConversationMessage` (packages/contracts/src/ipc-conversation-messages.ts)
//! and everything it calls (`ipc-queue.ts`, `ipc-conversation-plan.ts`, `ipc-conversation-subagents.ts`,
//! `ipc-conversation-memory-changes.ts`, `ipc-agent-instructions.ts`, `skill-suggestion-events.ts`,
//! `ui-blocks.ts`, `ipc-conversation-trace.ts`), plus `isConversationTurnTrace`.
//!
//! Semantics mirrored from `runtime-values.ts` / `ipc-bounded-values.ts`: lengths are UTF-16 lengths (JS
//! `.length`), `isNumber` accepts any JS number (JSON has no NaN/Infinity, so only a parse of `1e999` differs),
//! "undefined" is a missing key (`null` is a different value), `trim` uses the JS whitespace set.
//!
//! Known differences from TypeScript (all in corrupted/hand-written rows only):
//! * `Date.parse(autoAnswer.at)` accepts the ES ISO format as V8 does (plus a space instead of `T`), but V8's
//!   legacy fallback parser (`"Dec 25, 1995"`, `"2026-1-1"`, `"07/01/2026"`, ...) is not ported: such a string
//!   is rejected here.
//! * Numbers beyond f64 range (`1e999`) and lone surrogate escapes make `serde_json` fail to parse the row,
//!   where `JSON.parse` yields `Infinity` / a lone surrogate.

use crate::emoji_pattern::EMOJI_PATTERN;
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::sync::OnceLock;

type Field<'a> = Option<&'a Value>;

// ---- runtime-values / bounded values

pub fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{A}' | '\u{B}' | '\u{C}' | '\u{D}' | '\u{20}' | '\u{A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}'
            | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

fn record(value: Field<'_>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

fn string(value: Field<'_>) -> Option<&str> {
    value.and_then(Value::as_str)
}

fn boolean(value: Field<'_>) -> bool {
    value.is_some_and(Value::is_boolean)
}

fn number(value: Field<'_>) -> Option<f64> {
    value.and_then(Value::as_f64)
}

fn is_integer(n: f64) -> bool {
    n.is_finite() && n.fract() == 0.0
}

fn bounded(value: Field<'_>, max: usize) -> bool {
    string(value).is_some_and(|s| js_len(s) <= max)
}

fn nullable_bounded(value: Field<'_>, max: usize) -> bool {
    value.is_some_and(Value::is_null) || bounded(value, max)
}

fn identifier(value: Field<'_>) -> bool {
    string(value).is_some_and(|s| !s.is_empty() && js_len(s) <= 128)
}

fn one_of(values: &[&str], value: Field<'_>) -> bool {
    string(value).is_some_and(|s| values.contains(&s))
}

/// `value === undefined || test(value)`.
fn optional(value: Field<'_>, test: impl FnOnce(&Value) -> bool) -> bool {
    value.is_none_or(test)
}

fn optional_bounded(value: Field<'_>, max: usize) -> bool {
    value.is_none() || bounded(value, max)
}

fn optional_boolean(value: Field<'_>) -> bool {
    value.is_none() || boolean(value)
}

fn array(value: Field<'_>, max: usize) -> Option<&Vec<Value>> {
    value.and_then(Value::as_array).filter(|items| items.len() <= max)
}

// ---- attachments (ipc-attachments.ts)

pub fn is_attachment_summary(value: Field<'_>) -> bool {
    let Some(map) = record(value) else { return false };
    identifier(map.get("id"))
        && bounded(map.get("name"), 255)
        && number(map.get("size")).is_some_and(|n| n >= 0.0)
        && one_of(&["image", "file"], map.get("kind"))
        && bounded(map.get("mimeType"), 255)
        && one_of(&["image", "pdf", "text", "none"], map.get("previewKind"))
        && nullable_bounded(map.get("previewUrl"), 2048)
}

// ---- queue deliveries, exchange

const QUEUE_DELIVERY_STATUSES: [&str; 7] = ["queued", "starting", "running", "completed", "failed", "interrupted", "cancelled"];

fn is_position(value: Field<'_>) -> bool {
    value.is_some_and(Value::is_null) || number(value).is_some_and(|n| is_integer(n) && n >= 1.0)
}

fn is_conversation_delivery(value: Field<'_>) -> bool {
    let Some(map) = record(value) else { return false };
    identifier(map.get("id")) && one_of(&QUEUE_DELIVERY_STATUSES, map.get("status")) && is_position(map.get("position"))
}

fn is_exchange(value: Field<'_>) -> bool {
    let Some(map) = record(value) else { return false };
    let recipients = array(map.get("recipientAgentIds"), 32);
    let deliveries = array(map.get("deliveries"), 32);
    one_of(&["incoming", "outgoing"], map.get("direction"))
        && identifier(map.get("messageId"))
        && identifier(map.get("senderAgentId"))
        && recipients.is_some_and(|items| items.iter().all(|item| identifier(Some(item))))
        && (map.get("replyToMessageId").is_some_and(Value::is_null) || identifier(map.get("replyToMessageId")))
        && deliveries.is_some_and(|items| {
            items.iter().all(|delivery| {
                let Some(d) = delivery.as_object() else { return false };
                identifier(d.get("id"))
                    && identifier(d.get("recipientAgentId"))
                    && one_of(&QUEUE_DELIVERY_STATUSES, d.get("status"))
                    && is_position(d.get("position"))
                    && nullable_bounded(d.get("error"), 100_000)
            })
        })
        && optional_boolean(map.get("expectsReply"))
        && (map.get("senderTaskId").is_none() || identifier(map.get("senderTaskId")))
}

// ---- reactions (emoji-regex)

fn emoji_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        regex::RegexBuilder::new(EMOJI_PATTERN)
            .size_limit(64 << 20)
            .build()
            .expect("generated emoji pattern compiles")
    })
}

/// The text as JS sees it: one char per UTF-16 code unit (surrogates shifted to U+10D800..U+10DFFF, the same
/// shift `gen-emoji-pattern.mjs` applies to the pattern), so the pattern keeps its non-`u`-flag semantics.
fn js_code_units(text: &str) -> String {
    text.encode_utf16()
        .map(|unit| {
            let code = if (0xD800..=0xDFFF).contains(&unit) { u32::from(unit) + 0x10_0000 } else { u32::from(unit) };
            char::from_u32(code).unwrap_or('\u{FFFD}')
        })
        .collect()
}

/// `isMessageReaction`: `value.match(emojiRegex())` (global) has exactly one match and it is the whole string.
pub fn is_message_reaction(value: Field<'_>) -> bool {
    let Some(text) = string(value) else { return false };
    let units = js_code_units(text);
    let mut matches = emoji_regex().find_iter(&units);
    matches.next().is_some_and(|first| first.start() == 0 && first.end() == units.len()) && matches.next().is_none()
}

fn is_conversation_reaction(value: &Value) -> bool {
    let Some(map) = value.as_object() else { return false };
    if !is_message_reaction(map.get("emoji")) {
        return false;
    }
    let Some(actor) = record(map.get("actor")) else { return false };
    match actor.get("kind").and_then(Value::as_str) {
        Some("user") => true,
        Some("agent") => string(actor.get("agentId")).is_some_and(|s| !s.is_empty()),
        _ => false,
    }
}

// ---- image / video generation

fn is_aspect_ratio(value: Field<'_>) -> bool {
    one_of(&["square", "portrait", "landscape"], value)
}

fn is_image_generation(value: Field<'_>) -> bool {
    let Some(map) = record(value) else { return false };
    optional(map.get("prompt"), Value::is_string)
        && map.get("resolution").is_some_and(Value::is_string)
        && is_aspect_ratio(map.get("aspectRatio"))
        && optional(map.get("error"), Value::is_string)
}

fn is_video_generation(value: Field<'_>) -> bool {
    let Some(map) = record(value) else { return false };
    optional(map.get("prompt"), Value::is_string)
        && is_aspect_ratio(map.get("aspectRatio"))
        && optional(map.get("durationSeconds"), |v| v.as_f64().is_some_and(|n| n.is_finite() && n > 0.0))
        && optional_bounded(map.get("resolution"), 40)
        && optional(map.get("error"), Value::is_string)
}

// ---- question prompt

fn is_prompt_question(value: &Value) -> bool {
    let Some(map) = value.as_object() else { return false };
    bounded(map.get("id"), 128)
        && bounded(map.get("header"), 120)
        && bounded(map.get("question"), 2_000)
        && optional_bounded(map.get("detail"), 2_000)
        && boolean(map.get("isSecret"))
        && optional_boolean(map.get("multiSelect"))
        && match map.get("options") {
            Some(Value::Null) => true,
            Some(Value::Array(options)) => {
                options.len() <= 5
                    && options.iter().all(|option| {
                        option.as_object().is_some_and(|o| bounded(o.get("label"), 120) && bounded(o.get("description"), 2_000))
                    })
            }
            _ => false,
        }
}

fn is_prompt_resolution(value: &Value) -> bool {
    let Some(map) = value.as_object() else { return false };
    match map.get("status").and_then(Value::as_str) {
        Some("cancelled" | "expired") => return true,
        Some("answered") => {}
        _ => return false,
    }
    let Some(responses) = record(map.get("responses")) else { return false };
    responses.values().all(|response| {
        let Some(r) = response.as_object() else { return false };
        match r.get("status").and_then(Value::as_str) {
            Some("skipped") => true,
            Some("answered") => {
                optional(r.get("answers"), |a| a.as_array().is_some_and(|items| items.iter().all(Value::is_string)))
            }
            _ => false,
        }
    })
}

fn is_question_prompt(value: Field<'_>) -> bool {
    let Some(map) = record(value) else { return false };
    (number(map.get("requestId")).is_some() || identifier(map.get("requestId")))
        && array(map.get("questions"), 32).is_some_and(|items| items.iter().all(is_prompt_question))
        && match map.get("resolution") {
            Some(Value::Null) => true,
            Some(resolution) => is_prompt_resolution(resolution),
            None => false,
        }
}

// ---- plan, subagents, memory changes, instructions change, skill suggestion

fn is_plan(value: Field<'_>) -> bool {
    let Some(map) = record(value) else { return false };
    (map.get("explanation").is_some_and(Value::is_null) || bounded(map.get("explanation"), 2_000))
        && array(map.get("steps"), 100).is_some_and(|steps| {
            steps.iter().all(|step| {
                let Some(s) = step.as_object() else { return false };
                identifier(s.get("id"))
                    && bounded(s.get("text"), 2_000)
                    && optional_bounded(s.get("activeText"), 2_000)
                    && one_of(&["pending", "inProgress", "completed"], s.get("status"))
            })
        })
}

fn is_subagents(value: Field<'_>) -> bool {
    let Some(items) = array(value, 24) else { return false };
    items.iter().all(|item| {
        let Some(map) = item.as_object() else { return false };
        identifier(map.get("id"))
            && bounded(map.get("title"), 300)
            && nullable_bounded(map.get("agentType"), 80)
            && nullable_bounded(map.get("prompt"), 2_000)
            && one_of(&["running", "completed", "failed", "stopped"], map.get("status"))
            && bounded(map.get("startedAt"), 160)
            && nullable_bounded(map.get("endedAt"), 160)
            && array(map.get("steps"), 40).is_some_and(|steps| {
                steps.iter().all(|step| {
                    let Some(s) = step.as_object() else { return false };
                    identifier(s.get("id"))
                        && one_of(&["thinking", "text", "search", "read", "edit", "command", "web", "tool"], s.get("kind"))
                        && bounded(s.get("text"), 500)
                })
            })
            && nullable_bounded(map.get("error"), 500)
            && optional(map.get("background"), |v| v == &Value::Bool(true))
            && (map.get("taskId").is_none() || identifier(map.get("taskId")))
    })
}

fn is_memory_changes(value: Field<'_>) -> bool {
    let Some(items) = array(value, 50) else { return false };
    items.iter().all(|item| {
        let Some(map) = item.as_object() else { return false };
        identifier(map.get("memoryId"))
            && one_of(&["saved", "updated", "forgotten", "notChanged"], map.get("action"))
            && bounded(map.get("text"), 500)
            && optional_bounded(map.get("previousText"), 500)
    })
}

fn is_instructions_change(value: Field<'_>) -> bool {
    let Some(map) = record(value) else { return false };
    bounded(map.get("before"), 32_000) && bounded(map.get("after"), 32_000)
}

fn is_skill_suggestion(value: Field<'_>) -> bool {
    let Some(map) = record(value) else { return false };
    bounded(map.get("name"), 200) && string(map.get("name")).is_some_and(|name| !js_trim(name).is_empty())
}

// ---- trace

fn is_count(value: &Value) -> bool {
    value.as_f64().is_some_and(|n| is_integer(n) && n.abs() <= 9_007_199_254_740_991.0 && n >= 0.0)
}

fn is_trace_step(value: &Value) -> bool {
    let Some(map) = value.as_object() else { return false };
    identifier(map.get("id"))
        && one_of(&["reasoning", "tool", "message"], map.get("kind"))
        && optional_bounded(map.get("text"), 500)
        && optional_bounded(map.get("command"), 500)
        && optional_bounded(map.get("error"), 500)
        && optional(map.get("recipientAgentIds"), |v| {
            v.as_array().is_some_and(|items| items.len() <= 32 && items.iter().all(|item| identifier(Some(item))))
        })
        && bounded(map.get("startedAt"), 160)
        && nullable_bounded(map.get("endedAt"), 160)
        && optional(map.get("failed"), |v| v == &Value::Bool(true))
        && optional_bounded(map.get("activity"), 32)
        && optional(map.get("targets"), |v| {
            v.as_array().is_some_and(|items| items.len() <= 16 && items.iter().all(|item| bounded(Some(item), 500)))
        })
}

/// `isConversationTurnTrace`.
pub fn is_conversation_turn_trace(value: Field<'_>) -> bool {
    let Some(map) = record(value) else { return false };
    bounded(map.get("startedAt"), 160)
        && nullable_bounded(map.get("endedAt"), 160)
        && array(map.get("steps"), 500).is_some_and(|steps| steps.iter().all(is_trace_step))
        && optional(map.get("tokens"), is_count)
        && optional(map.get("cachedInput"), is_count)
        && optional(map.get("costUsd"), |v| v.is_null() || v.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0))
}

// ---- ui blocks (ui-blocks.ts)

const UI_BLOCK_JSON: usize = 64_000;
const UI_RESPONSE_JSON: usize = 16_000;
const LABEL: usize = 120;
const TEXT: usize = 2_000;
const FIELD_VALUE: usize = 8_000;
const TIMESTAMP: usize = 160;

/// JS `Number.prototype.toString` for finite numbers (only its length matters here).
fn js_number_text(n: f64) -> String {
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
        if k == 1 { format!("{digits}e{sign_e}{}", e.abs()) } else { format!("{}.{}e{sign_e}{}", &digits[..1], &digits[1..], e.abs()) }
    };
    format!("{sign}{body}")
}

/// `JSON.stringify(value).length` (UTF-16 units).
fn json_length(value: &Value) -> usize {
    match value {
        Value::Null => 4,
        Value::Bool(true) => 4,
        Value::Bool(false) => 5,
        Value::Number(n) => n.as_f64().map_or(4, |f| if f.is_finite() { js_number_text(f).len() } else { 4 }),
        Value::String(s) => js_len(&serde_json::to_string(s).unwrap_or_default()),
        Value::Array(items) => 2 + items.iter().map(json_length).sum::<usize>() + items.len().saturating_sub(1),
        Value::Object(map) => {
            2 + map.iter().map(|(k, v)| js_len(&serde_json::to_string(k).unwrap_or_default()) + 1 + json_length(v)).sum::<usize>()
                + map.len().saturating_sub(1)
        }
    }
}

fn ui_id_text(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
        && !text.starts_with('_')
        && !matches!(text, "botId" | "recipientBotId" | "recipientBotIds" | "senderBotId")
}

fn read_id(value: Field<'_>) -> Option<&str> {
    string(value).filter(|s| ui_id_text(s))
}

fn read_string(value: Field<'_>, max: usize, non_blank: bool) -> Option<&str> {
    string(value).filter(|s| js_len(s) <= max && (!non_blank || !js_trim(s).is_empty()))
}

fn read_optional_string(value: Field<'_>, max: usize) -> bool {
    value.is_none() || read_string(value, max, true).is_some()
}

fn read_number_in(value: Field<'_>, min: f64, max: f64, integer: bool) -> bool {
    number(value).is_some_and(|n| n.is_finite() && n >= min && n <= max && (!integer || is_integer(n)))
}

fn read_array(value: Field<'_>, max: usize, min: usize) -> Option<&Vec<Value>> {
    value.and_then(Value::as_array).filter(|items| items.len() >= min && items.len() <= max)
}

fn unique<'a>(values: impl IntoIterator<Item = &'a str>) -> bool {
    let mut seen = HashSet::new();
    values.into_iter().all(|v| seen.insert(v.to_string()))
}

fn unique_lower<'a>(values: impl IntoIterator<Item = &'a str>) -> bool {
    let mut seen = HashSet::new();
    values.into_iter().all(|v| seen.insert(js_trim(v).to_lowercase()))
}

/// What the response/state readers need to know about a validated spec.
#[derive(Default)]
struct Spec {
    kind: &'static str,
    action_ids: Vec<String>,
    confirm_selects: Vec<(String, Vec<String>)>,
    option_ids: Vec<String>,
    multiple: bool,
    form: Vec<FormField>,
}

struct FormField {
    id: String,
    kind: &'static str,
    options: Vec<String>,
    required: bool,
    secret: bool,
}

fn read_string_options(value: Field<'_>, max: usize) -> Option<Vec<String>> {
    let items = read_array(value, max, 1)?;
    let options: Option<Vec<&str>> = items.iter().map(|o| read_string(Some(o), LABEL, true)).collect();
    let options = options?;
    unique_lower(options.iter().copied()).then(|| options.into_iter().map(String::from).collect())
}

fn read_options<'a>(value: Field<'a>, max: usize) -> Option<Vec<&'a Map<String, Value>>> {
    let items = read_array(value, max, 1)?;
    let mut out = Vec::new();
    let mut ids = Vec::new();
    let mut labels = Vec::new();
    for item in items {
        let map = item.as_object()?;
        ids.push(read_id(map.get("id"))?);
        labels.push(read_string(map.get("label"), LABEL, true)?);
        out.push(map);
    }
    (unique(ids) && unique_lower(labels)).then_some(out)
}

fn read_confirm(map: &Map<String, Value>) -> Option<Spec> {
    read_string(map.get("title"), 200, true)?;
    let actions = read_array(map.get("actions"), 4, 1)?;
    let mut ids = Vec::new();
    let mut labels = Vec::new();
    for action in actions {
        let a = action.as_object()?;
        ids.push(read_id(a.get("id"))?);
        labels.push(read_string(a.get("label"), LABEL, true)?);
        if !(a.get("style").is_none() || one_of(&["primary", "secondary", "ghost", "danger"], a.get("style")))
            || !optional_boolean(a.get("confirm"))
        {
            return None;
        }
    }
    if !unique(ids.iter().copied()) {
        return None;
    }
    if !optional_boolean(map.get("danger")) {
        return None;
    }
    if map.get("confirmHold").is_some() && !read_number_in(map.get("confirmHold"), 400.0, 3_000.0, true) {
        return None;
    }
    let mut selects = Vec::new();
    if map.get("fields").is_some() {
        for field in read_array(map.get("fields"), 8, 0)? {
            let f = field.as_object()?;
            read_string(f.get("label"), LABEL, true)?;
            if f.get("select").is_some() {
                let select = read_id(f.get("select"))?;
                if select == "action" {
                    return None;
                }
                selects.push((select.to_string(), read_string_options(f.get("options"), 50)?));
            } else {
                read_string(f.get("value"), TEXT, false)?;
            }
        }
        if !unique(selects.iter().map(|(id, _)| id.as_str())) {
            return None;
        }
    }
    if !read_optional_string(map.get("preview"), 8_000) || !unique_lower(labels) {
        return None;
    }
    Some(Spec {
        kind: "confirm",
        action_ids: ids.into_iter().map(String::from).collect(),
        confirm_selects: selects,
        ..Spec::default()
    })
}

fn read_quick_replies(map: &Map<String, Value>) -> Option<Spec> {
    let options = read_options(map.get("options"), 8)?;
    if !read_optional_string(map.get("title"), 200) || !optional_boolean(map.get("allowText")) {
        return None;
    }
    let option_ids = options.iter().filter_map(|o| string(o.get("id")).map(String::from)).collect();
    Some(Spec { kind: "quick_replies", option_ids, ..Spec::default() })
}

fn read_choice(map: &Map<String, Value>) -> Option<Spec> {
    let options = read_options(map.get("options"), 20)?;
    let mut selected = 0;
    for option in &options {
        if !read_optional_string(option.get("meta"), 60) || !optional_boolean(option.get("selected")) {
            return None;
        }
        if option.get("selected") == Some(&Value::Bool(true)) {
            selected += 1;
        }
    }
    read_string(map.get("title"), 200, true)?;
    if !optional_boolean(map.get("multiple")) {
        return None;
    }
    let multiple = map.get("multiple") == Some(&Value::Bool(true));
    if !(multiple || selected <= 1) || !read_optional_string(map.get("submit"), LABEL) {
        return None;
    }
    let option_ids = options.iter().filter_map(|o| string(o.get("id")).map(String::from)).collect();
    Some(Spec { kind: "choice", option_ids, multiple, ..Spec::default() })
}

/// `isUiDate`: `YYYY-MM-DD` that survives a `Date` round trip.
fn is_ui_date(value: Field<'_>) -> bool {
    let Some(text) = string(value) else { return false };
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u32> {
        let slice = &bytes[range];
        slice.iter().all(u8::is_ascii_digit).then(|| slice.iter().fold(0, |acc, d| acc * 10 + u32::from(d - b'0')))
    };
    let (Some(year), Some(month), Some(day)) = (digits(0..4), digits(5..7), digits(8..10)) else { return false };
    day >= 1 && day <= days_in_month(i64::from(year), month)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(leap),
        _ => 0,
    }
}

fn read_form_field(value: &Value) -> Option<FormField> {
    let map = value.as_object()?;
    let id = read_id(map.get("id"))?.to_string();
    let kind = ["text", "textarea", "select", "segmented", "date"].into_iter().find(|k| string(map.get("kind")) == Some(k))?;
    if !optional_boolean(map.get("required")) {
        return None;
    }
    let required = map.get("required") == Some(&Value::Bool(true));
    let mut field = FormField { id, kind, options: Vec::new(), required, secret: false };
    match kind {
        "select" | "segmented" => {
            field.options = read_string_options(map.get("options"), if kind == "select" { 50 } else { 6 })?;
            if !read_optional_string(map.get("label"), LABEL) {
                return None;
            }
            if let Some(v) = map.get("value")
                && !v.as_str().is_some_and(|s| field.options.iter().any(|o| o == s))
            {
                return None;
            }
        }
        "date" => {
            read_string(map.get("label"), LABEL, true)?;
            if map.get("value").is_some() && !is_ui_date(map.get("value")) {
                return None;
            }
        }
        _ => {
            read_string(map.get("label"), LABEL, true)?;
            if !read_optional_string(map.get("placeholder"), LABEL) {
                return None;
            }
            if map.get("value").is_some() {
                read_string(map.get("value"), FIELD_VALUE, false)?;
            }
            if !optional_boolean(map.get("secret")) {
                return None;
            }
            if map.get("secret") == Some(&Value::Bool(true)) {
                if !(kind == "text" && map.get("value").is_none()) {
                    return None;
                }
                field.secret = true;
            }
        }
    }
    Some(field)
}

fn read_form(map: &Map<String, Value>) -> Option<Spec> {
    let fields: Option<Vec<FormField>> = read_array(map.get("fields"), 20, 1)?.iter().map(read_form_field).collect();
    let fields = fields?;
    if !unique(fields.iter().map(|f| f.id.as_str())) {
        return None;
    }
    read_string(map.get("title"), 200, true)?;
    if !read_optional_string(map.get("submit"), LABEL) {
        return None;
    }
    Some(Spec { kind: "form", form: fields, ..Spec::default() })
}

fn read_spec(value: Field<'_>) -> Option<Spec> {
    if json_length(value?) > UI_BLOCK_JSON {
        return None;
    }
    let map = record(value)?;
    match string(map.get("type"))? {
        "confirm" => read_confirm(map),
        "quick_replies" => read_quick_replies(map),
        "choice" => read_choice(map),
        "form" => read_form(map),
        _ => None,
    }
}

/// `readValues`: a record with at most `max` entries whose keys are block ids.
fn read_values(value: Field<'_>, max: usize) -> Option<&Map<String, Value>> {
    let map = record(value)?;
    (map.len() <= max && map.keys().all(|k| ui_id_text(k))).then_some(map)
}

fn read_response_values(spec: &Spec, map: &Map<String, Value>, action_id: &str) -> Option<()> {
    if action_id == "_text" {
        return map.get("values").is_none().then_some(());
    }
    match spec.kind {
        "confirm" => {
            if map.get("values").is_none() {
                return Some(());
            }
            let raw = read_values(map.get("values"), spec.confirm_selects.len())?;
            for (key, entry) in raw {
                let (_, options) = spec.confirm_selects.iter().find(|(id, _)| id == key)?;
                if !entry.as_str().is_some_and(|s| options.iter().any(|o| o == s)) {
                    return None;
                }
            }
            Some(())
        }
        "choice" => {
            let raw = read_values(map.get("values"), 1)?;
            let chosen = read_array(raw.get("selected"), if spec.multiple { spec.option_ids.len() } else { 1 }, 1)?;
            let ids: Option<Vec<&str>> = chosen
                .iter()
                .map(|id| id.as_str().filter(|s| spec.option_ids.iter().any(|o| o == s)))
                .collect();
            unique(ids?).then_some(())
        }
        "form" => {
            let empty = Map::new();
            let raw = if map.get("values").is_none() { &empty } else { read_values(map.get("values"), spec.form.len())? };
            if !raw.keys().all(|key| spec.form.iter().any(|f| &f.id == key)) {
                return None;
            }
            for field in &spec.form {
                // Stored responses never carry secret values (`stored && secret` ignores whatever is there).
                let entry = if field.secret { None } else { raw.get(&field.id) };
                if entry.is_none() || entry == Some(&Value::String(String::new())) {
                    if field.required && !field.secret {
                        return None;
                    }
                    continue;
                }
                match field.kind {
                    "select" | "segmented" => {
                        if !entry.and_then(Value::as_str).is_some_and(|s| field.options.iter().any(|o| o == s)) {
                            return None;
                        }
                    }
                    "date" => {
                        if !is_ui_date(entry) {
                            return None;
                        }
                    }
                    _ => {
                        read_string(entry, FIELD_VALUE, false)?;
                    }
                }
            }
            Some(())
        }
        _ => map.get("values").is_none().then_some(()),
    }
}

fn read_response(spec: &Spec, value: Field<'_>) -> Option<()> {
    if json_length(value?) > UI_RESPONSE_JSON {
        return None;
    }
    let map = record(value)?;
    let action_id = string(map.get("actionId"))?;
    if action_id != "_text" {
        let known = match spec.kind {
            "quick_replies" => spec.option_ids.iter().any(|id| id == action_id),
            "choice" | "form" => action_id == "submit",
            _ => spec.action_ids.iter().any(|id| id == action_id),
        };
        if !known {
            return None;
        }
    }
    read_response_values(spec, map, action_id)?;
    if action_id == "_text" {
        read_string(map.get("text"), FIELD_VALUE, true)?;
    } else if map.get("text").is_some() {
        return None;
    }
    Some(())
}

/// V8 `Date.parse` finiteness for the ES ISO format (`YYYY[-MM[-DD]][THH:mm[:ss[.sss]][Z|+HH:mm]]`). The legacy
/// fallback parser of V8 is not ported (documented at the top of this file).
fn iso_date_parses(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut at = 0;
    let digits = |at: &mut usize, count: usize| -> Option<i64> {
        let slice = bytes.get(*at..*at + count)?;
        if !slice.iter().all(u8::is_ascii_digit) {
            return None;
        }
        *at += count;
        Some(slice.iter().fold(0, |acc, d| acc * 10 + i64::from(d - b'0')))
    };
    let expect = |at: &mut usize, byte: u8| -> bool {
        if bytes.get(*at) == Some(&byte) {
            *at += 1;
            true
        } else {
            false
        }
    };
    let year = match bytes.first() {
        Some(b'+' | b'-') => {
            let negative = bytes[0] == b'-';
            at = 1;
            let Some(y) = digits(&mut at, 6) else { return false };
            if negative && y == 0 {
                return false;
            }
            if negative { -y } else { y }
        }
        _ => {
            let Some(y) = digits(&mut at, 4) else { return false };
            y
        }
    };
    let (mut month, mut day) = (1, 1);
    if expect(&mut at, b'-') {
        let Some(m) = digits(&mut at, 2) else { return false };
        month = m;
        if expect(&mut at, b'-') {
            let Some(d) = digits(&mut at, 2) else { return false };
            day = d;
        }
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return false;
    }
    let (mut hour, mut minute, mut second, mut millis, mut offset) = (0, 0, 0, 0, 0);
    if at < bytes.len() && matches!(bytes[at], b'T' | b't' | b' ') {
        at += 1;
        let (Some(h), true) = (digits(&mut at, 2), expect(&mut at, b':')) else { return false };
        let Some(m) = digits(&mut at, 2) else { return false };
        hour = h;
        minute = m;
        if expect(&mut at, b':') {
            let Some(s) = digits(&mut at, 2) else { return false };
            second = s;
            if expect(&mut at, b'.') {
                let start = at;
                while at < bytes.len() && bytes[at].is_ascii_digit() {
                    at += 1;
                }
                if at == start {
                    return false;
                }
                let mut fraction = bytes[start..at.min(start + 3)].iter().fold(0, |acc, d| acc * 10 + i64::from(d - b'0'));
                for _ in (at - start).min(3)..3 {
                    fraction *= 10;
                }
                millis = fraction;
            }
        }
        if hour > 24 || minute > 59 || second > 59 || (hour == 24 && (minute, second, millis) != (0, 0, 0)) {
            return false;
        }
        if at < bytes.len() {
            if matches!(bytes[at], b'Z' | b'z') {
                at += 1;
            } else if matches!(bytes[at], b'+' | b'-') {
                let sign = if bytes[at] == b'-' { -1 } else { 1 };
                at += 1;
                let Some(h) = digits(&mut at, 2) else { return false };
                expect(&mut at, b':');
                let Some(m) = digits(&mut at, 2) else { return false };
                if h > 23 || m > 59 {
                    return false;
                }
                offset = sign * (h * 60 + m);
            }
        }
    } else if at < bytes.len() && matches!(bytes[at], b'Z' | b'z') {
        at += 1;
    }
    if at != bytes.len() {
        return false;
    }
    // Time-value range check (|t| <= 8.64e15 ms).
    let (y, m) = if month <= 2 { (year - 1, month + 9) } else { (year, month - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let ms = (((days * 24 + hour) * 60 + minute - offset) * 60 + second) * 1000 + millis;
    ms.abs() <= 8_640_000_000_000_000
}

fn read_state(spec: &Spec, value: Field<'_>) -> Option<()> {
    let map = record(value)?;
    if !one_of(&["pending", "answered", "expired", "closed"], map.get("status")) {
        return None;
    }
    if map.get("response").is_some() {
        read_response(spec, map.get("response"))?;
    }
    if map.get("status").and_then(Value::as_str) == Some("answered") && map.get("response").is_none() {
        return None;
    }
    if map.get("respondedBy").is_some() {
        let sender = record(map.get("respondedBy"))?;
        if !identifier(sender.get("id")) || !bounded(sender.get("name"), 120) {
            return None;
        }
    }
    if !read_optional_string(map.get("respondedAt"), TIMESTAMP) || !read_optional_string(map.get("outcome"), 300) {
        return None;
    }
    if map.get("autoAnswer").is_some() {
        let auto = record(map.get("autoAnswer"))?;
        let action_id = read_id(auto.get("actionId"))?;
        if !spec.action_ids.iter().any(|id| id == action_id) {
            return None;
        }
        let at = read_string(auto.get("at"), TIMESTAMP, true)?;
        if !iso_date_parses(at) || !optional_boolean(auto.get("done")) {
            return None;
        }
    }
    Some(())
}

fn read_vault(spec: &Spec, value: Field<'_>) -> Option<()> {
    let map = record(value)?;
    if spec.kind != "form" || !one_of(&["login", "card", "contact"], map.get("kind")) {
        return None;
    }
    if map.get("saved").is_none() {
        return Some(());
    }
    let saved = record(map.get("saved"))?;
    if !identifier(saved.get("id")) {
        return None;
    }
    read_string(saved.get("name"), 512, false)?;
    if saved.get("brand").is_some() && !one_of(&["visa", "mastercard", "amex", "discover"], saved.get("brand")) {
        return None;
    }
    if let Some(last4) = saved.get("last4")
        && !last4.as_str().is_some_and(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(())
}

/// `isConversationUiBlock`.
pub fn is_conversation_ui_block(value: Field<'_>) -> bool {
    let check = || -> Option<()> {
        let map = record(value)?;
        if number(map.get("version")) != Some(1.0) {
            return None;
        }
        let spec = read_spec(map.get("spec"))?;
        read_id(map.get("blockId"))?;
        read_state(&spec, map.get("state"))?;
        if map.get("vault").is_some() {
            read_vault(&spec, map.get("vault"))?;
        }
        Some(())
    };
    check().is_some()
}

// ---- the message

/// `isConversationMessage`.
pub fn is_conversation_message(value: &Value) -> bool {
    let Some(map) = value.as_object() else { return false };
    identifier(map.get("id"))
        && map.get("text").is_some_and(Value::is_string)
        && bounded(map.get("createdAt"), 160)
        && one_of(&["user", "assistant", "agent", "system"], map.get("author"))
        && one_of(&["streaming", "completed", "failed", "interrupted"], map.get("status"))
        && (map.get("turnId").is_none() || identifier(map.get("turnId")))
        && optional_bounded(map.get("itemType"), 128)
        && (map.get("source").is_none() || one_of(&["user", "assistant", "agent", "system", "routine"], map.get("source")))
        && (map.get("senderAgentId").is_none() || identifier(map.get("senderAgentId")))
        && (map.get("senderMember").is_none()
            || record(map.get("senderMember")).is_some_and(|m| identifier(m.get("id")) && bounded(m.get("name"), 120)))
        && (map.get("replyToMessageId").is_none_or(Value::is_null) || identifier(map.get("replyToMessageId")))
        && optional(map.get("attachments"), |v| {
            v.as_array().is_some_and(|items| items.len() <= 10 && items.iter().all(|item| is_attachment_summary(Some(item))))
        })
        && (map.get("voiceRecording").is_none() || is_attachment_summary(map.get("voiceRecording")))
        && (map.get("delivery").is_none() || is_conversation_delivery(map.get("delivery")))
        && optional(map.get("steered"), |v| v == &Value::Bool(true))
        && (map.get("exchange").is_none() || is_exchange(map.get("exchange")))
        && (map.get("reaction").is_none_or(Value::is_null) || is_message_reaction(map.get("reaction")))
        && optional(map.get("reactions"), |v| {
            v.as_array().is_some_and(|items| items.len() <= 100 && items.iter().all(is_conversation_reaction))
        })
        && (map.get("routine").is_none()
            || record(map.get("routine")).is_some_and(|r| {
                identifier(r.get("routineId"))
                    && identifier(r.get("runId"))
                    && bounded(r.get("name"), 80)
                    && bounded(r.get("scheduledFor"), 160)
            }))
        && (map.get("imageGeneration").is_none() || is_image_generation(map.get("imageGeneration")))
        && (map.get("videoGeneration").is_none() || is_video_generation(map.get("videoGeneration")))
        && (map.get("questionPrompt").is_none() || is_question_prompt(map.get("questionPrompt")))
        && (map.get("plan").is_none() || is_plan(map.get("plan")))
        && (map.get("subagents").is_none() || is_subagents(map.get("subagents")))
        && (map.get("memoryChanges").is_none() || is_memory_changes(map.get("memoryChanges")))
        && (map.get("instructionsChange").is_none() || is_instructions_change(map.get("instructionsChange")))
        && (map.get("skillSuggestion").is_none() || is_skill_suggestion(map.get("skillSuggestion")))
        && (map.get("uiBlock").is_none() || is_conversation_ui_block(map.get("uiBlock")))
        && (map.get("trace").is_none() || is_conversation_turn_trace(map.get("trace")))
}
