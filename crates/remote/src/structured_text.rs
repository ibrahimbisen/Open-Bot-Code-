//! Port of `src/main/cua-driver-structured-text.ts`: the tap copies `structuredContent` of a driver answer into a text item for
//! clients that show only text, adds the reason of a failed call, and turns a refusal into a normal error result.
//! Output is byte-equal to the TS `JSON.stringify` (see `jsjson`). Lengths are UTF-16 units, as in JS.

use crate::jsjson::{self, js_number, utf16_len};
use serde_json::{Map, Value, json};

const STRUCTURED_TEXT_LABEL: &str = "structuredContent as JSON, copied by CodeBot for clients that show only text:";
const MAX_STRUCTURED_TEXT_CHARS: usize = 65_536;
const ELEMENT_ADDRESS_NOTE: &str = "To act on an element, send this pid, window_id and snapshot_id with the element_index that the tree in the result text shows.";
const REPEATED_TEXT_MIN_CHARS: usize = 256;
const BINARY_TEXT_MIN_CHARS: usize = 1_024;

/// `rewriteCallAnswer`: the new answer line (without the newline), or `None` to keep the original.
pub fn rewrite_call_answer(parsed: &Map<String, Value>) -> Option<String> {
    match parsed.get("ok") {
        Some(Value::Bool(false)) => return refusal_with_message(parsed),
        Some(Value::Bool(true)) => {}
        _ => return None,
    }
    let result = parsed.get("result").cloned().unwrap_or(Value::Null);
    let copied = with_structured_text(&result);
    let copied_value = copied.clone().map(Value::Object);
    let reasoned = with_error_reason(copied_value.as_ref().unwrap_or(&result)).or(copied);
    let result = reasoned?;
    let mut out = parsed.clone();
    out.insert("result".into(), Value::Object(result));
    Some(jsjson::stringify(&Value::Object(out)))
}

fn text_items(content: &[Value]) -> Vec<String> {
    content
        .iter()
        .filter_map(|item| match item {
            Value::Object(o) if o.get("type") == Some(&Value::String("text".into())) => o.get("text").and_then(Value::as_str).map(str::to_string),
            _ => None,
        })
        .collect()
}

fn with_error_reason(result: &Value) -> Option<Map<String, Value>> {
    let result = result.as_object()?;
    if result.get("isError") != Some(&Value::Bool(true)) {
        return None;
    }
    let content = result.get("content")?.as_array()?;
    let structured = match result.get("structuredContent") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(o)) => o.clone(),
        Some(_) => return None,
    };
    if structured.contains_key("message") {
        return None;
    }
    let message = text_items(content).into_iter().filter(|t| !t.is_empty() && !t.starts_with(STRUCTURED_TEXT_LABEL)).collect::<Vec<_>>().join("\n");
    if message.is_empty() {
        return None;
    }
    let marked = ["code", "refusal", "status"].iter().any(|k| structured.contains_key(*k));
    let mut merged = structured;
    if !marked {
        merged.insert("code".into(), json!("tool_invocation_failed"));
    }
    merged.insert("message".into(), Value::String(message));
    let mut out = result.clone();
    out.insert("structuredContent".into(), Value::Object(merged));
    Some(out)
}

fn refusal_with_message(answer: &Map<String, Value>) -> Option<String> {
    let error = answer.get("error")?.as_str().filter(|e| !e.is_empty())?;
    let exit_code = match answer.get("exit_code") {
        Some(Value::Number(n)) => n.as_f64().filter(|f| f.is_finite()).map_or(Value::from(1), jsjson::num_value),
        _ => Value::from(1),
    };
    Some(jsjson::stringify(&json!({
        "ok": true,
        "result": {
            "content": [{ "type": "text", "text": error }],
            "isError": true,
            "structuredContent": { "exit_code": exit_code, "code": "tool_invocation_failed", "message": error }
        }
    })))
}

