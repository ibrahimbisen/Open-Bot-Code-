//! Small codecs that the host peer and the client transport use:
//!
//! - the remote desktop signal (`packages/contracts/src/team-protocol/remote-stream-v1.ts`),
//! - `browserViewStreamSessionId` (`browser-view-v1.ts`), `contentDispositionFileName`, `sendableCloseCode`,
//! - the block extensions that copy fields the protocol encoders drop (`ui-block-auto-answer-v1.ts`,
//!   `ui-block-vault-v1.ts`, `ui-block-location-v1.ts`, `skill-learning-v1.ts`, `prompt-detail-v1.ts`).
use codebot_contracts::ui_blocks::normalize_conversation_ui_block;
use serde_json::{Map, Value, json};

use crate::js;

// ------------------------------------------------------------------------------------------- remote desktop signal

const SIGNAL_MAGIC: [u8; 4] = [0x4f, 0x42, 0x44, 0x31];
pub const REMOTE_DESKTOP_MAX_SIGNAL_BYTES: usize = 1024 * 1024;

/// `RemoteDesktopSignalControl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopControl {
    Open { stream_id: String, path: String },
    Opened { stream_id: String },
    Text { stream_id: String, data: String },
    Close { stream_id: String, code: Option<i64>, reason: Option<String> },
    Error { stream_id: String, message: String },
}

