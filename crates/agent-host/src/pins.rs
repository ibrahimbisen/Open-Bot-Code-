//! The pinned messages of the agents: `MessagePins` (`src/backend/agent/message-pins.ts`), the channels
//! `agent:list-pinned-messages` and `agent:set-message-pinned` (with `runMessagePin` of
//! `src/main/message-pin-refusal.ts`), and the calls of the tool router (`findByQuote`, `setByAgent`).
//!
//! Owner: AGENT-TASKS. The SQL is `codebot_db::thread_messages` (the pins table) and
//! `codebot_db::conversation_queries`. Every call runs on the agent thread.
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use crate::request::{IDENTIFIER_LIMIT, agent_id, require_string, scoped_payload};
use crate::texts::text;
use crate::threads::tasks;
use codebot_bridge::server::Registry;
use codebot_db::store::CodeBotDb;
use codebot_db::{conversation_queries, thread_messages};
use codebot_runtime::js_text::{js_trim, utf16_head};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub const LIST_PINNED_MESSAGES: &str = "agent:list-pinned-messages";
pub const SET_MESSAGE_PINNED: &str = "agent:set-message-pinned";

pub const METHODS: &[&str] = &[LIST_PINNED_MESSAGES, SET_MESSAGE_PINNED];

/// `MESSAGE_PINS_LIMIT`: the pins of one thread.
const MESSAGE_PINS_LIMIT: i64 = 50;
/// `MESSAGE_PINS_LIST_LIMIT`.
const MESSAGE_PINS_LIST_LIMIT: i64 = 200;
/// `MESSAGE_PIN_TEXT_LIMIT`.
const MESSAGE_PIN_TEXT_LIMIT: usize = 1_000;
/// `MESSAGE_PIN_THREAD_TITLE_LIMIT`.
const MESSAGE_PIN_THREAD_TITLE_LIMIT: usize = 120;
/// The longest name of a sender in a pin.
const PIN_NAME_LIMIT: usize = 120;
/// `QUOTE_MATCH_LIMIT`.
const QUOTE_MATCH_LIMIT: i64 = 20;

/// Why a pin change was refused (`MessagePinRefused["reason"]` and `AgentPinRefusal`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NotFound,
    Limit,
    PinnedByPerson,
    NotPinnableChat,
}

impl Refusal {
    /// The TS name of the refusal.
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::NotFound => "not-found",
            Refusal::Limit => "limit",
            Refusal::PinnedByPerson => "pinned-by-person",
            Refusal::NotPinnableChat => "not-pinnable-chat",
        }
    }
}

/// `MessagePinRefusedError(reason)` of `runMessagePin`: a plain `Error` with the text of the reason.
fn refused(refusal: Refusal) -> AgentError {
    AgentError::new(text(if refusal == Refusal::Limit {
        "error.backend.messagePinLimit"
    } else {
        "error.backend.messagePinNotFound"
    }))
}

fn db<T>(host: &Arc<AgentHost>, work: impl FnOnce(&CodeBotDb) -> codebot_db::schema::Result<T>) -> AgentResult<T> {
    host.store()?.database().with(work)
}

/// `this.#store.list().find((candidate) => candidate.id === agentId)`: the agent's main thread, when it exists.
fn agent_thread(host: &Arc<AgentHost>, agent_id: &str) -> AgentResult<Option<Option<String>>> {
    let agents = host.store()?.list();
    Ok(agents.iter().find(|agent| agent.get("id").and_then(Value::as_str) == Some(agent_id)).map(|agent| {
        agent.get("threadId").and_then(Value::as_str).filter(|thread| !thread.is_empty()).map(str::to_string)
    }))
}

/// `canPin(message)`.
fn can_pin(message: &Value) -> bool {
    message.get("author").and_then(Value::as_str) != Some("system")
        && message.get("status").and_then(Value::as_str) != Some("streaming")
}

