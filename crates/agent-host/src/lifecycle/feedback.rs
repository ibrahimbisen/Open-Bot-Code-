//! `agent:withdraw-feedback`: `parseWithdrawFeedback` (`src/main/ipc/agent-inputs.ts`),
//! `AgentService.withdrawFeedback(input)` and `FeedbackWithdrawal` (`src/backend/agent/feedback-withdrawal.ts`), with
//! `feedbackSentIssue` and the item types of `packages/contracts/src/feedback.ts`.
//!
//! The person removes a report that the agent sent (its "sent" card in the chat). The account service client is the
//! runtime's [`AgentFeedback`]; whoever wires the feedback tools sets it with `host.lifecycle().set_feedback(..)`.
//! Without one, the report counts as signed out, as in TypeScript when `feedback` is `null`. After a removal, every
//! "sent" card of the report in that thread (live and stored) becomes a "removed" card.
//!
//! Owner: AGENT-STORE.
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use crate::request::{IDENTIFIER_LIMIT, object, require_string};
use crate::texts::{Param, text_with};
use crate::threads::tasks;
use codebot_db::conversation_queries;
use codebot_runtime::tools::net::feedback::WithdrawResult;
use serde_json::{Value, json};
use std::sync::Arc;

pub use codebot_runtime::tools::net::feedback::AgentFeedback;

const SENT_PREFIX: &str = "feedback-sent:";
const WITHDRAWN_PREFIX: &str = "feedback-withdrawn:";
const WITHDRAWN_EVENT: &str = "feedback.withdrawn";
/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// `WithdrawFeedbackInput`.
#[derive(Debug, Clone, PartialEq)]
pub struct WithdrawInput {
    pub agent_id: String,
    pub message_id: String,
}

/// `parseWithdrawFeedback(value)`.
pub fn parse(value: &Value) -> AgentResult<WithdrawInput> {
    let Some(input) = object(value) else { return Err(AgentError::new("Invalid feedback withdraw request.")) };
    Ok(WithdrawInput {
        agent_id: require_string(input.get("agentId"), "agentId", IDENTIFIER_LIMIT)?,
        message_id: require_string(input.get("messageId"), "messageId", IDENTIFIER_LIMIT)?,
    })
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `feedbackSentIssue(message)`: the issue number of a card the app wrote, and whether the report is removed.
pub fn feedback_sent_issue(message: &Value) -> Option<(i64, bool)> {
    let made_by_app = field(message, "author") == Some("system")
        && field(message, "source") == Some("system")
        && field(message, "status") == Some("completed");
    if !made_by_app {
        return None;
    }
    let item_type = field(message, "itemType").unwrap_or("");
    let (digits, withdrawn) = match (item_type.strip_prefix(WITHDRAWN_PREFIX), item_type.strip_prefix(SENT_PREFIX)) {
        (Some(digits), _) => (digits, true),
        (None, Some(digits)) => (digits, false),
        (None, None) => return None,
    };
    // `/^[1-9][0-9]{0,15}$/u` and `Number.isSafeInteger`.
    let bytes = digits.as_bytes();
    let well_formed = (1..=16).contains(&bytes.len())
        && bytes[0] != b'0'
        && bytes.iter().all(u8::is_ascii_digit);
    let number = digits.parse::<i64>().ok().filter(|number| well_formed && *number <= MAX_SAFE_INTEGER)?;
    Some((number, withdrawn))
}

/// `FeedbackWithdrawResult.status`.
fn status_of(result: &WithdrawResult) -> &'static str {
    match result {
        WithdrawResult::Withdrawn => "withdrawn",
        WithdrawResult::SignedOut => "signedOut",
        WithdrawResult::NotYours => "notYours",
        WithdrawResult::Unavailable => "unavailable",
        WithdrawResult::Moved => "moved",
        WithdrawResult::Limited { .. } => "limited",
    }
}

/// `cardTitle(text)`: the report's title in a "sent" card.
fn card_title(text: &str) -> &str {
    let prefix = text_with("status.agent.feedbackSent", &[("title", Param::Text(""))]);
    text.strip_prefix(prefix.as_str()).unwrap_or(text)
}

/// The "removed" card of a "sent" card (`{ ...message, itemType, text }`).
fn removed(message: &Value, number: i64) -> Value {
    let mut next = message.clone();
    let title = card_title(field(message, "text").unwrap_or_default()).to_string();
    next["itemType"] = Value::String(format!("{WITHDRAWN_PREFIX}{number}"));
    next["text"] = Value::String(text_with("status.agent.feedbackWithdrawn", &[("title", Param::Text(&title))]));
    next
}