fn is_stream_identifier(value: &str) -> bool {
    (1..=64).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// `encodeRemoteDesktopSignalControl(message)` (`JSON.stringify` in the order the TS callers build the objects).
pub fn encode_desktop_control(message: &DesktopControl) -> String {
    let value = match message {
        DesktopControl::Open { stream_id, path } => json!({ "type": "open", "streamId": stream_id, "path": path }),
        DesktopControl::Opened { stream_id } => json!({ "type": "opened", "streamId": stream_id }),
        DesktopControl::Text { stream_id, data } => json!({ "type": "text", "streamId": stream_id, "data": data }),
        DesktopControl::Close { stream_id, code, reason } => {
            let mut map = Map::new();
            map.insert("type".into(), json!("close"));
            map.insert("streamId".into(), json!(stream_id));
            if let Some(code) = code {
                map.insert("code".into(), json!(code));
            }
            if let Some(reason) = reason {
                map.insert("reason".into(), json!(reason));
            }
            Value::Object(map)
        }
        DesktopControl::Error { stream_id, message } => {
            json!({ "type": "error", "streamId": stream_id, "message": message })
        }
    };
    js::stringify(&value)
}

/// `decodeRemoteDesktopSignalControl(value)`.
pub fn decode_desktop_control(value: &str) -> Result<DesktopControl, String> {
    let invalid = || "Invalid remote desktop signal message.".to_string();
    let message: Value = serde_json::from_str(value).map_err(|error| error.to_string())?;
    let record = message.as_object().ok_or_else(invalid)?;
    let kind = record.get("type").and_then(Value::as_str).ok_or_else(invalid)?;
    let stream_id =
        record.get("streamId").and_then(Value::as_str).filter(|id| is_stream_identifier(id)).ok_or_else(invalid)?;
    let stream_id = stream_id.to_string();
    let text = |key: &str| record.get(key).and_then(Value::as_str);
    match kind {
        "open" => match text("path") {
            Some(path) if js::utf16_len(path) <= 2_048 => {
                return Ok(DesktopControl::Open { stream_id, path: path.to_string() });
            }
            _ => {}
        },
        "opened" => return Ok(DesktopControl::Opened { stream_id }),
        "text" => match text("data") {
            Some(data) if js::utf16_len(data) <= 1024 * 1024 => {
                return Ok(DesktopControl::Text { stream_id, data: data.to_string() });
            }
            _ => {}
        },
        "close" => {
            let code = record
                .get("code")
                .and_then(Value::as_f64)
                .filter(|code| code.is_finite() && code.fract() == 0.0)
                .map(|code| code as i64);
            let reason = text("reason").map(|reason| js::slice_utf16(reason, 0, 123));
            return Ok(DesktopControl::Close { stream_id, code, reason });
        }
        "error" => {
            if let Some(message) = text("message") {
                return Ok(DesktopControl::Error { stream_id, message: js::slice_utf16(message, 0, 512) });
            }
        }
        _ => {}
    }
    Err(invalid())
}

/// `encodeRemoteDesktopSignalBinary(streamId, data)`.
pub fn encode_desktop_binary(stream_id: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    if !is_stream_identifier(stream_id) {
        return Err("Invalid remote desktop stream ID.".into());
    }
    if data.len() > REMOTE_DESKTOP_MAX_SIGNAL_BYTES {
        return Err("The remote desktop binary signal is too large.".into());
    }
    let mut result = Vec::with_capacity(SIGNAL_MAGIC.len() + 1 + stream_id.len() + data.len());
    result.extend_from_slice(&SIGNAL_MAGIC);
    result.push(stream_id.len() as u8);
    result.extend_from_slice(stream_id.as_bytes());
    result.extend_from_slice(data);
    Ok(result)
}

/// `decodeRemoteDesktopSignalBinary(data)`: the stream id and the bytes.
pub fn decode_desktop_binary(bytes: &[u8]) -> Result<(String, Vec<u8>), String> {
    let invalid = || "Invalid remote desktop binary signal.".to_string();
    if bytes.len() > SIGNAL_MAGIC.len() + 1 + 64 + REMOTE_DESKTOP_MAX_SIGNAL_BYTES
        || bytes.len() < SIGNAL_MAGIC.len() + 2
        || bytes[..4] != SIGNAL_MAGIC
    {
        return Err(invalid());
    }
    let id_length = bytes[SIGNAL_MAGIC.len()] as usize;
    let data_offset = SIGNAL_MAGIC.len() + 1 + id_length;
    if id_length == 0 || data_offset > bytes.len() {
        return Err(invalid());
    }
    let stream_id = String::from_utf8_lossy(&bytes[SIGNAL_MAGIC.len() + 1..data_offset]).into_owned();
    if !is_stream_identifier(&stream_id) {
        return Err("Invalid remote desktop stream ID.".into());
    }
    Ok((stream_id, bytes[data_offset..].to_vec()))
}

/// `browserViewStreamSessionId(pathname)` for a path that is already a URL path name.
pub fn browser_view_stream_session_id(pathname: &str) -> Option<String> {
    let rest = pathname.strip_prefix("/v1/browser/view/sessions/")?;
    let id = rest.strip_suffix("/stream")?;
    is_stream_identifier(id).then(|| id.to_string())
}

/// The remote screen stream path `/v1/remote-screen/sessions/<id>/stream` (`[A-Za-z0-9-]+`).
pub fn is_remote_screen_stream(pathname: &str) -> bool {
    pathname
        .strip_prefix("/v1/remote-screen/sessions/")
        .and_then(|rest| rest.strip_suffix("/stream"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
}

/// `sendableCloseCode(code)`.
pub fn sendable_close_code(code: Option<i64>) -> u16 {
    match code {
        None | Some(1005) => 1000,
        Some(code)
            if ((1000..=1014).contains(&code) && code != 1004 && code != 1005 && code != 1006)
                || (3000..=4999).contains(&code) =>
        {
            code as u16
        }
        Some(_) => 1011,
    }
}

/// `decodeURIComponent(text)`; `None` where it throws.
pub fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let pair = bytes.get(index + 1..index + 3)?;
            let high = (pair[0] as char).to_digit(16)?;
            let low = (pair[1] as char).to_digit(16)?;
            out.push((high * 16 + low) as u8);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `contentDispositionFileName(disposition, fallback)`.
pub fn content_disposition_file_name(disposition: Option<&str>, fallback: &str) -> String {
    const MARK: &str = "filename*=utf-8''";
    let Some(disposition) = disposition else { return fallback.to_string() };
    let lower = disposition.to_ascii_lowercase();
    let mut start = 0;
    while let Some(found) = lower[start..].find(MARK) {
        let value_start = start + found + MARK.len();
        let value = &disposition[value_start..];
        let end = value.find(';').unwrap_or(value.len());
        if end > 0 {
            return decode_uri_component(&value[..end]).unwrap_or_else(|| fallback.to_string());
        }
        start = value_start;
    }
    fallback.to_string()
}

// ------------------------------------------------------------------------------------------------ block extensions

pub const TEAM_UI_BLOCK_AUTO_ANSWER_CAPABILITY: &str = "ui-block-auto-answer-v1";
pub const TEAM_UI_BLOCK_VAULT_CAPABILITY: &str = "ui-block-vault-v1";
pub const TEAM_UI_BLOCK_LOCATION_CAPABILITY: &str = "ui-block-location-v1";
pub const SKILL_LEARNING_CAPABILITY: &str = "skill-learning-v1";
pub const TEAM_PROMPT_DETAIL_CAPABILITY: &str = "prompt-detail-v1";

const MAXIMUM_DEPTH: usize = 12;

fn block_key(message_id: &str, block_id: &str) -> String {
    format!("{message_id}\n{block_id}")
}

/// A `Map` in insertion order where a repeated key keeps its first place (`Map.set`).
fn set<T>(into: &mut Vec<(String, T)>, key: String, value: T) {
    match into.iter_mut().find(|(known, _)| *known == key) {
        Some(entry) => entry.1 = value,
        None => into.push((key, value)),
    }
}

fn get<'a, T>(from: &'a [(String, T)], key: &str) -> Option<&'a T> {
    from.iter().find(|(known, _)| known == key).map(|(_, value)| value)
}

/// The `collect` of the ui block extensions: `read` picks what to copy from a normalized block.
fn collect_blocks(value: &Value, read: &dyn Fn(&Value) -> Option<Value>, into: &mut Vec<(String, Value)>, depth: usize) {
    if depth > MAXIMUM_DEPTH {
        return;
    }
    match value {
        Value::Array(items) => items.iter().for_each(|item| collect_blocks(item, read, into, depth + 1)),
        Value::Object(record) => {
            if let Some(id) = record.get("id").and_then(Value::as_str)
                && let Some(block) = record.get("uiBlock")
                && let Some(normalized) = normalize_conversation_ui_block(block)
                && let Some(found) = read(&normalized)
                && let Some(block_id) = normalized.get("blockId").and_then(Value::as_str)
            {
                set(into, block_key(id, block_id), found);
            }
            record.values().for_each(|item| collect_blocks(item, read, into, depth + 1));
        }
        _ => {}
    }
}

/// The `apply` of the ui block extensions: `write` puts the copied value into the block.
fn apply_blocks(
    value: &mut Value,
    found: &[(String, Value)],
    write: &dyn Fn(&mut Map<String, Value>, &Value),
    depth: usize,
) {
    if depth > MAXIMUM_DEPTH {
        return;
    }
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| apply_blocks(item, found, write, depth + 1)),
        Value::Object(record) => {
            let key = match (record.get("id").and_then(Value::as_str), record.get("uiBlock")) {
                (Some(id), Some(Value::Object(block))) => {
                    block.get("blockId").and_then(Value::as_str).map(|block_id| block_key(id, block_id))
                }
                _ => None,
            };
            if let Some(key) = key
                && let Some(copied) = get(found, &key)
                && let Some(Value::Object(block)) = record.get_mut("uiBlock")
            {
                write(block, copied);
            }
            record.values_mut().for_each(|item| apply_blocks(item, found, write, depth + 1));
        }
        _ => {}
    }
}