/// `listPinnedMessages(agentId)`: `PinnedMessagesSnapshot`.
pub fn list(host: &Arc<AgentHost>, agent_id: &str) -> AgentResult<Value> {
    let Some(main_thread) = agent_thread(host, agent_id)? else {
        return Ok(json!({ "agentId": agent_id, "pins": [] }));
    };
    let mut thread_ids: Vec<String> = main_thread.iter().cloned().collect();
    thread_ids.extend(tasks::thread_ids_for_agent(host, agent_id)?);
    let pins = db(host, |db| thread_messages::pinned_thread_messages(db.connection(), &thread_ids, MESSAGE_PINS_LIST_LIMIT))?;
    let mut threads: HashMap<String, Option<(String, String)>> = HashMap::new();
    let mut out = Vec::new();
    for pin in pins.iter().filter(|pin| pin.get("message").is_some_and(can_pin)) {
        let thread_id = pin.get("threadId").and_then(Value::as_str).unwrap_or_default();
        let thread = if main_thread.as_deref() == Some(thread_id) {
            None
        } else {
            if !threads.contains_key(thread_id) {
                let task = match tasks::task_for_thread(host, thread_id)? {
                    Some(task_id) if tasks::has(host, agent_id, &task_id)? => {
                        Some((task_id.clone(), tasks::require(host, agent_id, &task_id)?.title))
                    }
                    _ => None,
                };
                threads.insert(thread_id.to_string(), task);
            }
            threads.get(thread_id).cloned().flatten()
        };
        out.push(pinned_message(pin, thread.as_ref()));
    }
    Ok(json!({ "agentId": agent_id, "pins": out }))
}

fn short_sender(sender: &Value) -> Value {
    json!({
        "id": sender.get("id"),
        "name": utf16_head(sender.get("name").and_then(Value::as_str).unwrap_or_default(), PIN_NAME_LIMIT),
    })
}