fn ensure_snapshot(host: &Arc<AgentHost>, agent_id: &str, thread_id: &str) -> AgentResult<Value> {
    host.conversation()
        .with(host, |runtime| runtime.ensure_snapshot(agent_id, Some(thread_id)))
        .and_then(|snapshot| snapshot)
        .map_err(AgentError::new)
}

/// `#target(input)`: the thread and the card (live first, else stored).
fn target(host: &Arc<AgentHost>, input: &WithdrawInput) -> AgentResult<Option<(String, Value)>> {
    let store = host.store()?;
    let agent = store.list().into_iter().find(|agent| crate::store::agent::id(agent) == input.agent_id);
    // `if (!agent?.threadId) return null`.
    let main_thread = agent.as_ref().and_then(|agent| agent.get("threadId")).and_then(Value::as_str).unwrap_or_default();
    if main_thread.is_empty() {
        return Ok(None);
    }
    let snapshot = ensure_snapshot(host, &input.agent_id, main_thread)?;
    let Some(thread_id) = field(&snapshot, "threadId").filter(|thread| !thread.is_empty()).map(str::to_string) else {
        return Ok(None);
    };
    let live = snapshot
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|messages| messages.iter().find(|message| field(message, "id") == Some(input.message_id.as_str())))
        .cloned();
    let message = match live {
        Some(message) => Some(message),
        None => {
            let ids = [input.message_id.clone()];
            store
                .database()
                .with(|db| {
                    conversation_queries::read_conversation_messages(db.connection(), &input.agent_id, Some(&thread_id), &ids)
                })?
                .into_iter()
                .next()
        }
    };
    Ok(message.map(|message| (thread_id, message)))
}

/// `withdrawCard(input)` as `withdrawFeedback` answers it: `{ status }`.
pub async fn withdraw_card(host: &Arc<AgentHost>, input: &WithdrawInput) -> AgentResult<Value> {
    let target = target(host, input)?;
    let issue = target.as_ref().and_then(|(_, message)| feedback_sent_issue(message));
    let (Some((thread_id, card)), Some((number, withdrawn))) = (target, issue) else {
        return Ok(json!({ "status": "notFound" }));
    };
    if withdrawn {
        return Ok(json!({ "status": "withdrawn" }));
    }
    let status = withdraw(host, &input.agent_id, &thread_id, number, Some(&card)).await?;
    Ok(json!({ "status": status }))
}

/// `FeedbackWithdrawal.withdraw(agentId, threadId, number, card)`: the account service removes the report, then the
/// cards change (a failure there is logged).
pub async fn withdraw(
    host: &Arc<AgentHost>,
    agent_id: &str,
    thread_id: &str,
    number: i64,
    card: Option<&Value>,
) -> AgentResult<&'static str> {
    let Some(feedback) = host.lifecycle().feedback() else { return Ok("signedOut") };
    let result = feedback.withdraw(number).await.map_err(|error| AgentError::new(error.message()))?;
    if result == WithdrawResult::Withdrawn
        && let Err(error) = mark_withdrawn(host, agent_id, thread_id, number, card)
    {
        tracing::warn!(error = %error.message, "The card of a removed report was not updated.");
    }
    Ok(status_of(&result))
}

/// The open task whose thread this is (`tasks.openTaskIds(agentId).find(...)`).
fn task_of_thread(host: &Arc<AgentHost>, agent_id: &str, thread_id: &str) -> AgentResult<Option<String>> {
    for task_id in tasks::open_task_ids(host, agent_id)? {
        if tasks::thread_id(host, &task_id)?.as_deref() == Some(thread_id) {
            return Ok(Some(task_id));
        }
    }
    Ok(None)
}