fn auto_answer(block: &Value) -> Option<Value> {
    block.get("state")?.get("autoAnswer").filter(|answer| answer.is_object()).cloned()
}

fn write_auto_answer(block: &mut Map<String, Value>, answer: &Value) {
    if let Some(Value::Object(state)) = block.get_mut("state") {
        state.insert("autoAnswer".into(), answer.clone());
    }
}

fn vault_request(block: &Value) -> Option<Value> {
    block.get("vault").filter(|vault| vault.is_object()).cloned()
}

fn write_vault_request(block: &mut Map<String, Value>, request: &Value) {
    block.insert("vault".into(), request.clone());
}

fn location_request(block: &Value) -> Option<Value> {
    block.get("location").filter(|location| location.as_bool() == Some(true)).map(|_| Value::Bool(true))
}

fn write_location_request(block: &mut Map<String, Value>, _: &Value) {
    block.insert("location".into(), Value::Bool(true));
}

type Reader = fn(&Value) -> Option<Value>;
type Writer = fn(&mut Map<String, Value>, &Value);

fn add_block_field(target: &mut Value, source: &Value, read: Reader, write: Writer) {
    let mut found = Vec::new();
    collect_blocks(source, &read, &mut found, 0);
    if !found.is_empty() {
        apply_blocks(target, &found, &write, 0);
    }
}

