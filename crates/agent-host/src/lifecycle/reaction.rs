//! `agent:set-message-reaction`: `parseMessageReaction` (`src/main/ipc/agent-inputs.ts`) and
//! `AgentService.setMessageReaction(input, sender)` (`src/backend/agent-service.ts`). The person's reaction on a chat
//! message is saved in the mailbox; a new reaction on a finished answer of the agent is also sent to the agent as a
//! reply to that message (`#sendUserMessage`, RT-WIRE3's `delivery::send_message`). When that send fails, the
//! reaction before goes back.
//!
//! Owner: AGENT-STORE.
use codebot_runtime::conversation_runtime::Target;
use crate::delivery::{SendMessageInput, send_message};
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use crate::request::{IDENTIFIER_LIMIT, object, require_string};
use codebot_db::conversation_queries;
use serde_json::{Value, json};
use std::sync::Arc;

/// `SetMessageReactionInput`.
#[derive(Debug, Clone, PartialEq)]
pub struct ReactionInput {
    pub agent_id: String,
    pub message_id: String,
    /// `null` takes the reaction away.
    pub emoji: Option<String>,
}

/// `parseMessageReaction(value)`. A missing `emoji` is not `null`: it is refused like a word that is no emoji.
pub fn parse(value: &Value) -> AgentResult<ReactionInput> {
    let Some(input) = object(value) else { return Err(AgentError::new("Invalid message reaction request.")) };
    let emoji = match input.get("emoji") {
        Some(Value::Null) => None,
        emoji if codebot_db::validators::is_message_reaction(emoji) => emoji.and_then(Value::as_str).map(str::to_string),
        _ => return Err(AgentError::new("Invalid message reaction.")),
    };
    Ok(ReactionInput {
        agent_id: require_string(input.get("agentId"), "agentId", IDENTIFIER_LIMIT)?,
        message_id: require_string(input.get("messageId"), "messageId", IDENTIFIER_LIMIT)?,
        emoji,
    })
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn has_message(snapshot: &Value, message_id: &str) -> bool {
    message_in(snapshot, message_id).is_some()
}

fn message_in<'a>(snapshot: &'a Value, message_id: &str) -> Option<&'a Value> {
    snapshot.get("messages").and_then(Value::as_array)?.iter().find(|message| field(message, "id") == Some(message_id))
}

/// `conversation.ensureSnapshot(agentId, threadId)`: the live chat (a copy).
fn ensure_snapshot(host: &Arc<AgentHost>, agent_id: &str, thread_id: Option<&str>) -> AgentResult<Value> {
    host.conversation()
        .with(host, |runtime| runtime.ensure_snapshot(agent_id, thread_id))
        .and_then(|snapshot| snapshot)
        .map_err(AgentError::new)
}

/// Writes a changed copy back into the live chat (TS changes the live snapshot object itself).
fn put_back(host: &Arc<AgentHost>, agent_id: &str, snapshot: &Value) -> AgentResult<()> {
    let copy = snapshot.clone();
    host.conversation()
        .with(host, |runtime| runtime.edit_snapshot(&Target::Agent(agent_id.to_string()), |live| *live = copy))
        .map(|_| ())
        .map_err(AgentError::new)
}

/// `saveReaction(emoji)`: `mailbox.setReaction(agentId, messageId, { kind: "user" }, emoji)`, then
/// `mailboxSync.syncMailboxMessages(snapshot)` and `conversation.emitConversation(snapshot)`.
fn save_reaction(host: &Arc<AgentHost>, agent_id: &str, thread_id: Option<&str>, message_id: &str, emoji: Option<&str>) -> AgentResult<()> {
    host.mailbox().with(|mailbox| mailbox.set_reaction(agent_id, message_id, &json!({ "kind": "user" }), emoji))?;
    let mut snapshot = ensure_snapshot(host, agent_id, thread_id)?;
    crate::mailbox::sync::sync_mailbox_messages(host, &mut snapshot);
    put_back(host, agent_id, &snapshot)?;
    host.conversation()
        .with(host, |runtime| runtime.emit_conversation(&Target::Agent(agent_id.to_string()), None, None))
        .and_then(|emitted| emitted)
        .map_err(AgentError::new)
}

