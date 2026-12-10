//! Port of `src/backend/agent/line-diff.ts` and `turn-step-details.ts`: the input, output and file diffs shown for one
//! trace step, over JSON thread items. Lengths and slices are in UTF-16 units like the TypeScript. Replayed against the
//! real TS (`tests/step_details.rs`). Limits come from `TURN_STEP_DETAIL_LIMITS` in the contracts package.

use crate::js_text::{js_trim, js_trim_end, utf16_len};
use crate::redaction::Redactor;
use crate::step_labels::{is_record, str_of};
use serde_json::{Map, Value, json};

const CONTEXT_LINES: usize = 3;
const TABLE_CELL_LIMIT: usize = 1_000_000;
const WINDOW_FACTOR: usize = 4;
const LIMIT_INPUT: usize = 2_000;
const LIMIT_OUTPUT: usize = 8_000;
const LIMIT_DIFF: usize = 16_000;
const LIMIT_DIFF_FILES: usize = 8;
const LIMIT_PATH: usize = 500;
const LIMIT_TURN_BYTES: usize = 512_000;
const INPUT_KEY: &str = "detailInput";
const RESULT_KEY: &str = "detailResult";
const CONTENT_KEY: &str = "detailContent";
const PATH_KEYS: [&str; 6] = ["file_path", "filePath", "path", "target_file", "notebook_path", "filename"];
const OLD_KEYS: [&str; 5] = ["old_string", "oldString", "old_str", "oldText", "old_text"];
const NEW_KEYS: [&str; 5] = ["new_string", "newString", "new_str", "newText", "new_text"];
const CONTENT_KEYS: [&str; 4] = ["content", "file_text", "contents", "new_content"];
const RESULT_KEYS: [&str; 9] = ["error", "aggregatedOutput", "stderr", "message", "output", "text", "content", "contentItems", "result"];

// ---- line-diff.ts ----

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Same,
    Del,
    Add,
}

struct Op<'a> {
    kind: Kind,
    line: &'a str,
}

fn split_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return vec![];
    }
    let mut lines: Vec<String> = text.replace("\r\n", "\n").split('\n').map(str::to_string).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

fn common_subsequence<'a>(before: &'a [String], after: &'a [String]) -> Vec<Op<'a>> {
    let (rows, columns) = (before.len(), after.len());
    if rows * columns > TABLE_CELL_LIMIT {
        return before.iter().map(|l| Op { kind: Kind::Del, line: l }).chain(after.iter().map(|l| Op { kind: Kind::Add, line: l })).collect();
    }
    let width = columns + 1;
    let mut lengths = vec![0u32; (rows + 1) * width];
    for row in (0..rows).rev() {
        for column in (0..columns).rev() {
            lengths[row * width + column] = if before[row] == after[column] {
                lengths[(row + 1) * width + column + 1] + 1
            } else {
                lengths[(row + 1) * width + column].max(lengths[row * width + column + 1])
            };
        }
    }
    let mut ops = vec![];
    let (mut row, mut column) = (0, 0);
    while row < rows && column < columns {
        if before[row] == after[column] {
            ops.push(Op { kind: Kind::Same, line: &before[row] });
            row += 1;
            column += 1;
        } else if lengths[(row + 1) * width + column] >= lengths[row * width + column + 1] {
            ops.push(Op { kind: Kind::Del, line: &before[row] });
            row += 1;
        } else {
            ops.push(Op { kind: Kind::Add, line: &after[column] });
            column += 1;
        }
    }
    for l in &before[row..] {
        ops.push(Op { kind: Kind::Del, line: l });
    }
    for l in &after[column..] {
        ops.push(Op { kind: Kind::Add, line: l });
    }
    ops
}

fn operations_of<'a>(before: &'a [String], after: &'a [String]) -> Vec<Op<'a>> {
    let mut start = 0;
    while start < before.len() && start < after.len() && before[start] == after[start] {
        start += 1;
    }
    let (mut before_end, mut after_end) = (before.len(), after.len());
    while before_end > start && after_end > start && before[before_end - 1] == after[after_end - 1] {
        before_end -= 1;
        after_end -= 1;
    }
    let mut ops: Vec<Op> = before[..start].iter().map(|l| Op { kind: Kind::Same, line: l }).collect();
    ops.extend(common_subsequence(&before[start..before_end], &after[start..after_end]));
    ops.extend(before[before_end..].iter().map(|l| Op { kind: Kind::Same, line: l }));
    ops
}

