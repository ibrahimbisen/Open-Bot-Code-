//! `agentMemories` (`src/main/ipc/memory-handlers.ts` over `AgentMemories` in `src/backend/agent/agent-memories.ts`):
//! every channel first checks that the agent is known; a change (selection, create, update, delete, a clear that
//! removed something) then sends `{ type: "memories-changed", agentId }`. The memory rules themselves (limit,
//! duplicates, selections, the essential budget, the event log) are `codebot_db::memory::AgentMemoryStore`.
use super::{AgentGroups, Answer, Failure, Outcome, inputs, json_value, local, require_known_agent, texts};
use codebot_db::memory::{AgentMemoryStore, SelectionChange};
use codebot_db::schema::DbError;
use serde_json::{Value, json};


/// `AgentMemories.stateChanged`: the agent's chats are rebuilt with the new memories (the TypeScript conversation
/// cache; the Tauri app keeps none), and the renderer is told.
fn memories_changed(answer: &mut Answer, agent_id: &str) {
    answer.agent_event(json!({ "type": "memories-changed", "agentId": agent_id }));
}

pub(super) fn answer(groups: &AgentGroups, method: &str, params: &Value) -> Outcome {
    let limit = groups.memory_limit()?;
    match method {
        "agent:list-memories" => {
            let agent = local(params, inputs::agent_id)?;
            groups.with_db(|db| {
                require_known_agent(db, &agent)?;
                let memories = AgentMemoryStore::with_limit(db, limit).list(&agent).map_err(Failure::from_db)?;
                Ok(Answer::value(json_value(serde_json::to_value(&memories))?))
            })
        }
        "agent:get-memory-selection" => {
            let agent = local(params, inputs::agent_id)?;
            groups.with_db(|db| {
                require_known_agent(db, &agent)?;
                let state = AgentMemoryStore::with_limit(db, limit).selection_state(&agent).map_err(Failure::from_db)?;
                Ok(Answer::value(json_value(serde_json::to_value(&state))?))
            })
        }
        "agent:set-memory-inclusion" => {
            let (agent, changes) = local(params, inputs::set_memory_inclusion)?;
            let changes: Vec<SelectionChange> = changes
                .into_iter()
                .map(|change| SelectionChange {
                    memory_id: change.memory_id,
                    inclusion: change.inclusion,
                    expected_revision: change.expected_revision,
                })
                .collect();
            groups.with_db(|db| {
                require_known_agent(db, &agent)?;
                let state =
                    AgentMemoryStore::with_limit(db, limit).set_inclusions(&agent, &changes, true).map_err(Failure::from_db)?;
                let mut answer = Answer::value(json_value(serde_json::to_value(&state))?);
                memories_changed(&mut answer, &agent);
                Ok(answer)
            })
        }
        "agent:create-memory" => {
            let input = local(params, |payload| inputs::create_memory(payload, "agentId"))?;
            groups.with_db(|db| {
                require_known_agent(db, &input.owner)?;
                let memory =
                    AgentMemoryStore::with_limit(db, limit).create_manual(&input.owner, &input.text).map_err(Failure::from_db)?;
                let mut answer = Answer::value(json_value(serde_json::to_value(&memory))?);
                memories_changed(&mut answer, &input.owner);
                Ok(answer)
            })
        }
        "agent:update-memory" => {
            let input = local(params, |payload| inputs::update_memory(payload, "agentId"))?;
            let memory_id = input.memory_id.clone().unwrap_or_default();
            groups.with_db(|db| {
                require_known_agent(db, &input.owner)?;
                let memory = AgentMemoryStore::with_limit(db, limit)
                    .update_manual(&input.owner, &memory_id, &input.text)
                    // `MemoryStore.save` throws a plain error for a memory that is gone (`memory-store.ts`).
                    .map_err(|error| match error {
                        DbError::Memory { code: "missing", message } => Failure::plain(message),
                        other => Failure::from_db(other),
                    })?;
                let mut answer = Answer::value(json_value(serde_json::to_value(&memory))?);
                memories_changed(&mut answer, &input.owner);
                Ok(answer)
            })
        }
        "agent:delete-memory" => {
            let input = local(params, |payload| inputs::delete_memory(payload, "agentId"))?;
            groups.with_db(|db| {
                require_known_agent(db, &input.owner)?;
                let removed =
                    AgentMemoryStore::with_limit(db, limit).delete(&input.owner, &input.memory_id, None).map_err(Failure::from_db)?;
                if !removed {
                    return Err(Failure::plain(texts::memory_gone()));
                }
                let mut answer = Answer::value(Value::Null);
                memories_changed(&mut answer, &input.owner);
                Ok(answer)
            })
        }
        "agent:clear-memories" => {
            let agent = local(params, inputs::agent_id)?;
            groups.with_db(|db| {
                require_known_agent(db, &agent)?;
                let removed = AgentMemoryStore::with_limit(db, limit).clear(&agent).map_err(Failure::from_db)?;
                let mut answer = Answer::value(Value::Null);
                if removed > 0 {
                    memories_changed(&mut answer, &agent);
                }
                Ok(answer)
            })
        }
        _ => Err(Failure::plain(format!("Unknown agent memory channel {method}."))),
    }
}
