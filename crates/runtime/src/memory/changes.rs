//! `memoryChangesMessage` of `agent/memory-changes-message.ts`: the system message that tells the conversation which
//! memories a turn saved, updated or forgot.

use super::agent_memories::MemoryChange;
use crate::js_text::utf16_head;
use serde_json::{Map, Value, json};

pub const CONVERSATION_MEMORY_CHANGE_LIMIT: usize = 50;
pub const CONVERSATION_MEMORY_CHANGES_ITEM_TYPE: &str = "memory-changes";
const AGENT_MEMORY_TEXT: usize = 500;

/// `countConversationMemoryChanges`: `(saved, updated, forgotten, notChanged)`.
pub fn count_changes(changes: &[MemoryChange]) -> (usize, usize, usize, usize) {
    let mut counts = (0, 0, 0, 0);
    for change in changes {
        match change.action.as_str() {
            "saved" => counts.0 += 1,
            "updated" => counts.1 += 1,
            "forgotten" => counts.2 += 1,
            "notChanged" => counts.3 += 1,
            _ => {}
        }
    }
    counts
}

fn changes_text(counts: (usize, usize, usize, usize)) -> String {
    let (saved, updated, forgotten, not_changed) = counts;
    if not_changed > 0 {
        format!(
            "Memory: {saved} saved, {updated} updated, {forgotten} forgotten, {not_changed} not changed because another thread changed it first."
        )
    } else {
        format!("Memory: {saved} saved, {updated} updated, {forgotten} forgotten.")
    }
}

/// `memoryChangesMessage(turnId, changes, redact)`; `now` is `new Date().toISOString()`. `None` for no changes.
pub fn memory_changes_message(
    turn_id: &str,
    changes: &[MemoryChange],
    redact: &dyn Fn(&str) -> String,
    now: &str,
) -> Option<Value> {
    if changes.is_empty() {
        return None;
    }
    let kept: Vec<Value> = changes
        .iter()
        .take(CONVERSATION_MEMORY_CHANGE_LIMIT)
        .map(|change| {
            let mut map = Map::new();
            map.insert("memoryId".into(), json!(change.memory_id));
            map.insert("action".into(), json!(change.action));
            map.insert(
                "text".into(),
                json!(utf16_head(&redact(&change.text), AGENT_MEMORY_TEXT)),
            );
            if let Some(previous) = &change.previous_text {
                map.insert(
                    "previousText".into(),
                    json!(utf16_head(&redact(previous), AGENT_MEMORY_TEXT)),
                );
            }
            Value::Object(map)
        })
        .collect();
    let counted: Vec<MemoryChange> = changes
        .iter()
        .take(CONVERSATION_MEMORY_CHANGE_LIMIT)
        .cloned()
        .collect();
    Some(json!({
        "id": format!("{turn_id}:memory-changes"),
        "turnId": turn_id,
        "author": "system",
        "source": "system",
        "status": "completed",
        "createdAt": now,
        "itemType": CONVERSATION_MEMORY_CHANGES_ITEM_TYPE,
        "text": changes_text(count_changes(&counted)),
        "memoryChanges": kept,
    }))
}
