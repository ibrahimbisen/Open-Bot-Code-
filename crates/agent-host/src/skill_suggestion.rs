//! `agent:save-skill-suggestion` (GAPS2): `AgentService.saveSkillSuggestion(input)` and the checks of
//! `MemoryReview.saveSuggestion` (`src/backend/agent/memory-review.ts`) that come before the model call, with
//! `skillSuggestionTarget` (`packages/contracts/src/skill-suggestion-events.ts`), `skillConversationEvent` and
//! `skillSuggestionSaved` (`src/backend/agent/skill-suggestion.ts`).
//!
//! Not ported: the learning itself (`#learn`: a background model reads the chat and the skill learner writes the
//! skill). Rust has no skill learner and CodeBot makes no model call here, so a suggestion that is not saved yet
//! answers `{ saved: false }` (the TS answer when the learning fails). A suggestion whose skill the chat shows is
//! answered `{ saved: true }`, as in TS.
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use crate::request::scoped_payload;
use codebot_bridge::server::Registry;
use codebot_runtime::memory::review::MEMORY_REVIEW_MESSAGES;
use codebot_runtime::memory_review::is_local_library_skill;
use serde_json::{Value, json};
use std::sync::Arc;

pub const SAVE_SKILL_SUGGESTION: &str = "agent:save-skill-suggestion";
pub const METHODS: &[&str] = &[SAVE_SKILL_SUGGESTION];

const SUGGESTION_PREFIX: &str = "skill-suggestion:";
const EVENT_PREFIX: &str = "skill-event:";
const IDENTIFIER_LIMIT: usize = 128;

/// `SkillSuggestionTarget`: `create`, or `update` of a skill.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Create,
    Update(String),
}

fn text<'a>(message: &'a Value, key: &str) -> Option<&'a str> {
    message.get(key).and_then(Value::as_str)
}

fn is_identifier(value: &str) -> bool {
    !value.is_empty() && value.encode_utf16().count() <= IDENTIFIER_LIMIT
}

fn is_system(message: &Value) -> bool {
    text(message, "author") == Some("system") && text(message, "source") == Some("system")
}

/// `parseSaveSkillSuggestion(value)`: `(agentId, messageId)`.
pub fn parse(value: &Value) -> AgentResult<(String, String)> {
    let id = |key: &str| value.get(key).and_then(Value::as_str).filter(|id| is_identifier(id)).map(str::to_string);
    match (value.is_object(), id("agentId"), id("messageId")) {
        (true, Some(agent_id), Some(message_id)) => Ok((agent_id, message_id)),
        _ => Err(AgentError::invalid("Invalid skill suggestion.")),
    }
}

/// `skillSuggestionTarget(message)`.
pub fn suggestion_target(message: &Value) -> Option<Target> {
    if !is_system(message) {
        return None;
    }
    let rest = text(message, "itemType")?.strip_prefix(SUGGESTION_PREFIX)?;
    if rest == "create" {
        return Some(Target::Create);
    }
    let skill_id = rest.strip_prefix("update:")?;
    (is_identifier(skill_id) && is_local_library_skill(skill_id)).then(|| Target::Update(skill_id.to_string()))
}

/// `skillConversationEvent(message)`: `(action, skillId, skillName)`.
fn conversation_event(message: &Value) -> Option<(&str, &str, &str)> {
    if !is_system(message) || text(message, "status") != Some("completed") {
        return None;
    }
    let rest = text(message, "itemType")?.strip_prefix(EVENT_PREFIX)?;
    let parts: Vec<&str> = rest.split(':').collect();
    let [action, skill_id, version] = parts[..] else { return None };
    let revision: f64 = version.parse().ok()?;
    let name = codebot_runtime::js_text::js_trim(text(message, "text").unwrap_or_default());
    let valid_revision = revision.fract() == 0.0 && (1.0..=9_007_199_254_740_991.0).contains(&revision);
    (matches!(action, "created" | "revised" | "installed")
        && is_identifier(skill_id)
        && valid_revision
        && format!("{revision}") == version
        && !name.is_empty()
        && name.encode_utf16().count() <= 1000)
        .then_some((action, skill_id, name))
}

