//! The part of `ChannelService` (`src/backend/channel-service.ts`) that changes channels without an agent turn:
//! `publish` with `#syncQueueHolds`, the message builder, the per-channel command queue (`#serialize`), `committed`,
//! `handoffTargets`, `postNote`, `setFolders`, `noteModelSwitch`, `removeDeletedMembers`, and the `read` command of
//! `apply`.
use super::store::{ACTIVE_ASSIGNMENT_STATES, store};
use super::writes::ChannelChange;
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

/// The private fields of `ChannelService` that these parts use.
#[derive(Default)]
pub struct CommandState {
    /// `#commands`: the queue of each channel for [`serialize`].
    queues: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// `#activeAssignments` of `#syncQueueHolds`: per channel, its active assignments as `id:agentId,...`.
    active_assignments: Mutex<HashMap<String, String>>,
    /// `#deletedChannels`: the channels being deleted.
    deleted: Mutex<HashSet<String>>,
}

impl CommandState {
    /// The channel is being deleted (`#deletedChannels.has(channelId)`).
    pub fn is_deleted(&self, channel_id: &str) -> bool {
        self.deleted.lock().unwrap_or_else(PoisonError::into_inner).contains(channel_id)
    }

    /// `#deletedChannels.add(channelId)`.
    pub fn mark_deleted(&self, channel_id: &str) {
        self.deleted.lock().unwrap_or_else(PoisonError::into_inner).insert(channel_id.to_string());
    }

    /// `#deletedChannels.delete(channelId)`.
    pub fn unmark_deleted(&self, channel_id: &str) {
        self.deleted.lock().unwrap_or_else(PoisonError::into_inner).remove(channel_id);
    }
}

fn state(host: &AgentHost) -> &CommandState {
    &host.channels().commands
}

/// `#serialize(channelId, operation)`: the commands of one channel run one after another, in the order they came. TS
/// forks the operation into the service's scope, so it ends even when its caller stops waiting; here it runs as its own
/// job on the agent thread for the same reason.
pub async fn serialize<T, F, Fut>(host: &Arc<AgentHost>, channel_id: &str, operation: F) -> AgentResult<T>
where
    T: Send + 'static,
    F: FnOnce(Arc<AgentHost>) -> Fut + Send + 'static,
    Fut: Future<Output = AgentResult<T>> + 'static,
{
    let queue = {
        let mut queues = state(host).queues.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(queues.entry(channel_id.to_string()).or_default())
    };
    let channel_id = channel_id.to_string();
    host.run(move |host| async move {
        let turn = Arc::clone(&queue).lock_owned().await;
        let result = operation(Arc::clone(&host)).await;
        let mut queues = state(&host).queues.lock().unwrap_or_else(PoisonError::into_inner);
        drop(turn);
        // Only the map and this job hold the queue (a waiter holds it too): nobody waits behind, so it goes
        // (`#commands.delete`). A new command takes the map's lock first, so it cannot come in between.
        if Arc::strong_count(&queue) <= 2 && queues.get(&channel_id).is_some_and(|held| Arc::ptr_eq(held, &queue)) {
            queues.remove(&channel_id);
        }
        drop(queues);
        result
    })
    .await?
}

/// `publish(channelId)`: the hook `changed` with the channel's revision, then `#syncQueueHolds`.
pub fn publish(host: &Arc<AgentHost>, channel_id: &str) -> AgentResult<()> {
    let revision = store(host).channel(channel_id)?["revision"].as_i64().unwrap_or(0);
    super::hooks(host).changed(channel_id, revision, false);
    sync_queue_holds(host, channel_id)
}