/// `AgentService.setMessageReaction(input, sender)`.
pub async fn set_message_reaction(host: &Arc<AgentHost>, input: &ReactionInput, sender: Option<Value>) -> AgentResult<()> {
    let agent = host.store()?.existing(&input.agent_id)?;
    let agent_id = crate::store::agent::id(&agent).to_string();
    let thread_id = agent.get("threadId").and_then(Value::as_str).filter(|thread| !thread.is_empty()).map(str::to_string);
    let mut snapshot = ensure_snapshot(host, &agent_id, thread_id.as_deref())?;
    if !has_message(&snapshot, &input.message_id) {
        let ids = [input.message_id.clone()];
        let stored = host.store()?.database().with(|db| {
            conversation_queries::read_conversation_messages(db.connection(), &agent_id, thread_id.as_deref(), &ids)
        })?;
        if let Some(message) = stored.into_iter().next()
            && let Some(messages) = snapshot.get_mut("messages").and_then(Value::as_array_mut)
        {
            messages.push(message);
            put_back(host, &agent_id, &snapshot)?;
        }
    }
    let Some(message) = message_in(&snapshot, &input.message_id) else {
        return Err(AgentError::text("error.agent.messageUnavailable"));
    };
    let previous = host.mailbox().with(|mailbox| mailbox.reaction_for(&agent_id, &input.message_id, None));
    let finished_answer = field(message, "author") == Some("assistant") && field(message, "status") == Some("completed");
    let answer = input.emoji.clone().filter(|emoji| finished_answer && previous.as_deref() != Some(emoji.as_str()));
    save_reaction(host, &agent_id, thread_id.as_deref(), &input.message_id, input.emoji.as_deref())?;
    let Some(answer) = answer else { return Ok(()) };
    let send = SendMessageInput {
        agent_id: agent_id.clone(),
        text: answer,
        reply_to_message_id: Some(input.message_id.clone()),
        ..SendMessageInput::default()
    };
    if let Err(error) = send_message(host, send, sender, None, false).await {
        // `Effect.tapError(() => saveReaction(previous).pipe(Effect.ignore))`.
        let _ = save_reaction(host, &agent_id, thread_id.as_deref(), &input.message_id, previous.as_deref());
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(result: AgentResult<ReactionInput>) -> String {
        result.unwrap_err().message
    }

    #[test]
    fn the_parser_takes_one_emoji_or_null() {
        let input = parse(&json!({ "agentId": "a1", "messageId": "m1", "emoji": "👍" })).unwrap();
        assert_eq!(input, ReactionInput { agent_id: "a1".into(), message_id: "m1".into(), emoji: Some("👍".into()) });
        assert_eq!(parse(&json!({ "agentId": "a1", "messageId": "m1", "emoji": null })).unwrap().emoji, None);
        assert_eq!(parse(&json!({ "agentId": "a1", "messageId": "m1", "emoji": "❤️" })).unwrap().emoji.as_deref(), Some("❤️"));
        assert_eq!(message(parse(&json!({ "agentId": "a1", "messageId": "m1" }))), "Invalid message reaction.");
        assert_eq!(message(parse(&json!({ "agentId": "a1", "messageId": "m1", "emoji": "👍👍" }))), "Invalid message reaction.");
        assert_eq!(message(parse(&json!({ "agentId": "a1", "messageId": "m1", "emoji": "ok" }))), "Invalid message reaction.");
        assert_eq!(message(parse(&json!({ "messageId": "m1", "emoji": "👍" }))), "agentId is required.");
        assert_eq!(message(parse(&json!({ "agentId": "a1", "messageId": " ", "emoji": "👍" }))), "messageId is required.");
        assert_eq!(message(parse(&json!("a1"))), "Invalid message reaction request.");
    }
}
