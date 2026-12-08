//! ACP history replay: `session/load` makes the agent resend a stored conversation as
//! `session/update` notifications. [`HistoryReplay`] turns them into history fragments (turns of
//! user/agent messages and tool calls) the way `#historyUpdate` in `src/backend/acp-client.ts` does,
//! and [`assemble_turns`] builds the `thread/read` answer from them.
//! Conformance: `tests/acp_session.rs` (scenario `history`) against the TS client's `thread/read`.

use std::sync::OnceLock;

use fancy_regex::Regex;
use serde_json::{Map, Value, json};

use crate::codex::is_turn_context_block;

/// A piece of one turn (`ProviderHistoryFragment`).
#[derive(Debug, Clone, PartialEq)]
pub struct Fragment {
    pub turn_id: String,
    pub started_at: Option<f64>,
    pub items: Vec<Value>,
    pub complete: bool,
}

/// `withoutTurnContext`: removes the blocks CodeBot puts in front of a user message.
pub fn without_turn_context(text: &str) -> String {
    static CELL: OnceLock<Regex> = OnceLock::new();
    let re = CELL.get_or_init(|| {
        Regex::new(
            r"^(?:<(codebot_saved_memories|codebot_saved_memories_update|codebot_section_teammates|codebot_agent_instructions|codebot_saved_logins|codebot_turn_style|codebot_steer|codebot_background_wake|codebot_session_reload)>\n[\s\S]*?\n</\1>\n*)+",
        )
        .expect("turn context regex")
    });
    match re.find(text) {
        Ok(Some(found)) if found.start() == 0 => text[found.end()..].to_string(),
        _ => text.to_string(),
    }
}

fn message_id(update: &Value) -> Option<String> {
    update.get("messageId").and_then(Value::as_str).filter(|id| !id.is_empty()).map(str::to_string)
}

fn content_text(update: &Value) -> Option<&str> {
    let content = update.get("content")?;
    (content.get("type").and_then(Value::as_str) == Some("text")).then(|| content.get("text").and_then(Value::as_str)).flatten()
}

fn non_null<'a>(update: &'a Value, key: &str) -> Option<&'a Value> {
    update.get(key).filter(|v| !v.is_null())
}

/// State of one replay.
pub struct HistoryReplay {
    full: bool,
    items: Vec<(String, Map<String, Value>)>,
    current_turn: Option<String>,
    current_user_message: Option<String>,
    current_user_item: Option<String>,
    current_agent_item: Option<String>,
    turn_has_output: bool,
    sequence: u64,
    has_updates: bool,
}

impl HistoryReplay {
    /// `full` keeps items (`items: "full"`); otherwise only turn boundaries are produced.
    pub fn new(full: bool) -> Self {
        Self {
            full,
            items: Vec::new(),
            current_turn: None,
            current_user_message: None,
            current_user_item: None,
            current_agent_item: None,
            turn_has_output: false,
            sequence: 0,
            has_updates: false,
        }
    }

    /// Whether any update arrived.
    pub fn has_updates(&self) -> bool {
        self.has_updates
    }

    fn start_turn(&mut self, session: &str, user_message: Option<String>) {
        self.sequence += 1;
        self.current_turn = Some(format!("{session}:history:{:012}", self.sequence));
        self.current_user_message = user_message;
        self.current_user_item = None;
        self.current_agent_item = None;
    }

    fn position(&self, id: &str) -> Option<usize> {
        self.items.iter().position(|(key, _)| key == id)
    }

    fn flush_item(&mut self, id: &str, out: &mut Vec<Fragment>) {
        let Some(turn) = self.current_turn.clone() else { return };
        let Some(index) = self.position(id) else { return };
        let (_, item) = self.items.remove(index);
        out.push(Fragment { turn_id: turn, started_at: None, items: vec![Value::Object(item)], complete: false });
    }

    fn flush_items(&mut self, out: &mut Vec<Fragment>) {
        let ids: Vec<String> = self.items.iter().map(|(id, _)| id.clone()).collect();
        for id in ids {
            self.flush_item(&id, out);
        }
    }

    /// End the current turn (also call this once at the end of the replay).
    pub fn finish_turn(&mut self) -> Vec<Fragment> {
        let mut out = Vec::new();
        let Some(turn) = self.current_turn.clone() else { return out };
        self.flush_items(&mut out);
        out.push(Fragment { turn_id: turn, started_at: None, items: Vec::new(), complete: true });
        self.items.clear();
        self.current_turn = None;
        self.current_user_message = None;
        self.current_user_item = None;
        self.current_agent_item = None;
        self.turn_has_output = false;
        out
    }

