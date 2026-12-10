//! `MessageDeletion` (`src/backend/agent/message-deletion.ts`), `AgentService.deleteConversationMessage` and the
//! channel `agent:delete-conversation-message` (`runMessageDelete` of `src/main/message-delete-refusal.ts`: a refusal
//! is a `MessageDeleteRefusedError`, a plain error with the refusal's text).
//!
//! Owner: AGENT-STORE (REV-THREADS' part while it is away).
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use crate::request::{object, require_string};
use codebot_db::conversation_queries;
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// `MESSAGE_DELETED_EVENT`.
const MESSAGE_DELETED_EVENT: &str = "conversation.message-deleted";

/// `INPUT_LIMITS.identifier`.
const IDENTIFIER_LIMIT: usize = 128;

/// `MessageDeleteRefused.reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NotFound,
    Forbidden,
    Busy,
}

impl Refusal {
    /// `new MessageDeleteRefusedError(reason)`.
    pub fn error(self) -> AgentError {
        AgentError::text(match self {
            Refusal::NotFound => "error.backend.messageDeleteNotFound",
            Refusal::Busy => "error.backend.messageDeleteBusy",
            Refusal::Forbidden => "error.backend.messageDeleteForbidden",
        })
    }
}

/// `MessageDeleteAccess`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Access<'a> {
    pub member_id: Option<&'a str>,
    pub delete_any: bool,
}

/// `DeleteConversationMessageInput`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteInput {
    pub agent_id: String,
    pub message_id: String,
    pub task_id: Option<String>,
}

/// `parseDeleteConversationMessage`.
pub fn parse(value: &Value) -> AgentResult<DeleteInput> {
    let Some(value) = object(value) else {
        return Err(AgentError::invalid("Invalid message delete request."));
    };
    let agent_id = require_string(value.get("agentId"), "agentId", IDENTIFIER_LIMIT)?;
    let message_id = require_string(value.get("messageId"), "messageId", IDENTIFIER_LIMIT)?;
    let task_id = match value.get("taskId") {
        None => None,
        Some(task) => Some(require_string(Some(task), "taskId", IDENTIFIER_LIMIT)?),
    };
    Ok(DeleteInput { agent_id, message_id, task_id })
}

/// A failure of the deletion: a refusal, or a failure of the stored state.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    Refused(Refusal),
    Failed(AgentError),
}

impl From<AgentError> for Failure {
    fn from(error: AgentError) -> Self {
        Failure::Failed(error)
    }
}

impl Failure {
    /// The error that `runMessageDelete` throws.
    pub fn into_error(self) -> AgentError {
        match self {
            Failure::Refused(refusal) => refusal.error(),
            Failure::Failed(error) => error,
        }
    }
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `DeletionTarget`.
struct Target {
    agent_id: String,
    thread_id: String,
    task_id: Option<String>,
    snapshot: Value,
    message: Value,
}

/// `conversation.ensureSnapshot(agentId, threadId)`.
fn ensure_snapshot(host: &Arc<AgentHost>, agent_id: &str, thread_id: &str) -> AgentResult<Value> {
    host.conversation()
        .with(host, |runtime| runtime.ensure_snapshot(agent_id, Some(thread_id)))
        .and_then(|snapshot| snapshot)
        .map_err(AgentError::new)
}

/// `#target(input)`: the agent, the chat (its main chat or the task's) and the message (in the live chat, else in the
/// database).
fn target(host: &Arc<AgentHost>, input: &DeleteInput) -> AgentResult<Option<Target>> {
    let Some(agent) = host.store()?.get(&input.agent_id) else { return Ok(None) };
    let agent_id = crate::store::agent::id(&agent).to_string();
    let snapshot = match &input.task_id {
        Some(task_id) => {
            if !crate::threads::tasks::has(host, &agent_id, task_id)? {
                return Ok(None);
            }
            crate::threads::tasks::read(host, &agent_id, task_id)?
        }
        None => {
            let Some(thread) = agent.get("threadId").and_then(Value::as_str).filter(|thread| !thread.is_empty()) else {
                return Ok(None);
            };
            ensure_snapshot(host, &agent_id, thread)?
        }
    };
    let Some(thread_id) = field(&snapshot, "threadId").filter(|thread| !thread.is_empty()).map(str::to_string) else {
        return Ok(None);
    };
    let live = snapshot
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|messages| messages.iter().find(|message| field(message, "id") == Some(&input.message_id)).cloned());
    let message = match live {
        Some(message) => Some(message),
        None => {
            let ids = [input.message_id.clone()];
            let stored = host.store()?.database().with(|db| {
                conversation_queries::read_conversation_messages(db.connection(), &agent_id, Some(&thread_id), &ids)
            })?;
            stored.into_iter().next()
        }
    };
    Ok(message.map(|message| Target { agent_id, thread_id, task_id: input.task_id.clone(), snapshot, message }))
}

/// `isActiveStatus(status)`.
fn is_active_status(status: Option<&str>) -> bool {
    matches!(status, Some("queued" | "starting" | "running"))
}

