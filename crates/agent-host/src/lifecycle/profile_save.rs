//! `agent:save-profile`: `parseSaveAgentProfile` and `decodeAgentProfileDraft` (`packages/contracts/src/
//! ipc-agent-profile.ts`), `AgentService.saveProfile(input, sidebarLayout, sender)` and `ProfileSave`
//! (`src/backend/agent/profile-save.ts`).
//!
//! A reviewed profile is saved on its agent, or makes a new agent (`createAgent` with the first message, [`create`]).
//! The agent goes into the draft's sidebar section; the store keeps an `agent-profile.saved` receipt, so a repeated
//! operation gives the saved agent again. A failure removes a new agent and puts the sidebar layout back. The saves
//! run one at a time; a new agent being saved may not drain ([`crate::lifecycle::Lifecycle::profile_may_drain`]).
//!
//! Owner: AGENT-STORE.
use super::{create, lock, removal};
use crate::contracts::{
    AGENT_DESCRIPTION_LIMIT, AGENT_NAME_LIMIT, AGENT_TITLE_LIMIT, MESSAGE_TEXT_LIMIT, is_avatar_hue, is_avatar_seed,
    is_bounded_string, is_identifier, is_uuid_v4,
};
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use crate::request::object;
use crate::store::Agent;
use codebot_runtime::js_text::js_trim;
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex};

const INVALID: &str = "Provide a valid reviewed profile and initial message.";

/// `SaveAgentProfileInput`; `draft` is the decoded `AgentProfileDraft` (`name`, `title`, `description`, `avatarSeed`,
/// `avatarHue`, `sectionId`).
#[derive(Debug, Clone, PartialEq)]
pub struct SaveProfileInput {
    pub operation_id: String,
    pub agent_id: Option<String>,
    pub draft: Map<String, Value>,
    pub initial_message: Option<String>,
}

fn text<'a>(value: &'a Map<String, Value>, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// `isBoundedProfileDraft(value)`.
pub(crate) fn is_bounded_profile_draft(value: Option<&Value>) -> bool {
    let Some(draft) = value.and_then(Value::as_object) else { return false };
    let hue = draft.get("avatarHue");
    let section = draft.get("sectionId");
    is_bounded_string(draft.get("name"), AGENT_NAME_LIMIT)
        && is_bounded_string(draft.get("title"), AGENT_TITLE_LIMIT)
        && is_bounded_string(draft.get("description"), AGENT_DESCRIPTION_LIMIT)
        && is_avatar_seed(draft.get("avatarSeed"))
        && (hue == Some(&Value::Null) || is_avatar_hue(hue))
        && (section == Some(&Value::Null) || is_identifier(section))
}

/// `isBoundedProfileDraft(value) && name.trim() && description.trim()` (`isAgentProfileDraft`).
fn is_agent_profile_draft(value: Option<&Value>) -> bool {
    let Some(draft) = value.and_then(Value::as_object) else { return false };
    is_bounded_profile_draft(value)
        && !js_trim(text(draft, "name")).is_empty()
        && !js_trim(text(draft, "description")).is_empty()
}

/// `decodeAgentProfileDraft(value)` of an unchecked value: `None` when `isAgentProfileDraft` fails.
pub(crate) fn decode_profile_draft(value: &Map<String, Value>) -> Option<Map<String, Value>> {
    let value = Value::Object(value.clone());
    is_agent_profile_draft(Some(&value)).then(|| decode_draft(value.as_object().unwrap_or(&Map::new())))
}

/// `decodeAgentProfileDraft(value)` of a checked draft: the texts trimmed, the keys in the contract's order.
fn decode_draft(draft: &Map<String, Value>) -> Map<String, Value> {
    let mut decoded = Map::new();
    for key in ["name", "title", "description"] {
        decoded.insert(key.into(), Value::String(js_trim(text(draft, key)).to_string()));
    }
    for key in ["avatarSeed", "avatarHue", "sectionId"] {
        decoded.insert(key.into(), draft.get(key).cloned().unwrap_or(Value::Null));
    }
    decoded
}