fn with_block_field(encoded: String, source: &Value, read: Reader, write: Writer) -> Result<String, String> {
    let mut found = Vec::new();
    collect_blocks(source, &read, &mut found, 0);
    if found.is_empty() {
        return Ok(encoded);
    }
    let mut value = decode_encoded(&encoded)?;
    apply_blocks(&mut value, &found, &write, 0);
    Ok(js::stringify(&value))
}

fn decode_encoded(encoded: &str) -> Result<Value, String> {
    let parsed: Value = serde_json::from_str(encoded).map_err(|error| error.to_string())?;
    codebot_team::framing::decode_json(&parsed).map_err(|error| error.to_string())
}

/// `addUiBlockAutoAnswers(target, source)`.
pub fn add_ui_block_auto_answers(target: &mut Value, source: &Value) {
    add_block_field(target, source, auto_answer, write_auto_answer);
}

/// `withUiBlockAutoAnswers(encoded, source)`.
pub fn with_ui_block_auto_answers(encoded: String, source: &Value) -> Result<String, String> {
    with_block_field(encoded, source, auto_answer, write_auto_answer)
}

/// `addUiBlockVaultRequests(target, source)`.
pub fn add_ui_block_vault_requests(target: &mut Value, source: &Value) {
    add_block_field(target, source, vault_request, write_vault_request);
}

/// `withUiBlockVaultRequests(encoded, source)`.
pub fn with_ui_block_vault_requests(encoded: String, source: &Value) -> Result<String, String> {
    with_block_field(encoded, source, vault_request, write_vault_request)
}

/// `addUiBlockLocationRequests(target, source)`.
pub fn add_ui_block_location_requests(target: &mut Value, source: &Value) {
    add_block_field(target, source, location_request, write_location_request);
}

/// `withUiBlockLocationRequests(encoded, source)`.
pub fn with_ui_block_location_requests(encoded: String, source: &Value) -> Result<String, String> {
    with_block_field(encoded, source, location_request, write_location_request)
}

fn skill_question_id(value: &Map<String, Value>) -> Option<String> {
    let id = value.get("id")?.as_str()?;
    let item_type = value.get("itemType")?.as_str()?;
    item_type.starts_with("skill-suggestion:").then(|| id.to_string())
}

/// `isConversationSkillSuggestion(value)`: its name.
fn skill_suggestion_name(value: &Value) -> Option<&str> {
    let name = value.as_object()?.get("name")?.as_str()?;
    (js::utf16_len(name) <= 200 && !js::trim(name).is_empty()).then_some(name)
}

fn collect_skill_names(value: &Value, into: &mut Vec<(String, String)>, depth: usize) {
    if depth > MAXIMUM_DEPTH {
        return;
    }
    match value {
        Value::Array(items) => items.iter().for_each(|item| collect_skill_names(item, into, depth + 1)),
        Value::Object(record) => {
            if let Some(id) = skill_question_id(record)
                && let Some(name) = record.get("skillSuggestion").and_then(skill_suggestion_name)
            {
                set(into, id, name.to_string());
            }
            record.values().for_each(|item| collect_skill_names(item, into, depth + 1));
        }
        _ => {}
    }
}

