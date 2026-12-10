//! The response decoders that the thread lifecycle gives `client.request` (`src/backend/protocol.ts`):
//! `decodeRecordResponse`, `decodeThreadResponse` and `decodeTurnResponse`, with the error texts of the TS code. A decode
//! error is a failure of the request, like in TS (the client fails the request with it).
use super::ctx::{Res, failure};
use serde_json::{Map, Value, json};

fn invalid(what: &str) -> crate::turn_lifecycle::TurnError {
    failure("Error", &format!("Invalid {what}."), &[])
}

/// `decodeRecord(value, label)`.
fn record<'a>(value: &'a Value, label: &str) -> Res<&'a Map<String, Value>> {
    value.as_object().ok_or_else(|| invalid(label))
}

/// `requiredString(record, field)`.
fn required_string<'a>(record: &'a Map<String, Value>, field: &str) -> Res<&'a str> {
    record.get(field).and_then(Value::as_str).ok_or_else(|| invalid(field))
}

/// `optionalString(record, key)`: `None` for `undefined`, `Some(Null)` for `null`.
fn optional_string<'a>(record: &'a Map<String, Value>, key: &str) -> Res<Option<&'a Value>> {
    match record.get(key) {
        None => Ok(None),
        Some(v) if v.is_null() || v.is_string() => Ok(Some(v)),
        Some(_) => Err(invalid(key)),
    }
}

fn present(v: Option<&Value>) -> Option<&Value> {
    v.filter(|v| !v.is_null())
}

/// `decodeRecordResponse(value)`.
pub fn decode_record_response(value: Value) -> Res<Value> {
    record(&value, "response")?;
    Ok(value)
}

/// `decodeThreadResponse(value)`: `{thread: {id, turns?}}`.
pub fn decode_thread_response(value: &Value) -> Res<Value> {
    let response = record(value, "thread response")?;
    Ok(json!({ "thread": decode_thread_record(response.get("thread").unwrap_or(&Value::Null))? }))
}

/// `decodeTurnResponse(value)`: `{turn: {id, status?}}`.
pub fn decode_turn_response(value: &Value) -> Res<Value> {
    let response = record(value, "turn response")?;
    let turn = record(response.get("turn").unwrap_or(&Value::Null), "turn")?;
    let status = optional_string(turn, "status")?;
    let mut out = Map::new();
    out.insert("id".into(), json!(required_string(turn, "id")?));
    if let Some(status) = present(status) {
        out.insert("status".into(), status.clone());
    }
    Ok(json!({ "turn": Value::Object(out) }))
}

fn decode_thread_record(value: &Value) -> Res<Value> {
    let thread = record(value, "thread")?;
    let turns = match thread.get("turns").and_then(Value::as_array) {
        Some(list) => Some(list.iter().map(decode_turn_record).collect::<Res<Vec<_>>>()?),
        None => None,
    };
    let mut out = Map::new();
    out.insert("id".into(), json!(required_string(thread, "id")?));
    if let Some(turns) = turns {
        out.insert("turns".into(), Value::Array(turns));
    }
    Ok(Value::Object(out))
}

fn decode_turn_record(value: &Value) -> Res<Value> {
    let turn = record(value, "thread turn")?;
    let items = match turn.get("items").and_then(Value::as_array) {
        Some(list) => Some(list.iter().map(decode_thread_item).collect::<Res<Vec<_>>>()?),
        None => None,
    };
    let status = optional_string(turn, "status")?;
    let mut out = Map::new();
    out.insert("id".into(), json!(required_string(turn, "id")?));
    if let Some(status) = present(status) {
        out.insert("status".into(), status.clone());
    }
    if let Some(items) = items {
        out.insert("items".into(), Value::Array(items));
    }
    Ok(Value::Object(out))
}

/// `reasoningText(item)`.
fn reasoning_text(item: &Map<String, Value>) -> String {
    let strings = |key: &str| -> Vec<&str> { item.get(key).and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).collect()).unwrap_or_default() };
    let summary = strings("summary");
    if summary.is_empty() { strings("content").join("\n\n") } else { summary.join("\n\n") }
}