fn mark(kind: Kind) -> char {
    match kind {
        Kind::Same => ' ',
        Kind::Del => '-',
        Kind::Add => '+',
    }
}

pub fn line_diff(before: &str, after: &str) -> String {
    let (b, a) = (split_lines(before), split_lines(after));
    let ops = operations_of(&b, &a);
    let changed: Vec<usize> = ops.iter().enumerate().filter(|(_, o)| o.kind != Kind::Same).map(|(i, _)| i).collect();
    if changed.is_empty() {
        return String::new();
    }
    let mut lines: Vec<String> = vec![];
    let mut shown_through: i64 = -1;
    for index in changed {
        let from = (index as i64 - CONTEXT_LINES as i64).max(shown_through + 1);
        if shown_through >= 0 && from > shown_through + 1 {
            lines.push("@@".to_string());
        }
        for cursor in from..=index as i64 {
            let o = &ops[cursor as usize];
            lines.push(format!("{}{}", mark(o.kind), o.line));
        }
        shown_through = shown_through.max(index as i64);
        let until = (index + CONTEXT_LINES).min(ops.len() - 1);
        #[allow(clippy::needless_range_loop)]
        for cursor in index + 1..=until {
            if ops[cursor].kind != Kind::Same {
                break;
            }
            lines.push(format!(" {}", ops[cursor].line));
            shown_through = cursor as i64;
        }
    }
    lines.join("\n")
}

pub fn added_lines(text: &str) -> String {
    split_lines(text).iter().map(|l| format!("+{l}")).collect::<Vec<_>>().join("\n")
}

// ---- turn-step-details.ts ----

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

struct Capped {
    text: String,
    truncated: bool,
}

fn is_high(u: u16) -> bool {
    (0xD800..=0xDBFF).contains(&u)
}

fn is_low(u: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&u)
}

fn cap_head(text: &str, limit: usize, redact: &Redactor, keep_indent: bool) -> Capped {
    let all = units(text);
    let cut = all.len() > limit * WINDOW_FACTOR;
    let mut window: &[u16] = if cut { &all[..limit * WINDOW_FACTOR] } else { &all };
    // a window cut in the middle of a pair ends in a lone surrogate, which the final slice would not keep
    if cut && window.last().is_some_and(|u| is_high(*u)) {
        window = &window[..window.len() - 1];
    }
    let redacted = redact.redact_text(&String::from_utf16_lossy(window));
    let clean = if keep_indent { js_trim_end(&redacted) } else { js_trim(&redacted) };
    let clean_units = units(clean);
    if clean_units.len() <= limit && !cut {
        return Capped { text: clean.to_string(), truncated: false };
    }
    let mut head = &clean_units[..clean_units.len().min(limit)];
    if head.last().is_some_and(|u| is_high(*u)) {
        head = &head[..head.len() - 1];
    }
    Capped { text: String::from_utf16_lossy(head), truncated: true }
}

fn cap_tail(text: &str, limit: usize, redact: &Redactor) -> Capped {
    let all = units(text);
    let cut = all.len() > limit * WINDOW_FACTOR;
    let mut window: &[u16] = if cut { &all[all.len() - limit * WINDOW_FACTOR..] } else { &all };
    if cut && window.first().is_some_and(|u| is_low(*u)) {
        window = &window[1..];
    }
    let redacted = redact.redact_text(&String::from_utf16_lossy(window));
    let clean = js_trim(&redacted);
    let clean_units = units(clean);
    if clean_units.len() <= limit && !cut {
        return Capped { text: clean.to_string(), truncated: false };
    }
    let mut tail = &clean_units[clean_units.len().saturating_sub(limit)..];
    if tail.first().is_some_and(|u| is_low(*u)) {
        tail = &tail[1..];
    }
    Capped { text: String::from_utf16_lossy(tail), truncated: true }
}

fn get_string<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    str_of(v, key)
}

fn get_array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn get_record<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|r| is_record(r))
}

fn first_string<'a>(record: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| get_string(record, k))
}

enum Input {
    Record(Value),
    Text(String),
}