    /// One `session/update` of the replayed session.
    pub fn update(&mut self, session: &str, update: &Value) -> Vec<Fragment> {
        let mut out = Vec::new();
        self.has_updates = true;
        let kind = update.get("sessionUpdate").and_then(Value::as_str).unwrap_or("");
        let id = message_id(update);
        let starts_turn = kind == "user_message_chunk"
            && (self.current_turn.is_none()
                || (id.is_some() && self.current_user_message.is_some() && id != self.current_user_message)
                || self.turn_has_output);
        if starts_turn {
            out.extend(self.finish_turn());
            self.start_turn(session, id.clone());
        } else if self.current_turn.is_none() {
            self.start_turn(session, if kind == "user_message_chunk" { id.clone() } else { None });
        } else if kind == "user_message_chunk" && self.current_user_message.is_none() {
            self.current_user_message = id.clone();
        }
        if matches!(kind, "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update") {
            self.turn_has_output = true;
        }
        if !self.full {
            return out;
        }
        let mut stripped: Option<String> = None;
        if kind == "user_message_chunk"
            && let Some(text) = content_text(update)
            && is_turn_context_block(text)
        {
            let rest = without_turn_context(text);
            if rest.is_empty() {
                return out;
            }
            stripped = Some(rest);
        }
        let text = stripped.as_deref().or_else(|| content_text(update));
        if matches!(kind, "agent_message_chunk" | "user_message_chunk")
            && let Some(text) = text.filter(|t| !t.is_empty())
        {
            let Some(turn) = self.current_turn.clone() else { return out };
            let is_user = kind == "user_message_chunk";
            let previous_id = if is_user { self.current_user_item.clone() } else { self.current_agent_item.clone() };
            let key = id.or(previous_id).unwrap_or_else(|| format!("{turn}:{kind}"));
            if self.position(&key).is_none() {
                self.flush_items(&mut out);
            }
            let mut item = match self.position(&key) {
                Some(index) => self.items[index].1.clone(),
                None => Map::new(),
            };
            let before = item.get("text").and_then(Value::as_str).unwrap_or("").to_string();
            item.insert("id".into(), json!(key));
            item.insert("type".into(), json!(if is_user { "userMessage" } else { "agentMessage" }));
            if !is_user {
                item.insert("phase".into(), json!("final_answer"));
            } else {
                item.insert("content".into(), json!([{"type": "text", "text": format!("{before}{text}")}]));
            }
            item.insert("text".into(), json!(format!("{before}{text}")));
            self.insert_item(key.clone(), item);
            if is_user {
                self.current_user_item = Some(key);
            } else {
                self.current_agent_item = Some(key);
            }
            return out;
        }
        if kind == "agent_thought_chunk"
            && let Some(text) = text.filter(|t| !t.is_empty())
        {
            let Some(turn) = self.current_turn.clone() else { return out };
            self.current_agent_item = None;
            let key = format!("{turn}:thought");
            let mut item = match self.position(&key) {
                Some(index) => self.items[index].1.clone(),
                None => Map::new(),
            };
            let before = item.get("text").and_then(Value::as_str).unwrap_or("").to_string();
            item.insert("id".into(), json!(key));
            item.insert("type".into(), json!("agentMessage"));
            item.insert("phase".into(), json!("commentary"));
            item.insert("text".into(), json!(format!("{before}{text}")));
            self.insert_item(key, item);
            return out;
        }
        if matches!(kind, "tool_call" | "tool_call_update") {
            if self.current_turn.is_none() {
                return out;
            }
            self.current_agent_item = None;
            let call_id = update.get("toolCallId").and_then(Value::as_str).unwrap_or("").to_string();
            if self.position(&call_id).is_none() {
                self.flush_items(&mut out);
            }
            let mut item = match self.position(&call_id) {
                Some(index) => self.items[index].1.clone(),
                None => Map::new(),
            };
            let name = non_null(update, "name").or_else(|| non_null(update, "title")).cloned().or_else(|| item.get("name").cloned());
            let tool_kind = non_null(update, "kind").cloned().or_else(|| item.get("toolKind").cloned());
            let status = non_null(update, "status").cloned().or_else(|| item.get("status").cloned());
            let arguments = non_null(update, "rawInput").cloned().or_else(|| item.get("arguments").cloned());
            let result = non_null(update, "rawOutput").cloned().or_else(|| item.get("result").cloned());
            item.insert("id".into(), json!(call_id));
            item.insert("type".into(), json!("toolCall"));
            for (key, value) in [("name", name), ("toolKind", tool_kind), ("status", status), ("arguments", arguments), ("result", result)] {
                match value {
                    Some(v) => {
                        item.insert(key.into(), v);
                    }
                    None => {
                        item.shift_remove(key);
                    }
                }
            }
            self.insert_item(call_id.clone(), item);
            let done = matches!(update.get("status").and_then(Value::as_str), Some("completed" | "failed"));
            if done {
                self.flush_item(&call_id, &mut out);
            }
        }
        out
    }

    fn insert_item(&mut self, key: String, item: Map<String, Value>) {
        match self.position(&key) {
            Some(index) => self.items[index].1 = item,
            None => self.items.push((key, item)),
        }
    }
}

/// The `thread/read` answer for `thread_id` from fragments (newest turn first, items deduplicated by id).
pub fn assemble_turns(thread_id: &str, fragments: &[Fragment]) -> Value {
    let mut turns: Vec<(String, Vec<Value>)> = Vec::new();
    for fragment in fragments {
        let index = match turns.iter().position(|(id, _)| *id == fragment.turn_id) {
            Some(i) => i,
            None => {
                turns.push((fragment.turn_id.clone(), Vec::new()));
                turns.len() - 1
            }
        };
        for item in &fragment.items {
            let id = item.get("id").and_then(Value::as_str);
            if id.is_some() && turns[index].1.iter().any(|seen| seen.get("id").and_then(Value::as_str) == id) {
                continue;
            }
            turns[index].1.push(item.clone());
        }
    }
    let list: Vec<Value> = turns.into_iter().rev().map(|(id, items)| json!({"id": id, "items": items})).collect();
    json!({"thread": {"id": thread_id, "turns": list}})
}