fn same_name(a: &str, b: Option<&str>) -> bool {
    let lower = |text: &str| codebot_runtime::js_text::js_trim(text).to_lowercase();
    b.is_some_and(|b| lower(a) == lower(b))
}

/// `skillSuggestionSaved(messages, index)`.
pub fn suggestion_saved(messages: &[Value], index: usize) -> bool {
    let Some(suggestion) = messages.get(index) else { return false };
    let Some(target) = suggestion_target(suggestion) else { return false };
    let name = suggestion.pointer("/skillSuggestion/name").and_then(Value::as_str);
    let mut answers = 0;
    for later in &messages[index + 1..] {
        if text(later, "author") == Some("user") {
            answers += 1;
        }
        let Some((action, skill_id, skill_name)) = conversation_event(later) else { continue };
        let saved = match &target {
            Target::Update(wanted) => skill_id == wanted,
            Target::Create => action == "created" && (answers == 1 || same_name(skill_name, name)),
        };
        if saved {
            return true;
        }
    }
    false
}

/// What `MemoryReview.#saveSuggestion` decides before it asks a model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Decision {
    /// The answer is known.
    Saved(bool),
    /// The skill is to be learned from the chat (not ported: answered `false`).
    Learn,
}

/// The checks of `#saveSuggestion` on the chat: the message must be a named suggestion; one that the chat shows as
/// saved is `true`.
pub fn decide(messages: &[Value], message_id: &str) -> Decision {
    let Some(index) = messages.iter().position(|message| text(message, "id") == Some(message_id)) else {
        return Decision::Saved(false);
    };
    let message = &messages[index];
    let named = message.pointer("/skillSuggestion/name").and_then(Value::as_str).is_some_and(|name| !name.is_empty());
    if suggestion_target(message).is_none() || !named {
        return Decision::Saved(false);
    }
    if suggestion_saved(messages, index) { Decision::Saved(true) } else { Decision::Learn }
}

/// `options.chat(agentId, null)`: the chat without the running turn, the latest `MEMORY_REVIEW_MESSAGES`.
fn chat(host: &Arc<AgentHost>, agent_id: &str) -> Vec<Value> {
    let Ok(snapshot) = crate::conversation::read(host, agent_id) else { return Vec::new() };
    let active = snapshot.get("activeTurnId").and_then(Value::as_str).map(str::to_string);
    let mut messages: Vec<Value> = snapshot
        .get("messages")
        .and_then(Value::as_array)
        .map(|all| {
            all.iter().filter(|m| active.is_none() || text(m, "turnId") != active.as_deref()).cloned().collect()
        })
        .unwrap_or_default();
    if messages.len() > MEMORY_REVIEW_MESSAGES {
        messages.drain(..messages.len() - MEMORY_REVIEW_MESSAGES);
    }
    messages
}

/// `AgentService.saveSkillSuggestion(input)`.
pub fn save_skill_suggestion(host: &Arc<AgentHost>, agent_id: &str, message_id: &str) -> AgentResult<Value> {
    let listed = crate::lifecycle::list_agents(host)?.iter().any(|agent| crate::store::agent::id(agent) == agent_id);
    if !listed || host.is_stopping() {
        return Ok(json!({ "saved": false }));
    }
    let saved = match decide(&chat(host, agent_id), message_id) {
        Decision::Saved(saved) => saved,
        Decision::Learn => {
            tracing::debug!("The skill of a suggestion is not learned: the skill learner has no Rust part yet.");
            false
        }
    };
    Ok(json!({ "saved": saved }))
}

pub fn register(registry: &mut Registry, host: &Arc<AgentHost>) {
    let host = Arc::clone(host);
    registry.register(SAVE_SKILL_SUGGESTION, move |call| {
        let host = Arc::clone(&host);
        async move {
            host.remember(&call);
            let (agent_id, message_id) = parse(&scoped_payload(&call.params)?)?;
            Ok(host.run(move |host| async move { save_skill_suggestion(&host, &agent_id, &message_id) }).await??)
        }
    });
}