/// `JSON.stringify(value, null, 2)` for JSON data.
fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn tool_input(value: Option<&Value>) -> Option<Input> {
    match value? {
        v if is_record(v) => Some(Input::Record(v.clone())),
        Value::Array(a) => (!a.is_empty()).then(|| Input::Text(pretty(&Value::Array(a.clone())))),
        Value::String(s) => {
            let text = js_trim(s);
            if !text.starts_with('{') {
                return (!text.is_empty()).then(|| Input::Text(text.to_string()));
            }
            match serde_json::from_str::<Value>(text) {
                Ok(d) if is_record(&d) => Some(Input::Record(d)),
                _ => Some(Input::Text(text.to_string())),
            }
        }
        _ => None,
    }
}

fn raw_input(item: &Value) -> Option<Input> {
    tool_input(item.get(INPUT_KEY)).or_else(|| tool_input(item.get("arguments")))
}

fn truthy(s: Option<&str>) -> Option<&str> {
    s.filter(|t| !t.is_empty())
}

fn input_text(item: &Value, input: &Option<Input>, diffed: bool) -> Option<String> {
    if let Some(c) = truthy(get_string(item, "command")) {
        return Some(c.to_string());
    }
    match input {
        Some(Input::Text(t)) => Some(t.clone()),
        Some(Input::Record(r)) => {
            let shown: Map<String, Value> = r
                .as_object()?
                .iter()
                .filter(|(k, _)| !diffed || !(OLD_KEYS.contains(&k.as_str()) || NEW_KEYS.contains(&k.as_str()) || CONTENT_KEYS.contains(&k.as_str()) || k.as_str() == "edits"))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            (!shown.is_empty()).then(|| pretty(&Value::Object(shown)))
        }
        None => ["query", "pattern", "url", "path"].iter().find_map(|k| get_string(item, k)).map(str::to_string),
    }
}

fn edit_pairs(input: &Value) -> Vec<(String, String)> {
    let mut edits: Vec<&Value> = vec![input];
    edits.extend(get_array(input, "edits").iter().filter(|e| is_record(e)));
    edits
        .into_iter()
        .filter_map(|edit| {
            let (before, after) = (first_string(edit, &OLD_KEYS), first_string(edit, &NEW_KEYS));
            (before.is_some() || after.is_some()).then(|| (before.unwrap_or("").to_string(), after.unwrap_or("").to_string()))
        })
        .collect()
}

/// JS `Number(value) || 0` printed like a JS number (integers and plain decimals).
fn js_number_or_zero(v: Option<&Value>) -> String {
    let n = match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::Bool(true)) => 1.0,
        Some(Value::String(s)) => string_number(s),
        Some(Value::Array(a)) if a.is_empty() => 0.0,
        Some(Value::Array(a)) if a.len() == 1 => match &a[0] {
            Value::Number(n) => n.as_f64().unwrap_or(0.0),
            Value::String(s) => string_number(s),
            Value::Bool(true) => 1.0,
            _ => 0.0,
        },
        _ => 0.0,
    };
    if !n.is_finite() || n == 0.0 {
        return if n.is_infinite() { if n > 0.0 { "Infinity".into() } else { "-Infinity".into() } } else { "0".into() };
    }
    if n.fract() == 0.0 && n.abs() < 1e21 { format!("{n:.0}") } else { format!("{n}") }
}