/// `parseSaveAgentProfile(value)`.
pub fn parse(value: &Value) -> AgentResult<SaveProfileInput> {
    let invalid = || AgentError::new(INVALID);
    let input = object(value).ok_or_else(invalid)?;
    let operation_id = input
        .get("operationId")
        .filter(|id| is_bounded_string(Some(id), 36))
        .and_then(Value::as_str)
        .filter(|id| is_uuid_v4(id))
        .ok_or_else(invalid)?;
    if !is_agent_profile_draft(input.get("draft")) {
        return Err(invalid());
    }
    let agent_id = input.get("agentId");
    if agent_id.is_some() && !is_identifier(agent_id) {
        return Err(invalid());
    }
    let initial_message = input.get("initialMessage");
    if initial_message.is_some() && !is_bounded_string(initial_message, MESSAGE_TEXT_LIMIT) {
        return Err(invalid());
    }
    let initial_message = initial_message.and_then(Value::as_str).map(str::to_string);
    if agent_id.is_none() && initial_message.as_deref().is_none_or(|text| js_trim(text).is_empty()) {
        return Err(invalid());
    }
    Ok(SaveProfileInput {
        operation_id: operation_id.to_string(),
        agent_id: agent_id.and_then(Value::as_str).map(str::to_string),
        draft: decode_draft(input["draft"].as_object().ok_or_else(invalid)?),
        initial_message,
    })
}

fn id_of(agent: &Agent) -> &str {
    crate::store::agent::id(agent)
}

fn find(host: &AgentHost, agent_id: &str) -> AgentResult<Option<Agent>> {
    Ok(host.store()?.list().into_iter().find(|agent| id_of(agent) == agent_id))
}

/// The receipt of an operation that already ran (`decodeSaveAgentProfileResult`): its agent as it is now, and the
/// layout as it is now.
fn replayed(host: &Arc<AgentHost>, input: &SaveProfileInput, receipt: &Value) -> AgentResult<Value> {
    let saved = receipt.pointer("/agent/id").and_then(Value::as_str).filter(|_| receipt["layout"].is_object());
    let saved = saved.ok_or_else(|| AgentError::new("Invalid saved agent profile."))?;
    if input.agent_id.as_deref().is_some_and(|agent_id| agent_id != saved) {
        return Err(AgentError::text("error.agent.saveOtherAgent"));
    }
    let agent = find(host, saved)?.ok_or_else(|| AgentError::text("error.agent.savedGone"))?;
    Ok(json!({ "agent": agent, "layout": crate::admin::sidebar_layout_snapshot(host)? }))
}

fn committed_agent(result: &Value) -> AgentResult<Agent> {
    result.get("agent").and_then(Value::as_object).cloned().ok_or_else(|| AgentError::new("Invalid saved agent profile."))
}

/// `#assign(input, previous, commandId, layout, assign, sender)` without its compensation: the agent and the layout.
async fn assign(
    host: &Arc<AgentHost>,
    input: &SaveProfileInput,
    previous: Option<&Agent>,
    command_id: &str,
    sender: Option<Value>,
    created: &Mutex<Option<String>>,
) -> AgentResult<(Agent, Value)> {
    let draft = Value::Object(input.draft.clone());
    let section_id = input.draft.get("sectionId").and_then(Value::as_str);
    if let Some(previous) = previous {
        let layout = crate::admin::assign_profile(host, id_of(previous), section_id)?;
        let result = host.store()?.commit_reviewed_profile(id_of(previous), &draft, command_id, &layout)?;
        return Ok((committed_agent(&result)?, layout));
    }
    let layout = Mutex::new(crate::admin::sidebar_layout_snapshot(host)?);
    // `{ ...input.draft, initialMessage: input.initialMessage ?? "" }`.
    let mut create_input = input.draft.clone();
    create_input.insert("initialMessage".into(), Value::String(input.initial_message.clone().unwrap_or_default()));
    let (layout_slot, saved_draft) = (&layout, &draft);
    let configure: create::Configure<'_> = Box::new(move |candidate: Agent| {
        create::configure_step(async move {
            let candidate_id = id_of(&candidate).to_string();
            *lock(created) = Some(candidate_id.clone());
            lock(&host.lifecycle().profile_pending).insert(candidate_id.clone());
            *lock(layout_slot) = crate::admin::assign_profile(host, &candidate_id, section_id)?;
            host.store()?.save_reviewed_profile(&candidate_id, saved_draft)
        })
    });
    let agent = create::create_agent(host, &create_input, Some(configure), Some(&input.operation_id), sender, false).await?;
    let layout = lock(&layout).clone();
    let result = host.store()?.commit_reviewed_profile(id_of(&agent), &draft, command_id, &layout)?;
    Ok((committed_agent(&result)?, layout))
}

