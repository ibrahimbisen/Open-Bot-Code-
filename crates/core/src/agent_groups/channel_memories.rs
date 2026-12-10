//! `channelMemories` (`src/main/ipc/channel-memory-handlers.ts` over `ChannelService.listMemories` and the others in
//! `src/backend/channel-service.ts`): every channel first reads the channel (`ChannelStore.get`, "Channel not
//! found."); a change then sends `{ type: "channel-memories-changed", channelId }` (a clear only when it removed
//! something). The memory rules are `codebot_db::channel_memory::ChannelMemoryStore`.
use super::{AgentGroups, Answer, Failure, Outcome, inputs, json_value, local, texts};
use codebot_db::channel_memory::ChannelMemoryStore;
use codebot_db::schema::DbError;
use codebot_db::store::CodeBotDb;
use serde_json::{Value, json};

/// `ChannelStore.get(channelId)`: the channel must exist.
fn require_channel(db: &CodeBotDb, channel_id: &str) -> Result<(), Failure> {
    let found = db
        .connection()
        .prepare_cached("SELECT 1 FROM projection_channels WHERE channel_id = ?")
        .and_then(|mut statement| statement.exists([channel_id]))
        .map_err(|error| Failure::from_db(DbError::Sqlite(error)))?;
    if found { Ok(()) } else { Err(Failure::plain(texts::channel_not_found())) }
}

fn changed(answer: &mut Answer, channel_id: &str) {
    answer.agent_event(json!({ "type": "channel-memories-changed", "channelId": channel_id }));
}


pub(super) fn answer(groups: &AgentGroups, method: &str, params: &Value) -> Outcome {
    match method {
        "agent:channel-memories:list" => {
            let channel = local(params, inputs::channel_id)?;
            groups.with_db(|db| {
                require_channel(db, &channel)?;
                let memories = ChannelMemoryStore::new(db).list(&channel).map_err(Failure::from_db)?;
                Ok(Answer::value(json_value(serde_json::to_value(&memories))?))
            })
        }
        "agent:channel-memories:create" => {
            let input = local(params, |payload| inputs::create_memory(payload, "channelId"))?;
            groups.with_db(|db| {
                require_channel(db, &input.owner)?;
                let memory = ChannelMemoryStore::new(db).create_manual(&input.owner, &input.text).map_err(Failure::from_db)?;
                let mut answer = Answer::value(json_value(serde_json::to_value(&memory))?);
                changed(&mut answer, &input.owner);
                Ok(answer)
            })
        }
        "agent:channel-memories:update" => {
            let input = local(params, |payload| inputs::update_memory(payload, "channelId"))?;
            let memory_id = input.memory_id.clone().unwrap_or_default();
            groups.with_db(|db| {
                require_channel(db, &input.owner)?;
                let memory = ChannelMemoryStore::new(db)
                    .update_manual(&input.owner, &memory_id, &input.text)
                    .map_err(Failure::from_db)?;
                let mut answer = Answer::value(json_value(serde_json::to_value(&memory))?);
                changed(&mut answer, &input.owner);
                Ok(answer)
            })
        }
        "agent:channel-memories:delete" => {
            let input = local(params, |payload| inputs::delete_memory(payload, "channelId"))?;
            groups.with_db(|db| {
                require_channel(db, &input.owner)?;
                if !ChannelMemoryStore::new(db).delete(&input.owner, &input.memory_id).map_err(Failure::from_db)? {
                    return Err(Failure::plain(texts::memory_gone()));
                }
                let mut answer = Answer::value(Value::Null);
                changed(&mut answer, &input.owner);
                Ok(answer)
            })
        }
        "agent:channel-memories:clear" => {
            let channel = local(params, inputs::channel_id)?;
            groups.with_db(|db| {
                require_channel(db, &channel)?;
                let mut answer = Answer::value(Value::Null);
                if ChannelMemoryStore::new(db).clear(&channel).map_err(Failure::from_db)? > 0 {
                    changed(&mut answer, &channel);
                }
                Ok(answer)
            })
        }
        _ => Err(Failure::plain(format!("Unknown channel memory channel {method}."))),
    }
}