/// `#syncQueueHolds(channelId)`: when the active assignments of the channel changed, `queueHoldChanged`, and `changed`
/// for each other channel with a queued task of an agent whose assignments changed.
fn sync_queue_holds(host: &Arc<AgentHost>, channel_id: &str) -> AgentResult<()> {
    let channels = store(host);
    let active = channels
        .assignments_in_states(channel_id, ACTIVE_ASSIGNMENT_STATES)?
        .iter()
        .map(|assignment| format!("{}:{}", text(&assignment["id"]), text(&assignment["agentId"])))
        .collect::<Vec<_>>()
        .join(",");
    let previous = {
        let mut held = state(host).active_assignments.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = held.get(channel_id).cloned().unwrap_or_default();
        if previous == active {
            return Ok(());
        }
        held.insert(channel_id.to_string(), active.clone());
        previous
    };
    let hooks = super::hooks(host);
    hooks.queue_hold_changed();
    let agents: HashSet<&str> = [previous.as_str(), active.as_str()]
        .into_iter()
        .filter(|value| !value.is_empty())
        .flat_map(|value| value.split(','))
        .map(|entry| entry.find(':').map_or(entry, |at| &entry[at + 1..]))
        .collect();
    for id in channels.ids()? {
        if id == channel_id {
            continue;
        }
        let waits = channels.tasks(&id)?.iter().any(|task| {
            task["state"] == "queued" && task["ownerAgentId"].as_str().is_some_and(|owner| !owner.is_empty() && agents.contains(owner))
        });
        if waits {
            let revision = channels.channel(&id)?["revision"].as_i64().unwrap_or(0);
            hooks.changed(&id, revision, false);
        }
    }
    Ok(())
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}

/// `message(channelId, taskId, author, text, id, itemType)`: a completed message of the channel (sequence 0 until the
/// store gives it one).
pub fn message(
    host: &AgentHost,
    channel_id: &str,
    task_id: Option<&str>,
    author: Value,
    text: &str,
    id: Option<String>,
    item_type: Option<&str>,
) -> Value {
    let channels = store(host);
    let id = id.unwrap_or_else(|| channels.uuid());
    let role = if author["kind"] == "member" { "user" } else { "system" };
    let mut body = json!({
        "id": id,
        "text": text,
        "author": role,
        "createdAt": channels.now(),
        "status": "completed",
    });
    if let Some(item_type) = item_type.filter(|item_type| !item_type.is_empty()) {
        body["itemType"] = json!(item_type);
    }
    json!({
        "id": id,
        "channelId": channel_id,
        "taskId": task_id,
        "author": author,
        "sequence": 0,
        "superseded": false,
        "message": body,
    })
}

/// `memberName(agentId)`: the agent's name, else its id.
pub fn member_name(host: &AgentHost, agent_id: &str) -> String {
    super::hooks(host)
        .agents()
        .iter()
        .find(|agent| agent["id"].as_str() == Some(agent_id))
        .and_then(|agent| agent["name"].as_str().map(str::to_string))
        .unwrap_or_else(|| agent_id.to_string())
}