fn apply_skill_names(value: &mut Value, names: &[(String, String)], depth: usize) {
    if depth > MAXIMUM_DEPTH {
        return;
    }
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| apply_skill_names(item, names, depth + 1)),
        Value::Object(record) => {
            if let Some(id) = skill_question_id(record)
                && let Some(name) = get(names, &id)
            {
                record.insert("skillSuggestion".into(), json!({ "name": name }));
            }
            record.values_mut().for_each(|item| apply_skill_names(item, names, depth + 1));
        }
        _ => {}
    }
}

/// `addSkillSuggestionNames(target, source)`.
pub fn add_skill_suggestion_names(target: &mut Value, source: &Value) {
    let mut names = Vec::new();
    collect_skill_names(source, &mut names, 0);
    if !names.is_empty() {
        apply_skill_names(target, &names, 0);
    }
}

/// `withSkillSuggestionNames(encoded, source)`.
pub fn with_skill_suggestion_names(encoded: String, source: &Value) -> Result<String, String> {
    let mut names = Vec::new();
    collect_skill_names(source, &mut names, 0);
    if names.is_empty() {
        return Ok(encoded);
    }
    let mut value = decode_encoded(&encoded)?;
    apply_skill_names(&mut value, &names, 0);
    Ok(js::stringify(&value))
}

fn prompt_prefix(prompt: &Map<String, Value>) -> Option<Vec<Value>> {
    let request_id = prompt.get("requestId").filter(|id| id.is_string() || id.is_number())?;
    let agent_id = prompt
        .get("agentId")
        .filter(|id| id.is_string())
        .or_else(|| prompt.get("botId").filter(|id| id.is_string()))
        .cloned()
        .unwrap_or(Value::Null);
    let field = |key: &str| prompt.get(key).cloned().unwrap_or(Value::Null);
    Some(vec![Value::String("prompt".into()), agent_id, field("threadId"), field("turnId"), request_id.clone()])
}

fn question_key(prefix: &[Value], id: &str) -> String {
    let mut parts = prefix.to_vec();
    parts.push(Value::String(id.to_string()));
    js::stringify(&Value::Array(parts))
}

type QuestionVisitor<'a> = dyn FnMut(&str, &mut Map<String, Value>) + 'a;

fn each_question(value: &mut Value, visit: &mut QuestionVisitor<'_>, depth: usize) {
    if depth > MAXIMUM_DEPTH {
        return;
    }
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| each_question(item, visit, depth + 1)),
        Value::Object(record) => {
            let message_prompt = record
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|_| record.get("questionPrompt").is_some_and(Value::is_object));
            let mut visit_list = |prefix: Vec<Value>, questions: &mut Value| {
                if let Value::Array(items) = questions {
                    for question in items {
                        if let Value::Object(question) = question
                            && let Some(id) = question.get("id").and_then(Value::as_str).map(str::to_string)
                        {
                            visit(&question_key(&prefix, &id), question);
                        }
                    }
                }
            };
            if let Some(message_id) = &message_prompt {
                if let Some(Value::Object(prompt)) = record.get_mut("questionPrompt")
                    && let Some(questions) = prompt.get_mut("questions")
                {
                    visit_list(vec![Value::String("message".into()), Value::String(message_id.clone())], questions);
                }
            } else if record.get("questions").is_some_and(Value::is_array)
                && let Some(prefix) = prompt_prefix(record)
                && let Some(questions) = record.get_mut("questions")
            {
                visit_list(prefix, questions);
            }
            for (key, child) in record.iter_mut() {
                if message_prompt.is_some() && key == "questionPrompt" {
                    continue;
                }
                each_question(child, visit, depth + 1);
            }
        }
        _ => {}
    }
}

fn collect_details(source: &Value) -> Vec<(String, String)> {
    let mut details = Vec::new();
    let mut source = source.clone();
    each_question(
        &mut source,
        &mut |key, question| {
            if let Some(detail) = question.get("detail").and_then(Value::as_str)
                && !detail.is_empty()
                && js::utf16_len(detail) <= 2_000
            {
                set(&mut details, key.to_string(), detail.to_string());
            }
        },
        0,
    );
    details
}