fn string_number(s: &str) -> f64 {
    let t = js_trim(s);
    if t.is_empty() {
        return 0.0;
    }
    let radix = |p: &str, r: u32| t.get(..2).filter(|h| h.eq_ignore_ascii_case(p)).map(|_| u64::from_str_radix(&t[2..], r).map_or(f64::NAN, |v| v as f64));
    if let Some(v) = radix("0x", 16).or_else(|| radix("0o", 8)).or_else(|| radix("0b", 2)) {
        return v;
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    if t.chars().any(|c| !(c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))) {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

fn patch_diff(result: Option<&Value>) -> Option<String> {
    let result = result?;
    let mut lines: Vec<String> = vec![];
    for hunk in get_array(result, "structuredPatch").iter().filter(|h| is_record(h)) {
        let body: Vec<&str> = get_array(hunk, "lines").iter().filter_map(Value::as_str).collect();
        if body.is_empty() {
            continue;
        }
        lines.push(format!(
            "@@ -{},{} +{},{} @@",
            js_number_or_zero(hunk.get("oldStart")),
            js_number_or_zero(hunk.get("oldLines")),
            js_number_or_zero(hunk.get("newStart")),
            js_number_or_zero(hunk.get("newLines"))
        ));
        lines.extend(body.into_iter().map(str::to_string));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn content_diffs(item: &Value) -> Vec<(String, String)> {
    get_array(item, CONTENT_KEY)
        .iter()
        .filter(|e| is_record(e) && e.get("type").and_then(Value::as_str) == Some("diff"))
        .filter_map(|entry| {
            let path = get_string(entry, "path").unwrap_or("").to_string();
            let after = get_string(entry, "newText").unwrap_or("");
            let diff = match get_string(entry, "oldText") {
                None => added_lines(after),
                Some(before) => line_diff(before, after),
            };
            (!diff.is_empty()).then_some((path, diff))
        })
        .collect()
}

fn raw_diffs(item: &Value, input: &Option<Input>, file_paths: &[Value]) -> Vec<(String, String)> {
    let changes: Vec<(String, String)> = get_array(item, "changes")
        .iter()
        .filter_map(|c| truthy(get_string(c, "diff")).map(|d| (get_string(c, "path").unwrap_or("").to_string(), d.to_string())))
        .collect();
    if !changes.is_empty() {
        return changes;
    }
    let fallback = file_paths.iter().find_map(Value::as_str).unwrap_or("");
    let result = item.get(RESULT_KEY);
    if let Some(patch) = patch_diff(result) {
        let path = result.and_then(|r| get_string(r, "filePath")).unwrap_or(fallback);
        return vec![(path.to_string(), patch)];
    }
    let content = content_diffs(item);
    if !content.is_empty() {
        return content;
    }
    let Some(Input::Record(input)) = input else { return vec![] };
    let path = if fallback.is_empty() { first_string(input, &PATH_KEYS).unwrap_or("").to_string() } else { fallback.to_string() };
    let pairs = edit_pairs(input);
    if !pairs.is_empty() {
        let diff = pairs.iter().map(|(b, a)| line_diff(b, a)).filter(|d| !d.is_empty()).collect::<Vec<_>>().join("\n@@\n");
        return if diff.is_empty() { vec![] } else { vec![(path, diff)] };
    }
    match truthy(first_string(input, &CONTENT_KEYS)) {
        Some(written) => vec![(path, added_lines(written))],
        None => vec![],
    }
}

fn result_text(value: &Value, depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    match value {
        Value::String(s) => Some(js_trim(s).to_string()).filter(|t| !t.is_empty()),
        Value::Array(a) => {
            let parts: Vec<String> = a.iter().filter_map(|e| result_text(e, depth + 1)).collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        v if is_record(v) => RESULT_KEYS.iter().find_map(|k| v.get(*k).and_then(|x| result_text(x, depth + 1))),
        _ => None,
    }
}

fn output_text(item: &Value) -> Option<String> {
    if let Some(found) = result_text(item, 0) {
        return Some(found);
    }
    get_record(item, "result").filter(|r| r.as_object().is_some_and(|o| !o.is_empty())).map(pretty)
}

pub fn step_input_parts(item: &Value, activity: &str, file_paths: &[Value], redact: &Redactor) -> Value {
    let input = raw_input(item);
    let diffs: Vec<Value> = if activity == "editing" {
        raw_diffs(item, &input, file_paths)
            .into_iter()
            .take(LIMIT_DIFF_FILES)
            .map(|(path, diff)| {
                let capped = cap_head(&diff, LIMIT_DIFF, redact, true);
                let redacted = redact.redact_text(&path);
                let u = units(&redacted);
                let mut entry = Map::new();
                entry.insert("path".into(), json!(String::from_utf16_lossy(&u[..u.len().min(LIMIT_PATH)])));
                entry.insert("diff".into(), json!(capped.text));
                if capped.truncated {
                    entry.insert("truncated".into(), json!(true));
                }
                Value::Object(entry)
            })
            .filter(|e| e["diff"] != json!(""))
            .collect()
    } else {
        vec![]
    };
    let text = input_text(item, &input, !diffs.is_empty());
    let capped = text.filter(|t| !t.is_empty()).map(|t| cap_head(&t, LIMIT_INPUT, redact, false));
    let mut out = Map::new();
    if let Some(c) = &capped {
        if !c.text.is_empty() {
            out.insert("input".into(), json!(c.text));
        }
        if c.truncated {
            out.insert("inputTruncated".into(), json!(true));
        }
    }
    if !diffs.is_empty() {
        out.insert("diffs".into(), Value::Array(diffs));
    }
    Value::Object(out)
}

fn truthy_str(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub fn step_detail(step_id: &str, item: &Value, activity: &str, started: Option<&Value>, file_paths: &[Value], redact: &Redactor) -> Value {
    let completed = step_input_parts(item, activity, file_paths, redact);
    let started = started.filter(|s| is_record(s));
    let started_get = |k: &str| started.and_then(|s| s.get(k));
    let input_v = completed.get("input").or_else(|| started_get("input"));
    let input = truthy_str(input_v);
    let input_truncated = if completed.get("input").is_some() { completed.get("inputTruncated") } else { started_get("inputTruncated") };
    let diffs_v = completed.get("diffs").or_else(|| started_get("diffs"));
    let diffs = diffs_v.and_then(Value::as_array).filter(|d| !d.is_empty());
    let output = output_text(item).map(|t| if activity == "running" { cap_tail(&t, LIMIT_OUTPUT, redact) } else { cap_head(&t, LIMIT_OUTPUT, redact, false) });
    let output_has_text = output.as_ref().is_some_and(|o| !o.text.is_empty());
    if input.is_none() && !output_has_text && diffs.is_none() {
        return Value::Null;
    }
    let mut out = Map::new();
    out.insert("stepId".into(), json!(step_id));
    if let Some(i) = input {
        out.insert("input".into(), json!(i));
    }
    if input_truncated.is_some_and(is_truthy) {
        out.insert("inputTruncated".into(), json!(true));
    }
    if let Some(o) = output.as_ref().filter(|o| !o.text.is_empty()) {
        out.insert("output".into(), json!(o.text));
    }
    if output.as_ref().is_some_and(|o| o.truncated) {
        out.insert("outputTruncated".into(), json!(true));
    }
    if let Some(d) = diffs {
        out.insert("diffs".into(), Value::Array(d.clone()));
    }
    Value::Object(out)
}

fn is_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn len_of(v: Option<&Value>) -> usize {
    v.and_then(Value::as_str).map_or(0, utf16_len)
}

pub fn step_detail_bytes(detail: &Value) -> usize {
    len_of(detail.get("input")) + len_of(detail.get("output")) + get_array(detail, "diffs").iter().map(|d| len_of(d.get("path")) + len_of(d.get("diff"))).sum::<usize>()
}

pub fn within_turn_budget(detail: &Value, used_bytes: usize) -> Value {
    if used_bytes + step_detail_bytes(detail) <= LIMIT_TURN_BYTES {
        return detail.clone();
    }
    let mut out = Map::new();
    out.insert("stepId".into(), detail.get("stepId").cloned().unwrap_or(Value::Null));
    if let Some(i) = truthy_str(detail.get("input")) {
        out.insert("input".into(), json!(i));
    }
    if detail.get("inputTruncated").is_some_and(is_truthy) {
        out.insert("inputTruncated".into(), json!(true));
    }
    if truthy_str(detail.get("output")).is_some() {
        out.insert("outputTruncated".into(), json!(true));
    }
    let diffs = get_array(detail, "diffs");
    if !diffs.is_empty() {
        out.insert("diffs".into(), Value::Array(diffs.iter().map(|d| json!({ "path": d.get("path").cloned().unwrap_or(Value::Null), "diff": "", "truncated": true })).collect()));
    }
    Value::Object(out)
}

pub fn call(redactor: &Redactor, name: &str, p: &Value) -> Option<Result<Value, crate::service::ServiceError>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("");
    let null = Value::Null;
    let item = p.get("item").unwrap_or(&null);
    let paths = p.get("filePaths").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    Some(Ok(match name {
        "lineDiff" => json!(line_diff(s("before"), s("after"))),
        "addedLines" => json!(added_lines(s("text"))),
        "stepInputParts" => step_input_parts(item, s("activity"), paths, redactor),
        "stepDetail" => step_detail(s("stepId"), item, s("activity"), p.get("started"), paths, redactor),
        "stepDetailBytes" => json!(step_detail_bytes(p.get("detail").unwrap_or(&null))),
        "withinTurnBudget" => within_turn_budget(p.get("detail").unwrap_or(&null), p.get("usedBytes").and_then(Value::as_u64).unwrap_or(0) as usize),
        _ => return None,
    }))
}
