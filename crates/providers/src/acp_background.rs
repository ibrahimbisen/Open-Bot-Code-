use std::collections::HashSet;

use serde_json::{Value, json};

use crate::acp_config::is_js_space;
use crate::acp_flavor::kimi_tool_call_key;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShownTail {
    pub text: String,
    pub thought: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundPlan {
    pub updates: Vec<Value>,
    pub ids: Vec<Option<String>>,
    pub fresh: HashSet<String>,
}

fn kind(update: &Value) -> &str {
    update.get("sessionUpdate").and_then(Value::as_str).unwrap_or("")
}

pub fn is_tool_update(update: &Value) -> bool {
    matches!(kind(update), "tool_call" | "tool_call_update")
}

fn is_agent_chunk(update: &Value) -> bool {
    matches!(kind(update), "agent_message_chunk" | "agent_thought_chunk")
}

fn text_content(update: &Value) -> Option<&str> {
    let content = update.get("content")?;
    (content.get("type").and_then(Value::as_str) == Some("text")).then(|| content.get("text").and_then(Value::as_str).unwrap_or(""))
}

pub fn content_message_id(update: &Value) -> Option<&str> {
    update.get("messageId").and_then(Value::as_str).filter(|id| !id.is_empty())
}

pub fn shown_entry_id(update: &Value, task_turns: bool) -> Option<String> {
    if is_tool_update(update) {
        let id = update.get("toolCallId").and_then(Value::as_str)?;
        return Some(if task_turns { kimi_tool_call_key(id) } else { id.to_string() });
    }
    if is_agent_chunk(update) && text_content(update).is_some_and(|text| !text.is_empty()) {
        return content_message_id(update).map(str::to_string);
    }
    None
}

pub fn with_shown_text(tail: &mut ShownTail, update: &Value) {
    let Some(text) = text_content(update) else { return };
    match kind(update) {
        "agent_message_chunk" => tail.text.push_str(text),
        "agent_thought_chunk" => tail.thought.push_str(text),
        _ => {}
    }
}

pub fn with_loaded_message_ids(updates: Vec<Value>) -> Vec<Value> {
    let mut after_tool: Option<String> = None;
    let mut chunks = 0u32;
    updates
        .into_iter()
        .map(|mut update| {
            if is_tool_update(&update) {
                after_tool = Some(kimi_tool_call_key(update.get("toolCallId").and_then(Value::as_str).unwrap_or("")));
                chunks = 0;
                return update;
            }
            let Some(tool) = &after_tool else { return update };
            if !is_agent_chunk(&update) || content_message_id(&update).is_some() {
                return update;
            }
            chunks += 1;
            if let Some(fields) = update.as_object_mut() {
                fields.insert("messageId".into(), json!(format!("loaded:{tool}:{chunks}")));
            }
            update
        })
        .collect()
}

pub fn compact_text(text: &str) -> String {
    text.chars().filter(|c| !is_js_space(*c)).collect()
}

pub fn after_shown_tail(updates: &[Value], start: usize, tail: &ShownTail) -> usize {
    let shown_text = compact_text(&tail.text);
    let shown_thought = compact_text(&tail.thought);
    let mut matched_text = String::new();
    let mut matched_thought = String::new();
    for (index, update) in updates.iter().enumerate().skip(start) {
        if matched_text.len() >= shown_text.len() && matched_thought.len() >= shown_thought.len() {
            return index;
        }
        if is_tool_update(update) {
            return index;
        }
        if !is_agent_chunk(update) {
            continue;
        }
        let Some(text) = text_content(update) else { continue };
        let (matched, shown) = if kind(update) == "agent_message_chunk" {
            (&mut matched_text, &shown_text)
        } else {
            (&mut matched_thought, &shown_thought)
        };
        let next = format!("{matched}{}", compact_text(text));
        if !shown.starts_with(&next) {
            return index;
        }
        *matched = next;
    }
    updates.len()
}

pub fn replayed_text(updates: &[Value], message_id: &str) -> String {
    updates
        .iter()
        .filter(|update| kind(update) == "agent_message_chunk" && content_message_id(update) == Some(message_id))
        .filter_map(text_content)
        .collect()
}

pub fn starts_background_task(raw_output: Option<&Value>) -> bool {
    let Some(metadata) = raw_output.and_then(|output| output.get("metadata")).filter(|metadata| metadata.is_object()) else {
        return false;
    };
    metadata.get("status").and_then(Value::as_str) == Some("running")
        && (metadata.get("sessionID").is_some_and(Value::is_string) || metadata.get("shellID").is_some_and(Value::is_string))
}

pub fn same_js_value(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Object(_) | Value::Array(_), _) | (_, Value::Object(_) | Value::Array(_)) => false,
        _ => left == right,
    }
}

pub fn plan_background(loaded: Vec<Value>, task_turns: bool, shown: &HashSet<String>, tail: &ShownTail) -> Option<BackgroundPlan> {
    let updates = if task_turns { with_loaded_message_ids(loaded) } else { loaded };
    let ids: Vec<Option<String>> = updates.iter().map(|update| shown_entry_id(update, task_turns)).collect();
    let last_shown = ids.iter().rposition(|id| id.as_ref().is_some_and(|id| shown.contains(id)))?;
    let first_unshown = if task_turns { after_shown_tail(&updates, last_shown + 1, tail) } else { last_shown + 1 };
    let fresh = ids.iter().skip(first_unshown).flatten().filter(|id| !shown.contains(*id)).cloned().collect();
    Some(BackgroundPlan { updates, ids, fresh })
}