/// `eligibleMembers(channel)`: the member agents that exist.
pub fn eligible_members(host: &AgentHost, channel: &Value) -> Vec<String> {
    let live = super::hooks(host).agents();
    channel["members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|member| member["agentId"].as_str())
        .filter(|agent_id| live.iter().any(|agent| agent["id"].as_str() == Some(agent_id)))
        .map(str::to_string)
        .collect()
}

/// `committed(actorId, operationId)`: the command of the actor ran.
pub fn committed(host: &AgentHost, actor_id: &str, operation_id: &str) -> AgentResult<bool> {
    let command_id = format!("channels:{actor_id}:{operation_id}");
    Ok(store(host).db(|db| db.command_result(&command_id))?.is_some())
}

/// `handoffTargets(archivedOnly)`: the channels (archived ones or the others) with their eligible members.
pub fn handoff_targets(host: &AgentHost, archived_only: bool) -> AgentResult<Vec<Value>> {
    let names: HashMap<String, String> = super::hooks(host)
        .agents()
        .iter()
        .filter_map(|agent| Some((agent["id"].as_str()?.to_string(), agent["name"].as_str().unwrap_or_default().to_string())))
        .collect();
    let channels = store(host);
    let archived = channels.archived_ids()?;
    let mut targets = Vec::new();
    for id in channels.ids()? {
        if archived.contains(&id) != archived_only {
            continue;
        }
        let channel = channels.channel(&id)?;
        let members: Vec<Value> = eligible_members(host, &channel)
            .into_iter()
            .map(|agent_id| {
                let name = names.get(&agent_id).cloned().unwrap_or_else(|| agent_id.clone());
                json!({ "agentId": agent_id, "name": name })
            })
            .collect();
        targets.push(json!({
            "id": channel["id"],
            "name": channel["name"],
            "title": channel["title"],
            "instructions": channel["instructions"],
            "leadAgentId": channel["leadAgentId"],
            "members": members,
        }));
    }
    Ok(targets)
}

/// `postNote({ operationId, channelId, author, text })`: a coordinator note in the channel, once per operation.
/// Answers `posted`, `missing` or `archived`.
pub async fn post_note(host: &Arc<AgentHost>, operation_id: &str, channel_id: &str, author: Value, text: &str) -> AgentResult<&'static str> {
    let author_id = author["id"].as_str().unwrap_or_default().to_string();
    let operation_id = format!("note:{author_id}:{operation_id}");
    let (channel_id, text) = (channel_id.to_string(), text.to_string());
    serialize(host, &channel_id.clone(), move |host| async move {
        let channels = store(&host);
        if channels.db(|db| db.command_result(&format!("channels:{operation_id}")))?.is_some() {
            return Ok("posted");
        }
        if !channels.exists(&channel_id)? {
            return Ok("missing");
        }
        let channel = channels.channel(&channel_id)?;
        if channel["archived"] == true {
            return Ok("archived");
        }
        let mut coordinator = Map::new();
        coordinator.insert("kind".into(), json!("coordinator"));
        if let Value::Object(fields) = author {
            for (key, value) in fields {
                coordinator.insert(key, value);
            }
        }
        let note = message(&host, &channel_id, None, Value::Object(coordinator), &text, None, None);
        let mut change = ChannelChange::default();
        change.messages.push(note);
        channels.update(&channel, change, Some(&operation_id))?;
        publish(&host, &channel_id)?;
        Ok("posted")
    })
    .await
}

/// `setFolders(channelId, folders)`: the channel's folders (none: the field goes).
pub async fn set_folders(host: &Arc<AgentHost>, channel_id: &str, folders: Vec<String>) -> AgentResult<Value> {
    let channel_id = channel_id.to_string();
    serialize(host, &channel_id.clone(), move |host| async move {
        let channels = store(&host);
        let channel = channels.channel(&channel_id)?;
        let updated = if folders.is_empty() {
            without(&channel, "folders")
        } else {
            let mut updated = channel.clone();
            updated["folders"] = json!(folders);
            updated
        };
        let result = channels.update(&updated, ChannelChange::default(), None)?;
        publish(&host, &channel_id)?;
        Ok(result)
    })
    .await
}

/// The object without `key`, the other keys in their order.
fn without(value: &Value, key: &str) -> Value {
    match value {
        Value::Object(fields) => Value::Object(fields.iter().filter(|(name, _)| *name != key).map(|(k, v)| (k.clone(), v.clone())).collect()),
        other => other.clone(),
    }
}

/// `noteModelSwitch(agentId, text, itemType)`: a system note from the agent in each channel task that waits for it.
pub fn note_model_switch(host: &Arc<AgentHost>, agent_id: &str, text: &str, item_type: &str) -> AgentResult<()> {
    let author = json!({ "kind": "agent", "id": agent_id, "name": member_name(host, agent_id) });
    for task in super::waiting_work(host, agent_id)? {
        let channel_id = task["channelId"].as_str().unwrap_or_default().to_string();
        let mut note = message(host, &channel_id, task["id"].as_str(), author.clone(), text, None, Some(item_type));
        note["message"]["source"] = json!("system");
        let channels = store(host);
        let mut change = ChannelChange::default();
        change.messages.push(note);
        channels.update(&channels.channel(&channel_id)?, change, None)?;
        publish(host, &channel_id)?;
    }
    Ok(())
}