/// `#markWithdrawn(agentId, threadId, number, card)`: every "sent" card of report `number` in the thread becomes a
/// "removed" card (live and stored). The tool router's `mark_feedback_withdrawn` hook is the same step.
pub fn mark_withdrawn(host: &Arc<AgentHost>, agent_id: &str, thread_id: &str, number: i64, card: Option<&Value>) -> AgentResult<()> {
    let task_id = task_of_thread(host, agent_id, thread_id)?;
    let mut snapshot = match &task_id {
        Some(task_id) => tasks::read(host, agent_id, task_id)?,
        None => ensure_snapshot(host, agent_id, thread_id)?,
    };
    let loaded = field(&snapshot, "threadId") == Some(thread_id);
    let mut changed: Vec<Value> = Vec::new();
    if loaded && let Some(messages) = snapshot.get_mut("messages").and_then(Value::as_array_mut) {
        for message in messages.iter_mut() {
            if feedback_sent_issue(message) == Some((number, false)) {
                *message = removed(message, number);
                changed.push(message.clone());
            }
        }
    }
    let store = host.store()?;
    let item_type = format!("{SENT_PREFIX}{number}");
    let stored = store
        .database()
        .with(|db| conversation_queries::read_messages_of_item_type(db.connection(), agent_id, thread_id, &item_type))?;
    for message in card.into_iter().cloned().chain(stored) {
        let known = changed.iter().any(|candidate| candidate.get("id") == message.get("id"));
        if !known && feedback_sent_issue(&message).is_some_and(|(_, withdrawn)| !withdrawn) {
            changed.push(removed(&message, number));
        }
    }
    if changed.is_empty() {
        return Ok(());
    }
    let active_turn_id = if loaded {
        snapshot.get("activeTurnId").cloned().unwrap_or(Value::Null)
    } else {
        let page = store.database().with(|db| {
            conversation_queries::read_conversation_page(
                db.connection(),
                agent_id,
                Some(thread_id),
                &json!({ "type": "latest" }),
                1,
                &json!({}),
            )
        })?;
        page.get("activeTurnId").cloned().unwrap_or(Value::Null)
    };
    let changes = json!({
        "agentId": agent_id,
        "threadId": thread_id,
        "activeTurnId": active_turn_id,
        "changedMessages": changed,
        "eventType": WITHDRAWN_EVENT,
        "detail": {},
    });
    // `database.persistConversationChanges`: a new command id and activity id, as the TS writer gives.
    let changes = changes.as_object().cloned().unwrap_or_default();
    let revision = store.database().with(|db| crate::ports::database::persist_conversation_changes(db, &changes))?;
    if loaded {
        snapshot["revision"] = json!(revision);
        host.conversation()
            .with(host, |runtime| {
                runtime.set_snapshot(agent_id, &snapshot);
                runtime.publish_conversation(&mut snapshot, None)
            })
            .and_then(|published| published)
            .map_err(AgentError::new)?;
    }
    if task_id.is_some() {
        tasks::changed(host, agent_id)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(item_type: &str) -> Value {
        json!({ "id": "m1", "author": "system", "source": "system", "status": "completed", "itemType": item_type, "text": "x" })
    }

    #[test]
    fn a_sent_card_carries_its_issue_number() {
        assert_eq!(feedback_sent_issue(&card("feedback-sent:42")), Some((42, false)));
        assert_eq!(feedback_sent_issue(&card("feedback-withdrawn:7")), Some((7, true)));
        assert_eq!(feedback_sent_issue(&card("feedback-sent:9007199254740991")), Some((MAX_SAFE_INTEGER, false)));
        for item_type in ["feedback-sent:0", "feedback-sent:07", "feedback-sent:", "feedback-sent:1e3", "feedback-sent:9007199254740992", "other:1"] {
            assert_eq!(feedback_sent_issue(&card(item_type)), None, "{item_type}");
        }
        let mut by_agent = card("feedback-sent:42");
        by_agent["author"] = json!("assistant");
        assert_eq!(feedback_sent_issue(&by_agent), None);
    }

    #[test]
    fn a_removed_card_keeps_the_title() {
        let sent = text_with("status.agent.feedbackSent", &[("title", Param::Text("Crash on start"))]);
        let mut message = card("feedback-sent:42");
        message["text"] = json!(sent);
        let next = removed(&message, 42);
        assert_eq!(next["itemType"], "feedback-withdrawn:42");
        assert_eq!(next["text"], text_with("status.agent.feedbackWithdrawn", &[("title", Param::Text("Crash on start"))]));
    }

    #[test]
    fn the_parser_wants_an_agent_and_a_message() {
        assert_eq!(parse(&json!({ "agentId": "a1", "messageId": "m1" })).unwrap().message_id, "m1");
        assert_eq!(parse(&json!(null)).unwrap_err().message, "Invalid feedback withdraw request.");
        assert_eq!(parse(&json!({ "agentId": "a1" })).unwrap_err().message, "messageId is required.");
    }
}
