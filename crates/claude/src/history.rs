//! Port of the pure parts of `src/backend/claude-history.ts`: the message -> turn fragments conversion
//! (`claudeHistoryFromMessages`), the helpers it uses, and `claudeTaskTurnId`. The SQLite-indexed incremental
//! transcript scan (`claudeHistoryReader`) is not ported yet. Checked against `tests/fixtures/history.json`.
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

pub const NO_RESPONSE_TEXT: &str = "No response requested.";

const TURN_CONTEXT_STARTS: [&str; 9] = [
    "<codebot_saved_memories>",
    "<codebot_saved_memories_update>",
    "<codebot_section_teammates>",
    "<codebot_agent_instructions>",
    "<codebot_saved_logins>",
    "<codebot_turn_style>",
    "<codebot_steer>",
    "<codebot_background_wake>",
    "<codebot_session_reload>",
];
const LOST_BACKGROUND_WORK_TAG: &str = "codebot_lost_background_work";

pub fn is_turn_context_block(text: &str) -> bool {
    TURN_CONTEXT_STARTS.iter().any(|s| text.strip_prefix(s).is_some_and(|r| r.starts_with('\n')))
}

pub fn is_claude_task_notification(text: &str) -> bool {
    text.starts_with("<task-notification>") || text.starts_with(&format!("<{LOST_BACKGROUND_WORK_TAG}>"))
}

pub fn is_claude_compaction_summary(text: &str) -> bool {
    text.starts_with("This session is being continued from a previous conversation that ran out of context.")
}

pub fn is_claude_local_command(text: &str) -> bool {
    let t = crate::slash::js_trim_start_pub(text);
    ["<command-name>", "<local-command-stdout>", "<local-command-stderr>"].iter().any(|p| t.starts_with(p))
}

/// `/^\[Request interrupted by user[^\]]*\]$/` on the trimmed text.
pub fn is_claude_interrupt_marker(text: &str) -> bool {
    let t = crate::slash::js_trim(text);
    t.strip_prefix("[Request interrupted by user")
        .and_then(|r| r.strip_suffix(']'))
        .is_some_and(|mid| !mid.contains(']'))
}

pub fn is_no_response_placeholder(message: &Value) -> bool {
    let Some(m) = message.as_object() else { return false };
    if m.get("model") != Some(&json!("<synthetic>")) {
        return false;
    }
    let Some(Value::Array(content)) = m.get("content") else { return false };
    content.len() == 1
        && content[0].as_object().is_some_and(|b| {
            b.get("type") == Some(&json!("text")) && b.get("text") == Some(&json!(NO_RESPONSE_TEXT))
        })
}

/// `claudeTaskTurnId`: a v8-looking UUID derived from SHA-256.
pub fn claude_task_turn_id(session_id: &str, task_id: &str, run_id: &str) -> String {
    let digest = Sha256::digest(format!("claude-task-turn\n{session_id}\n{task_id}\n{run_id}").as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let variant = (u32::from_str_radix(&hex[16..17], 16).unwrap_or(0) & 0x3) | 0x8;
    format!("{}-{}-8{}-{:x}{}-{}", &hex[0..8], &hex[8..12], &hex[13..16], variant, &hex[17..20], &hex[20..32])
}

// ---------- message helpers ----------

fn blocks(message: &Value) -> Option<Vec<&Map<String, Value>>> {
    let content = message.as_object()?.get("content")?.as_array()?;
    Some(content.iter().filter_map(Value::as_object).collect())
}

fn str_of<'a>(block: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    block.get(key)?.as_str()
}