fn apply_details(target: &mut Value, details: &[(String, String)]) {
    each_question(
        target,
        &mut |key, question| {
            if let Some(detail) = get(details, key) {
                question.insert("detail".into(), Value::String(detail.clone()));
            }
        },
        0,
    );
}

/// `addPromptQuestionDetails(target, source)`.
pub fn add_prompt_question_details(target: &mut Value, source: &Value) {
    let details = collect_details(source);
    if !details.is_empty() {
        apply_details(target, &details);
    }
}

/// `withPromptQuestionDetails(encoded, source)`.
pub fn with_prompt_question_details(encoded: String, source: &Value) -> Result<String, String> {
    let details = collect_details(source);
    if details.is_empty() {
        return Ok(encoded);
    }
    let mut value = decode_encoded(&encoded)?;
    apply_details(&mut value, &details);
    Ok(js::stringify(&value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_signals_round_trip() {
        let binary = encode_desktop_binary("s-1", &[1, 2, 3]).unwrap();
        assert_eq!(&binary[..5], &[0x4f, 0x42, 0x44, 0x31, 3]);
        assert_eq!(decode_desktop_binary(&binary).unwrap(), ("s-1".to_string(), vec![1, 2, 3]));
        assert!(decode_desktop_binary(&[0x4f, 0x42, 0x44, 0x31, 0]).is_err());
        let close = decode_desktop_control(r#"{"type":"close","streamId":"a","code":4000,"reason":"x"}"#).unwrap();
        assert_eq!(close, DesktopControl::Close { stream_id: "a".into(), code: Some(4000), reason: Some("x".into()) });
        assert_eq!(encode_desktop_control(&close), r#"{"type":"close","streamId":"a","code":4000,"reason":"x"}"#);
        assert!(decode_desktop_control(r#"{"type":"open","streamId":"a b","path":"/"}"#).is_err());
        assert!(decode_desktop_control(r#"{"type":"nope","streamId":"a"}"#).is_err());
    }

    #[test]
    fn paths_and_names() {
        assert_eq!(browser_view_stream_session_id("/v1/browser/view/sessions/ab_1/stream"), Some("ab_1".into()));
        assert_eq!(browser_view_stream_session_id("/v1/browser/view/sessions//stream"), None);
        assert!(is_remote_screen_stream("/v1/remote-screen/sessions/a-1/stream"));
        assert!(!is_remote_screen_stream("/v1/remote-screen/sessions/a_1/stream"));
        assert_eq!(sendable_close_code(None), 1000);
        assert_eq!(sendable_close_code(Some(1006)), 1011);
        assert_eq!(sendable_close_code(Some(4001)), 4001);
        assert_eq!(content_disposition_file_name(Some("attachment; filename*=UTF-8''a%20b.txt"), "f"), "a b.txt");
        assert_eq!(content_disposition_file_name(Some("attachment; filename*=UTF-8''%E0%A4"), "f"), "f");
        assert_eq!(content_disposition_file_name(None, "f"), "f");
    }

    #[test]
    fn skill_names_and_prompt_details_are_copied() {
        let source = json!({"items": [{"id": "q1", "itemType": "skill-suggestion:create", "skillSuggestion": {"name": "Deploy"}},
            {"requestId": 3, "agentId": "a", "questions": [{"id": "x", "detail": "More"}]}]});
        let mut target = json!({"items": [{"id": "q1", "itemType": "skill-suggestion:create"},
            {"requestId": 3, "agentId": "a", "questions": [{"id": "x"}]}]});
        add_skill_suggestion_names(&mut target, &source);
        add_prompt_question_details(&mut target, &source);
        assert_eq!(target["items"][0]["skillSuggestion"], json!({"name": "Deploy"}));
        assert_eq!(target["items"][1]["questions"][0]["detail"], "More");
        let encoded = with_skill_suggestion_names(r#"{"id":"q1","itemType":"skill-suggestion:x"}"#.into(), &source).unwrap();
        assert_eq!(encoded, r#"{"id":"q1","itemType":"skill-suggestion:x","skillSuggestion":{"name":"Deploy"}}"#);
    }
}