/// `decodeThreadItem(value)`.
fn decode_thread_item(value: &Value) -> Res<Value> {
    let item = record(value, "thread item")?;
    let kind = required_string(item, "type")?;
    let mut out = Map::new();
    out.insert("type".into(), json!(kind));
    let id = optional_string(item, "id")?;
    let client_id = optional_string(item, "clientId")?;
    let text = optional_string(item, "text")?;
    let status = optional_string(item, "status")?;
    let name = optional_string(item, "name")?;
    let tool_kind = optional_string(item, "toolKind")?;
    if let Some(id) = present(id) {
        out.insert("id".into(), id.clone());
    }
    if let Some(client_id) = client_id {
        out.insert("clientId".into(), client_id.clone());
    }
    for (key, field) in [("text", text), ("status", status), ("name", name), ("toolKind", tool_kind)] {
        if let Some(field) = present(field) {
            out.insert(key.into(), field.clone());
        }
    }
    for key in ["arguments", "result"] {
        if let Some(v) = item.get(key) {
            out.insert(key.into(), v.clone());
        }
    }
    if let Some(phase) = present(optional_string(item, "phase")?) {
        out.insert("phase".into(), phase.clone());
    }
    if let Some(content) = item.get("content").filter(|_| kind != "reasoning") {
        out.insert("content".into(), decode_thread_content(content)?);
    }
    if kind == "reasoning" {
        out.insert("type".into(), json!("agentMessage"));
        out.insert("phase".into(), json!("commentary"));
        out.insert("text".into(), json!(reasoning_text(item)));
    }
    Ok(Value::Object(out))
}

/// `decodeThreadContent(value)`.
fn decode_thread_content(value: &Value) -> Res<Value> {
    let list = value.as_array().ok_or_else(|| invalid("thread item content"))?;
    let mut out = Vec::with_capacity(list.len());
    for entry in list {
        let entry = record(entry, "thread item content")?;
        let text = optional_string(entry, "text")?;
        let mut one = Map::new();
        one.insert("type".into(), json!(required_string(entry, "type")?));
        if let Some(text) = present(text) {
            one.insert("text".into(), text.clone());
        }
        out.push(Value::Object(one));
    }
    Ok(Value::Array(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread_lifecycle::ctx::error_of;

    fn message(result: Res<Value>) -> Value {
        error_of(&result.unwrap_err())["message"].clone()
    }

    #[test]
    fn thread_responses() {
        assert_eq!(decode_thread_response(&json!({ "thread": { "id": "t1", "name": "x" } })).unwrap(), json!({ "thread": { "id": "t1" } }));
        assert_eq!(message(decode_thread_response(&json!([]))), "Invalid thread response.");
        assert_eq!(message(decode_thread_response(&json!({ "thread": 1 }))), "Invalid thread.");
        assert_eq!(message(decode_thread_response(&json!({ "thread": { "id": 2 } }))), "Invalid id.");
        // the turns decode before the id is checked
        assert_eq!(message(decode_thread_response(&json!({ "thread": { "turns": [{ "id": "u", "items": [{ "type": "x", "text": 3 }] }] } }))), "Invalid text.");
        assert_eq!(
            decode_thread_response(&json!({ "thread": { "id": "t", "turns": [{ "id": "u", "status": null, "items": [{ "type": "reasoning", "summary": ["a", "b"], "content": [1] }] }] } })).unwrap(),
            json!({ "thread": { "id": "t", "turns": [{ "id": "u", "items": [{ "type": "agentMessage", "phase": "commentary", "text": "a\n\nb" }] }] } })
        );
    }

    #[test]
    fn turn_responses() {
        assert_eq!(decode_turn_response(&json!({ "turn": { "id": "u", "status": "inProgress", "x": 1 } })).unwrap(), json!({ "turn": { "id": "u", "status": "inProgress" } }));
        assert_eq!(message(decode_turn_response(&json!({ "turn": null }))), "Invalid turn.");
        assert_eq!(message(decode_turn_response(&json!({ "turn": { "id": "u", "status": 1 } }))), "Invalid status.");
    }
}