pub fn message_text(message: &Value) -> String {
    let Some(m) = message.as_object() else { return String::new() };
    if let Some(Value::String(s)) = m.get("content") {
        return s.clone();
    }
    let user = m.get("role") == Some(&json!("user"));
    let Some(blocks) = blocks(message) else { return String::new() };
    blocks
        .into_iter()
        .filter(|b| b.get("type") == Some(&json!("text")))
        .filter_map(|b| str_of(b, "text"))
        .filter(|t| !(user && is_turn_context_block(t)))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn text_before_thinking(message: &Value) -> String {
    let Some(blocks) = blocks(message) else { return String::new() };
    let Some(boundary) = blocks.iter().position(|b| b.get("type") == Some(&json!("thinking"))) else { return String::new() };
    let text_of = |b: &Map<String, Value>| b.get("type") == Some(&json!("text")) && b.get("text").is_some_and(Value::is_string);
    let before: Vec<&str> = blocks[..boundary].iter().filter(|b| text_of(b)).filter_map(|b| str_of(b, "text")).collect();
    if before.is_empty() {
        return String::new();
    }
    let follows = blocks[boundary + 1..].iter().any(|b| text_of(b));
    format!("{}{}", before.join("\n"), if follows { "\n" } else { "" })
}

pub fn message_thinking(message: &Value) -> String {
    let Some(blocks) = blocks(message) else { return String::new() };
    blocks
        .into_iter()
        .filter(|b| b.get("type") == Some(&json!("thinking")))
        .filter_map(|b| str_of(b, "thinking"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Tool calls as (id, name); empty ids/names are skipped like the TS truthiness check.
pub fn message_tool_calls(message: &Value) -> Vec<(String, String)> {
    let Some(blocks) = blocks(message) else { return Vec::new() };
    blocks
        .into_iter()
        .filter(|b| b.get("type") == Some(&json!("tool_use")))
        .filter_map(|b| match (str_of(b, "id"), str_of(b, "name")) {
            (Some(id), Some(name)) if !id.is_empty() && !name.is_empty() => Some((id.to_string(), name.to_string())),
            _ => None,
        })
        .collect()
}

pub fn message_has_tool_result(message: &Value) -> bool {
    blocks(message).is_some_and(|b| b.iter().any(|b| b.get("type") == Some(&json!("tool_result"))))
}

pub fn message_tool_results(message: &Value) -> Vec<(String, String)> {
    let Some(blocks) = blocks(message) else { return Vec::new() };
    blocks
        .into_iter()
        .filter_map(|b| {
            let id = str_of(b, "tool_use_id").filter(|i| !i.is_empty())?;
            if b.get("type") != Some(&json!("tool_result")) {
                return None;
            }
            let text = match b.get("content") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(parts)) => parts
                    .iter()
                    .filter_map(Value::as_object)
                    .filter(|p| p.get("type") == Some(&json!("text")))
                    .filter_map(|p| str_of(p, "text"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            Some((id.to_string(), text))
        })
        .collect()
}

fn turn_started_at(timestamp: Option<&str>, sequence: usize) -> Value {
    match timestamp.filter(|t| !t.is_empty()).and_then(crate::sessions::parse_iso_ms) {
        Some(ms) => crate::slash::num(ms as f64 / 1000.0),
        None => json!(sequence),
    }
}

// ---------- fragments ----------

/// One SDK session message (`ClaudeSessionMessage`).
pub struct SessionMessage<'a> {
    pub kind: &'a str,
    pub uuid: &'a str,
    pub message: &'a Value,
    pub timestamp: Option<&'a str>,
}

struct Fragment {
    turn_id: String,
    started_at: Value,
    items: Vec<Value>,
}

fn new_fragment(turn_id: &str, timestamp: Option<&str>, index: usize) -> Fragment {
    Fragment { turn_id: turn_id.to_string(), started_at: turn_started_at(timestamp, index), items: Vec::new() }
}

/// `historyFragments(messages, includeItems)`: newest turn first.
pub fn history_fragments(messages: &[SessionMessage<'_>], include_items: bool) -> Vec<Value> {
    let mut fragments: Vec<Fragment> = Vec::new();
    let mut current: Option<usize> = None;
    let (mut thinking_item, mut answer_item): (Option<usize>, Option<usize>) = (None, None);
    let mut skipping = false;
    for (index, message) in messages.iter().enumerate() {
        let text = message_text(message.message);
        if message.kind == "user" {
            if text.is_empty() || is_claude_interrupt_marker(&text) {
                continue;
            }
            if is_claude_compaction_summary(&text) {
                skipping = true;
                (current, thinking_item, answer_item) = (None, None, None);
                continue;
            }
            skipping = false;
            let mut frag = new_fragment(message.uuid, message.timestamp, index);
            if include_items && !is_claude_task_notification(&text) && !is_claude_local_command(&text) {
                frag.items.push(json!({"id": message.uuid, "type": "userMessage", "clientId": message.uuid,
                    "content": [{"type": "text", "text": text}]}));
            }
            fragments.push(frag);
            current = Some(fragments.len() - 1);
            (thinking_item, answer_item) = (None, None);
            continue;
        }
        if message.kind != "assistant" || skipping || is_no_response_placeholder(message.message) {
            continue;
        }
        let thinking = message_thinking(message.message);
        let ends_step = !message_tool_calls(message.message).is_empty();
        if thinking.is_empty() && text.is_empty() && !ends_step {
            continue;
        }
        let cur = match current {
            Some(c) => c,
            None => {
                fragments.push(new_fragment(message.uuid, message.timestamp, index));
                current = Some(fragments.len() - 1);
                fragments.len() - 1
            }
        };
        if !include_items {
            continue;
        }
        let before = if thinking.is_empty() { String::new() } else { text_before_thinking(message.message) };
        let frag = &mut fragments[cur];
        if !thinking.is_empty() {
            if let Some(a) = answer_item.take() {
                frag.items[a]["phase"] = json!("commentary");
            }
            if !before.is_empty() {
                frag.items.push(json!({"id": format!("{}:narration", message.uuid), "type": "agentMessage",
                    "phase": "commentary", "text": before}));
            }
            match thinking_item {
                Some(t) => {
                    let old = frag.items[t]["text"].as_str().unwrap_or("").to_string();
                    frag.items[t]["text"] = json!(format!("{old}\n{thinking}"));
                }
                None => {
                    frag.items.push(json!({"id": format!("{}:reasoning", frag.turn_id), "type": "agentMessage",
                        "phase": "commentary", "text": thinking}));
                    thinking_item = Some(frag.items.len() - 1);
                }
            }
        }
        let units: Vec<u16> = text.encode_utf16().skip(before.encode_utf16().count()).collect();
        let answer = String::from_utf16_lossy(&units);
        if !answer.is_empty() {
            if let Some(a) = answer_item {
                frag.items[a]["phase"] = json!("commentary");
            }
            frag.items.push(json!({"id": message.uuid, "type": "agentMessage", "text": answer}));
            answer_item = Some(frag.items.len() - 1);
        }
        if ends_step {
            if let Some(a) = answer_item.take() {
                frag.items[a]["phase"] = json!("commentary");
            }
        }
    }
    fragments
        .into_iter()
        .rev()
        .map(|f| json!({"turnId": f.turn_id, "status": "completed", "startedAt": f.started_at, "items": f.items, "complete": true}))
        .collect()
}