/// `removeDeletedMembers(agentIds)`: each channel keeps only the members in `agent_ids` (the agents that remain); a
/// lead that goes is replaced by the first member left.
pub fn remove_deleted_members(host: &Arc<AgentHost>, agent_ids: &HashSet<String>) -> AgentResult<()> {
    let channels = store(host);
    for channel_id in channels.ids()? {
        let channel = channels.channel(&channel_id)?;
        let all = channel["members"].as_array().cloned().unwrap_or_default();
        let members: Vec<Value> =
            all.iter().filter(|member| member["agentId"].as_str().is_some_and(|id| agent_ids.contains(id))).cloned().collect();
        if members.len() == all.len() {
            continue;
        }
        let lead = if members.iter().any(|member| member["agentId"] == channel["leadAgentId"]) {
            channel["leadAgentId"].clone()
        } else {
            members.first().map_or(Value::Null, |member| member["agentId"].clone())
        };
        let mut updated = channel.clone();
        updated["members"] = Value::Array(members);
        updated["leadAgentId"] = lead;
        channels.update(&updated, ChannelChange::default(), None)?;
        publish(host, &channel_id)?;
    }
    Ok(())
}

/// The `read` command of `apply`: the member's reads move to `throughSequence`, then `publish`. Answers the channel.
pub fn read(host: &Arc<AgentHost>, channel_id: &str, actor_id: &str, through_sequence: i64, operation_id: &str) -> AgentResult<Value> {
    let channels = store(host);
    let channel = channels.channel(channel_id)?;
    let channel_id = channel["id"].as_str().ok_or_else(|| AgentError::new("The channel has no id."))?.to_string();
    let result = channels.mark_read(&channel_id, actor_id, through_sequence, operation_id)?;
    publish(host, &channel_id)?;
    Ok(result)
}


/// `terminal(task)`: the task is completed or cancelled.
pub fn terminal(task: &Value) -> bool {
    task["state"] == "completed" || task["state"] == "cancelled"
}

/// `deleteMessage({ channelId, messageId }, access)`: the message becomes a deleted entry, its mailbox copies go, then
/// `publish`. Refused (`MessageDeleteRefused`) while the channel is being deleted or when the message is missing
/// (`not-found`), when it is not the member's own (`forbidden`), and while it streams or belongs to an open task
/// (`busy`).
pub async fn delete_message(
    host: &Arc<AgentHost>,
    channel_id: &str,
    message_id: &str,
    member_id: Option<String>,
    delete_any: bool,
) -> AgentResult<()> {
    use crate::reads::message_deletion::Refusal;
    let (channel_id, message_id) = (channel_id.to_string(), message_id.to_string());
    serialize(host, &channel_id.clone(), move |host| async move {
        if state(&host).is_deleted(&channel_id) {
            return Err(Refusal::NotFound.error());
        }
        let channels = store(&host);
        let Some(message) = channels.message(&channel_id, &message_id)? else { return Err(Refusal::NotFound.error()) };
        let own = message["author"]["kind"] == "member" && message["author"]["id"].as_str() == member_id.as_deref();
        if !delete_any && !own {
            return Err(Refusal::Forbidden.error());
        }
        let in_open_task = channels.tasks(&channel_id)?.iter().any(|task| {
            !terminal(task)
                && (task["id"] == message["taskId"]
                    || task["requestMessageId"] == message["id"]
                    || task["sourceMessageIds"].as_array().is_some_and(|ids| ids.contains(&message["id"])))
        });
        if message["message"]["status"] == "streaming" || in_open_task {
            return Err(Refusal::Busy.error());
        }
        let channel = channels.channel(&channel_id)?;
        channels.delete_message(&channel, &message)?;
        let id = message["id"].as_str().unwrap_or_default().to_string();
        host.mailbox().delete_channel_message_copy(&channel_id, &id, crate::mailbox::Io::Spawn).await?;
        publish(&host, &channel_id)
    })
    .await
}