/// `pinnedMessage(pin, thread)`: `PinnedMessage`.
fn pinned_message(pin: &Value, thread: Option<&(String, String)>) -> Value {
    let message = pin.get("message").unwrap_or(&Value::Null);
    let pinned_by = pin.get("pinnedBy").cloned().unwrap_or(Value::Null);
    let field = |key: &str| message.get(key).and_then(Value::as_str);
    let from_person = field("author") == Some("user") && message.get("senderAgentId").is_none();
    let trimmed = js_trim(field("text").unwrap_or_default());
    let text = if trimmed.is_empty() {
        message
            .get("attachments")
            .and_then(Value::as_array)
            .map(|attachments| {
                attachments
                    .iter()
                    .map(|attachment| attachment.get("name").and_then(Value::as_str).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    } else {
        trimmed.to_string()
    };
    let person_sender = pinned_by.get("sender").filter(|sender| sender.is_object());
    let pinned_by = match person_sender {
        Some(sender) if pinned_by.get("kind").and_then(Value::as_str) == Some("person") => {
            json!({ "kind": "person", "sender": short_sender(sender) })
        }
        _ => pinned_by,
    };
    let sender = match message.get("senderMember").filter(|member| member.is_object()) {
        Some(member) if from_person => short_sender(member),
        _ => Value::Null,
    };
    json!({
        "messageId": message.get("id"),
        "taskId": thread.map(|(task_id, _)| task_id.clone()),
        "threadTitle": thread.map(|(_, title)| utf16_head(title, MESSAGE_PIN_THREAD_TITLE_LIMIT)),
        "pinnedAt": pin.get("pinnedAt"),
        "pinnedBy": pinned_by,
        "author": if field("author") == Some("user") { "user" } else { "agent" },
        "sender": sender,
        "senderAgentId": message.get("senderAgentId").cloned().unwrap_or(Value::Null),
        "createdAt": message.get("createdAt"),
        "text": utf16_head(&text, MESSAGE_PIN_TEXT_LIMIT),
    })
}

/// `#changed(agentId)`: `message-pins-changed`.
fn changed(host: &Arc<AgentHost>, agent_id: &str) {
    host.emit(json!({ "type": "message-pins-changed", "agentId": agent_id }));
}

/// `messagesDeleted(agentId)`.
pub fn messages_deleted(host: &Arc<AgentHost>, agent_id: &str) {
    changed(host, agent_id);
}

/// `#write(agentId, threadId, messageId, pinned, pinner)`.
fn write(
    host: &Arc<AgentHost>,
    agent_id: &str,
    thread_id: &str,
    message_id: &str,
    pinned: bool,
    pinner: &Value,
) -> AgentResult<Option<Refusal>> {
    let current = db(host, |db| thread_messages::thread_message_pinner(db.connection(), thread_id, message_id))?;
    if !pinned {
        let Some(current) = current else {
            return Ok(None);
        };
        let kind = |value: &Value| value.get("kind").and_then(Value::as_str).map(str::to_string);
        if kind(pinner).as_deref() == Some("agent") && kind(&current).as_deref() == Some("person") {
            return Ok(Some(Refusal::PinnedByPerson));
        }
        db(host, |db| thread_messages::unpin_thread_message(db.connection(), thread_id, message_id))?;
        changed(host, agent_id);
        return Ok(None);
    }
    let ids = [message_id.to_string()];
    let messages = db(host, |db| {
        conversation_queries::read_conversation_messages(db.connection(), agent_id, Some(thread_id), &ids)
    })?;
    let Some(message) = messages.first().filter(|message| can_pin(message)) else {
        return Ok(Some(Refusal::NotFound));
    };
    if current.is_some() {
        return Ok(None);
    }
    if db(host, |db| thread_messages::pinned_thread_message_count(db.connection(), thread_id))? >= MESSAGE_PINS_LIMIT {
        return Ok(Some(Refusal::Limit));
    }
    let pinned_id = message.get("id").and_then(Value::as_str).unwrap_or(message_id).to_string();
    let now = host.threads().clock.now_iso();
    db(host, |db| thread_messages::pin_thread_message(db.connection(), thread_id, &pinned_id, &now, pinner))?;
    changed(host, agent_id);
    Ok(None)
}

/// `#threadId(agentId, taskId)`.
fn thread_id(host: &Arc<AgentHost>, agent_id: &str, task_id: Option<&str>) -> AgentResult<Option<String>> {
    let Some(main_thread) = agent_thread(host, agent_id)? else {
        return Ok(None);
    };
    let Some(task_id) = task_id else {
        return Ok(main_thread);
    };
    if !tasks::has(host, agent_id, task_id)? {
        return Ok(None);
    }
    Ok(Some(tasks::require(host, agent_id, task_id)?.thread_id))
}

/// `#pinnableThread(agentId, threadId)`.
fn pinnable_thread(host: &Arc<AgentHost>, agent_id: &str, thread_id: &str) -> AgentResult<bool> {
    let Some(main_thread) = agent_thread(host, agent_id)? else {
        return Ok(false);
    };
    if main_thread.as_deref() == Some(thread_id) {
        return Ok(true);
    }
    match tasks::task_for_thread(host, thread_id)? {
        Some(task_id) => tasks::has(host, agent_id, &task_id),
        None => Ok(false),
    }
}

/// `SetMessagePinnedInput`.
#[derive(Debug, Clone, PartialEq)]
pub struct SetPinnedInput {
    pub agent_id: String,
    pub task_id: Option<String>,
    pub message_id: String,
    pub pinned: bool,
}

/// `setMessagePinned(input, pinner)` through `runMessagePin`: the new list, or the error of the refusal.
pub fn set(host: &Arc<AgentHost>, input: &SetPinnedInput, pinner: &Value) -> AgentResult<Value> {
    let refusal = match thread_id(host, &input.agent_id, input.task_id.as_deref())? {
        Some(thread_id) => write(host, &input.agent_id, &thread_id, &input.message_id, input.pinned, pinner)?,
        None => Some(Refusal::NotFound),
    };
    match refusal {
        Some(Refusal::PinnedByPerson | Refusal::NotPinnableChat) => Err(refused(Refusal::NotFound)),
        Some(refusal) => Err(refused(refusal)),
        None => list(host, &input.agent_id),
    }
}

/// `findByQuote(agentId, threadId, quote, { exclude, pinned })`.
pub fn find_by_quote(
    host: &Arc<AgentHost>,
    agent_id: &str,
    thread_id: &str,
    quote: &str,
    exclude: &HashSet<String>,
    pinned: bool,
) -> AgentResult<Option<Value>> {
    if !pinnable_thread(host, agent_id, thread_id)? {
        return Ok(None);
    }
    let messages =
        db(host, |db| thread_messages::thread_messages_containing(db.connection(), thread_id, quote, QUOTE_MATCH_LIMIT))?;
    for message in messages {
        let id = message.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
        if !can_pin(&message) || exclude.contains(&id) {
            continue;
        }
        if pinned || db(host, |db| thread_messages::thread_message_pinner(db.connection(), thread_id, &id))?.is_some() {
            return Ok(Some(message));
        }
    }
    Ok(None)
}

/// `setByAgent({ agentId, threadId, messageId, pinned })`: `{ refused }` or `{ refused: null, snapshot }`.
pub fn set_by_agent(
    host: &Arc<AgentHost>,
    agent_id: &str,
    thread_id: &str,
    message_id: &str,
    pinned: bool,
) -> AgentResult<Value> {
    let refused = if pinnable_thread(host, agent_id, thread_id)? {
        write(host, agent_id, thread_id, message_id, pinned, &json!({ "kind": "agent", "agentId": agent_id }))?
    } else {
        Some(Refusal::NotPinnableChat)
    };
    if let Some(refusal) = refused {
        return Ok(json!({ "refused": refusal.reason() }));
    }
    Ok(json!({ "refused": null, "snapshot": list(host, agent_id)? }))
}

/// `parseSetMessagePinned(value)`.
fn parse_set(value: &Value) -> AgentResult<SetPinnedInput> {
    let object: &Map<String, Value> = value
        .as_object()
        .filter(|object| object.get("pinned").is_some_and(Value::is_boolean))
        .ok_or_else(|| AgentError::invalid("Invalid pinned."))?;
    let agent_id = require_string(object.get("agentId"), "agentId", IDENTIFIER_LIMIT)?;
    let task_id = match object.get("taskId") {
        None => None,
        task_id => Some(require_string(task_id, "taskId", IDENTIFIER_LIMIT)?),
    };
    Ok(SetPinnedInput {
        agent_id,
        task_id,
        message_id: require_string(object.get("messageId"), "messageId", IDENTIFIER_LIMIT)?,
        pinned: object.get("pinned").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn channel<T: Send + 'static>(
    registry: &mut Registry,
    host: &Arc<AgentHost>,
    method: &'static str,
    decode: fn(&Value) -> AgentResult<T>,
    work: fn(&Arc<AgentHost>, T) -> AgentResult<Value>,
) {
    let host = Arc::clone(host);
    registry.register(method, move |call| {
        let host = Arc::clone(&host);
        async move {
            host.remember(&call);
            let payload = scoped_payload(&call.params)?;
            let input = decode(&payload)?;
            let value = host.run(move |host| async move { work(&host, input) }).await??;
            Ok(value)
        }
    });
}

pub fn register(registry: &mut Registry, host: &Arc<AgentHost>) {
    channel(registry, host, LIST_PINNED_MESSAGES, agent_id, |host, agent_id| list(host, &agent_id));
    channel(registry, host, SET_MESSAGE_PINNED, parse_set, |host, input| {
        set(host, &input, &json!({ "kind": "person", "sender": null }))
    });
}