/// `sentBy(message, memberId)`.
fn sent_by(message: &Value, member_id: Option<&str>) -> bool {
    let sender = message.get("senderMember").and_then(|member| field(member, "id"));
    field(message, "author") == Some("user") && field(message, "source") != Some("routine") && sender == member_id
}

/// `#busy(snapshot, message)`.
fn busy(host: &Arc<AgentHost>, snapshot: &Value, message: &Value) -> AgentResult<bool> {
    if field(message, "status") == Some("streaming") {
        return Ok(true);
    }
    if let Some(active) = field(snapshot, "activeTurnId")
        && field(message, "turnId") == Some(active)
    {
        return Ok(true);
    }
    if message.get("delivery").is_some_and(|delivery| is_active_status(field(delivery, "status"))) {
        return Ok(true);
    }
    let id = field(message, "id").unwrap_or_default();
    let delivery = host.mailbox().with(|mailbox| mailbox.get_delivery(id))?;
    Ok(delivery.as_ref().and_then(|context| context.get("delivery")).is_some_and(|delivery| is_active_status(field(delivery, "status"))))
}

/// `MessageDeletion.delete(input, access)`.
pub async fn delete(host: &Arc<AgentHost>, input: &DeleteInput, access: Access<'_>) -> Result<(), Failure> {
    let Some(target) = target(host, input)? else { return Err(Failure::Refused(Refusal::NotFound)) };
    let Target { agent_id, thread_id, task_id, snapshot, message } = target;
    if !access.delete_any && !sent_by(&message, access.member_id) {
        return Err(Failure::Refused(Refusal::Forbidden));
    }
    if busy(host, &snapshot, &message)? {
        return Err(Failure::Refused(Refusal::Busy));
    }
    let message_id = field(&message, "id").unwrap_or_default().to_string();
    let mailbox = host.mailbox().delete_shown_message(&agent_id, &message_id, crate::mailbox::Io::Spawn).await?;
    if mailbox == "busy" {
        return Err(Failure::Refused(Refusal::Busy));
    }
    let current = match &task_id {
        Some(task_id) => crate::threads::tasks::read(host, &agent_id, task_id)?,
        None => ensure_snapshot(host, &agent_id, &thread_id)?,
    };
    let active_turn = if field(&current, "threadId") == Some(&thread_id) {
        current.get("activeTurnId").cloned().unwrap_or(Value::Null)
    } else {
        let stored = host
            .store()?
            .database()
            .with(|db| conversation_queries::read_active_turn_id(db.connection(), &agent_id, Some(&thread_id)))?;
        stored.map_or(Value::Null, Value::String)
    };
    let mut changes = Map::new();
    changes.insert("agentId".into(), json!(agent_id));
    changes.insert("threadId".into(), json!(thread_id));
    changes.insert("activeTurnId".into(), active_turn);
    changes.insert("changedMessages".into(), json!([]));
    changes.insert("deletedMessageIds".into(), json!([message_id]));
    changes.insert("eventType".into(), json!(MESSAGE_DELETED_EVENT));
    changes.insert("detail".into(), json!({ "messageId": message_id }));
    let revision =
        host.store()?.database().with(|db| crate::ports::database::persist_conversation_changes(db, &changes))?;
    host.conversation()
        .with(host, |runtime| -> Result<(), String> {
            if let Some(mut published) = runtime.forget_deleted_message(&agent_id, &thread_id, &message_id, revision)? {
                runtime.publish_conversation(&mut published, None)?;
            }
            Ok(())
        })
        .and_then(|done| done)
        .map_err(AgentError::new)?;
    if task_id.is_some() {
        crate::threads::tasks::changed(host, &agent_id)?;
    }
    Ok(())
}

/// `AgentService.deleteConversationMessage(input, access)`: the deletion, then the pins learn that messages went.
pub async fn delete_conversation_message(host: &Arc<AgentHost>, input: &DeleteInput, access: Access<'_>) -> Result<(), Failure> {
    delete(host, input, access).await?;
    crate::pins::messages_deleted(host, &input.agent_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_decoder_keeps_electrons_texts() {
        assert_eq!(parse(&json!(null)).unwrap_err().message, "Invalid message delete request.");
        assert_eq!(parse(&json!({ "agentId": "a" })).unwrap_err().message, "messageId is required.");
        let input = parse(&json!({ "agentId": "a", "messageId": "m", "taskId": "t" })).unwrap();
        assert_eq!(input.task_id.as_deref(), Some("t"));
        assert_eq!(parse(&json!({ "agentId": "a", "messageId": "m", "taskId": 1 })).unwrap_err().message, "taskId is required.");
    }

    #[test]
    fn only_the_sender_may_delete_without_delete_any() {
        let message = json!({ "author": "user", "source": "app", "senderMember": { "id": "m1" } });
        assert!(sent_by(&message, Some("m1")));
        assert!(!sent_by(&message, Some("m2")));
        assert!(!sent_by(&json!({ "author": "user", "source": "routine" }), None));
        assert!(sent_by(&json!({ "author": "user", "source": "app" }), None));
        assert!(!sent_by(&json!({ "author": "agent" }), None));
    }
}