fn with_structured_text(result: &Value) -> Option<Map<String, Value>> {
    let result = result.as_object()?;
    let content = result.get("content")?.as_array()?;
    let structured = result.get("structuredContent")?.as_object()?;
    let texts = text_items(content);
    if texts.iter().any(|t| t.starts_with(STRUCTURED_TEXT_LABEL)) {
        return None;
    }
    let copy = compact_copy(structured, &texts);
    if copy.is_empty() {
        return None;
    }
    let mut items = content.clone();
    items.push(json!({ "type": "text", "text": structured_text(&copy) }));
    let mut out = result.clone();
    out.insert("content".into(), Value::Array(items));
    Some(out)
}

fn compact_copy(structured: &Map<String, Value>, texts: &[String]) -> Map<String, Value> {
    let elements = structured.get("elements").and_then(Value::as_array);
    let has_elements = elements.is_some();
    let mut out = Map::new();
    for (key, value) in jsjson::ordered_entries(structured) {
        if has_elements && (key == "elements" || key == "_note") {
            continue;
        }
        let kept = if is_repeated_text(value, texts) { json!("[the same text is in the result text above]") } else { value.clone() };
        out.insert(key.clone(), kept);
    }
    if let Some(elements) = elements.filter(|e| !e.is_empty()) {
        for (key, value) in element_address(elements, structured.get("snapshot_id")) {
            out.insert(key, value);
        }
    }
    out
}

fn element_address(elements: &[Value], snapshot_id: Option<&Value>) -> Map<String, Value> {
    let mut out = Map::new();
    if matches!(snapshot_id, Some(Value::String(_))) {
        out.insert("element_address".into(), json!(ELEMENT_ADDRESS_NOTE));
        return out;
    }
    let mut tokens = Map::new();
    for element in elements {
        let Some(element) = element.as_object() else { continue };
        if let (Some(Value::Number(index)), Some(Value::String(token))) = (element.get("element_index"), element.get("element_token")) {
            let key = index.as_f64().map_or_else(|| index.to_string(), js_number);
            tokens.insert(key, Value::String(token.clone()));
        }
    }
    if !tokens.is_empty() {
        out.insert("element_tokens".into(), Value::Object(tokens));
    }
    out
}

fn is_repeated_text(value: &Value, texts: &[String]) -> bool {
    match value {
        Value::String(s) => utf16_len(s) >= REPEATED_TEXT_MIN_CHARS && texts.iter().any(|t| t.contains(s.as_str())),
        _ => false,
    }
}

fn is_base64_text(value: &str) -> bool {
    let trimmed = value.trim_end_matches('=');
    let padding = value.len() - trimmed.len();
    padding <= 2 && !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

fn is_binary_text(value: &str) -> bool {
    if utf16_len(value) < BINARY_TEXT_MIN_CHARS {
        return false;
    }
    if value.starts_with("data:") && value.contains(";base64,") {
        return true;
    }
    // `value.replace(/\r?\n/gu, "")`
    is_base64_text(&value.replace("\r\n", "").replace('\n', ""))
}

fn readable_text(value: &str) -> String {
    if is_binary_text(value) { format!("[{} characters of base64 data]", utf16_len(value)) } else { value.to_string() }
}

fn structured_text(copy: &Map<String, Value>) -> String {
    let json = jsjson::stringify_with(&Value::Object(copy.clone()), &readable_text);
    let units: Vec<u16> = json.encode_utf16().collect();
    if units.len() <= MAX_STRUCTURED_TEXT_CHARS {
        return format!("{STRUCTURED_TEXT_LABEL}\n{json}");
    }
    let last_kept = units[MAX_STRUCTURED_TEXT_CHARS - 1];
    let end = if (0xd800..=0xdbff).contains(&last_kept) { MAX_STRUCTURED_TEXT_CHARS - 1 } else { MAX_STRUCTURED_TEXT_CHARS };
    let kept = String::from_utf16_lossy(&units[..end]);
    format!(
        "{STRUCTURED_TEXT_LABEL}\n{kept}\n[CodeBot cut this copy at {MAX_STRUCTURED_TEXT_CHARS} of {} characters. Ask the tool for less: get_window_state takes query and max_elements.]",
        units.len()
    )
}