/// `hooks.changed(agent, previous)`: a changed standing profile unloads the agent's threads; then `agents-changed`
/// and a drain of the agent.
fn changed(host: &Arc<AgentHost>, agent: &Agent, previous: Option<&Agent>) -> AgentResult<()> {
    let defaults = host.store()?.agent_defaults();
    if crate::providers::agent_update::standing_profile_changed(previous, agent, &defaults) {
        crate::memories::unload_agent_threads(host, id_of(agent));
    }
    super::emit_agents_changed(host)?;
    crate::engine_routes::drain::schedule_drain(host, id_of(agent));
    Ok(())
}

/// `ProfileSave.save(input, sidebar, sender)`: `{ agent, layout }`.
pub async fn save_profile(host: &Arc<AgentHost>, input: &SaveProfileInput, sender: Option<Value>) -> AgentResult<Value> {
    let lifecycle = host.lifecycle();
    let _queue = lifecycle.profile_queue.lock().await;
    let command_id = format!("agent-profile:{}", input.operation_id);
    let receipt = host.store()?.database().with(|db| db.command_result(&command_id))?;
    if let Some(receipt) = receipt {
        return replayed(host, input, &receipt);
    }
    let previous = match &input.agent_id {
        Some(agent_id) => Some(find(host, agent_id)?.ok_or_else(|| AgentError::text("error.agent.gone"))?),
        None => None,
    };
    let old_avatar = match &previous {
        Some(previous) => host.store()?.resolve_avatar(id_of(previous))?,
        None => None,
    };
    let section_id = input.draft.get("sectionId").and_then(Value::as_str);
    let before = crate::admin::begin_profile_assignment(host, section_id)?;
    let created = Mutex::new(None::<String>);
    let mut outcome = assign(host, input, previous.as_ref(), &command_id, sender, &created).await;
    let created = lock(&created).clone();
    if outcome.is_err()
        && let Some(created) = &created
        && let Some(agent) = find(host, created)?
    {
        // `hooks.delete(created)`: `removal.deleteData(agent)`, then `agents-changed`; its failure is the error then.
        if let Err(error) = removal::delete_agent_data(host, &agent).await {
            outcome = Err(error);
        } else {
            super::emit_agents_changed(host)?;
        }
    }
    if let Some(created) = &created {
        lock(&lifecycle.profile_pending).remove(created);
    }
    let (agent, layout) = match outcome {
        Ok(saved) => saved,
        Err(failure) => {
            crate::admin::undo_profile_assignment(host, before)?;
            return Err(failure);
        }
    };
    if let Some(avatar) = old_avatar {
        // `rm(oldAvatar.path, { force: true })`, its failure ignored.
        let _ = crate::store::fsx::rm(&avatar.path, false, 0, 0);
    }
    changed(host, &agent, previous.as_ref())?;
    Ok(json!({ "agent": agent, "layout": layout }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPERATION: &str = "4b0f6f2e-8f4e-4c55-9a43-2f1d6a1c0b7e";

    fn draft() -> Value {
        json!({ "name": " Scout ", "title": "", "description": " Finds things. ", "avatarSeed": "seed-1", "avatarHue": null, "sectionId": null })
    }

    #[test]
    fn the_parser_checks_and_trims_the_reviewed_profile() {
        let input = parse(&json!({ "operationId": OPERATION, "draft": draft(), "initialMessage": "Hi" })).unwrap();
        assert_eq!(input.agent_id, None);
        assert_eq!(Value::Object(input.draft), json!({ "name": "Scout", "title": "", "description": "Finds things.", "avatarSeed": "seed-1", "avatarHue": null, "sectionId": null }));
        let saved = parse(&json!({ "operationId": OPERATION, "agentId": "agent-1", "draft": draft() })).unwrap();
        assert_eq!(saved.agent_id.as_deref(), Some("agent-1"));
        let refused = [
            json!({ "operationId": OPERATION, "draft": draft() }),
            json!({ "operationId": OPERATION, "draft": draft(), "initialMessage": "  " }),
            json!({ "operationId": "not-a-uuid", "draft": draft(), "initialMessage": "Hi" }),
            json!({ "operationId": OPERATION, "agentId": null, "draft": draft(), "initialMessage": "Hi" }),
            json!({ "operationId": OPERATION, "draft": { "name": "Scout", "title": "", "description": "", "avatarSeed": "seed-1", "avatarHue": null, "sectionId": null }, "initialMessage": "Hi" }),
            json!({ "operationId": OPERATION, "draft": { "name": "Scout", "title": "", "description": "x", "avatarSeed": "seed-1", "sectionId": null }, "initialMessage": "Hi" }),
        ];
        for value in refused {
            assert_eq!(parse(&value).unwrap_err().message, INVALID, "{value}");
        }
    }
}
