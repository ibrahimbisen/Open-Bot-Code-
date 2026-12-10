//! `ChannelService.deleteChannel` (`agent:channels:delete`, `src/backend/channel-service.ts`).
//!
//! Differences from TypeScript (the dispatch of channel tasks is not in Rust yet, so nothing holds a channel pump, a
//! summary fiber or a held agent here):
//! - `Fiber.await(pump)`, `Fiber.interrupt(summary)`, `#tryTasks`, `#wakeAgain`, `#waitingForAgents` and
//!   `#releaseHeldAgents` have no state to clear.
//! - `#releaseHeldAgents` is `schedule` only (its `wake()` is the dispatch).
//! - `hooks.awaitDrain(agentId)` is skipped (the drain is not awaited).
//! - An assignment with a turn is interrupted ([`crate::delivery::interrupt_turn`]) but not waited for
//!   (`waitForAssignmentTerminal` needs the dispatch events); one with a pending outcome is cleared, but
//!   `complete(...)` is not called.
use super::commands::{serialize, terminal};
use super::store::{active_assignment, store};
use super::writes::ChannelChange;
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use serde_json::Value;
use std::sync::Arc;

/// `interruptTasks(channelId, tasks)`.
async fn interrupt_tasks(host: &Arc<AgentHost>, channel_id: &str, tasks: &[Value]) -> AgentResult<()> {
    let channels = store(host);
    for mut assignment in channels.assignments(channel_id)? {
        if !tasks.iter().any(|task| task["id"] == assignment["taskId"]) || !active_assignment(&assignment) {
            continue;
        }
        if !assignment["pendingRevision"].is_null() {
            assignment["pendingRevision"] = Value::Null;
            assignment["pendingOutcome"] = Value::Null;
            let channel = channels.channel(channel_id)?;
            channels.update(&channel, ChannelChange { assignments: vec![assignment.clone()], ..ChannelChange::default() }, None)?;
        }
        let agent_id = assignment["agentId"].as_str().unwrap_or_default().to_string();
        if let Some(turn_id) = assignment["turnId"].as_str().filter(|turn| !turn.is_empty()) {
            crate::delivery::interrupt_turn(host, &agent_id, turn_id).await?;
        } else if let Some(delivery_id) = assignment["deliveryId"].as_str().filter(|id| !id.is_empty()) {
            let queued = host
                .mailbox()
                .with(|mailbox| mailbox.get_delivery(delivery_id))?
                .is_some_and(|context| context["delivery"]["status"] == "queued");
            if queued {
                host.mailbox().with(|mailbox| mailbox.cancel_now(&agent_id, delivery_id))?;
                let mut interrupted = assignment.clone();
                interrupted["state"] = Value::String("interrupted".into());
                let channel = channels.channel(channel_id)?;
                channels.update(&channel, ChannelChange { assignments: vec![interrupted], ..ChannelChange::default() }, None)?;
            }
        }
    }
    Ok(())
}

fn open_tasks(host: &AgentHost, channel_id: &str) -> AgentResult<Vec<Value>> {
    Ok(store(host).tasks(channel_id)?.into_iter().filter(|task| !terminal(task)).collect())
}

/// `deleteChannel(channelId)`.
pub async fn delete_channel(host: &Arc<AgentHost>, channel_id: &str) -> AgentResult<()> {
    let id = channel_id.to_string();
    serialize(host, channel_id, move |host| async move {
        let commands = &host.channels().commands;
        if commands.is_deleted(&id) {
            return Ok(());
        }
        let channel = store(&host).channel(&id)?;
        commands.mark_deleted(&id);
        let result = remove(&host, &id, &channel).await;
        commands.unmark_deleted(&id);
        result
    })
    .await
}

async fn remove(host: &Arc<AgentHost>, id: &str, channel: &Value) -> AgentResult<()> {
    interrupt_tasks(host, id, &open_tasks(host, id)?).await?;
    let channels = store(host);
    // The agents whose turns the channel held, in order (`new Set(...)`); `awaitDrain` is skipped (see the module text).
    let mut agent_ids: Vec<String> = Vec::new();
    for assignment in channels.assignments(id)?.iter().filter(|assignment| active_assignment(assignment)) {
        let agent_id = assignment["agentId"].as_str().unwrap_or_default().to_string();
        if !agent_ids.contains(&agent_id) {
            agent_ids.push(agent_id);
        }
    }
    let uncertain = channels.assignments(id)?.into_iter().any(|assignment| {
        if assignment["state"] != "starting" || !assignment["turnId"].is_null() {
            return false;
        }
        let Some(delivery_id) = assignment["deliveryId"].as_str().filter(|id| !id.is_empty()) else { return false };
        host.mailbox()
            .with(|mailbox| mailbox.get_delivery(delivery_id))
            .ok()
            .flatten()
            .is_some_and(|context| context["delivery"]["status"] == "starting")
    });
    if uncertain {
        return Err(AgentError::text("error.backend.channelUnconfirmedStart"));
    }
    interrupt_tasks(host, id, &open_tasks(host, id)?).await?;
    let thread_ids = channels.context_threads(id)?;
    host.mailbox().delete_channel_data(id, &thread_ids, crate::mailbox::Io::Spawn).await?;
    for thread_id in &thread_ids {
        crate::lifecycle::removal::forget_execution_thread(host, thread_id).await?;
    }
    channels.delete(id, None)?;
    super::images::remove_all(host.store()?.channel_images_root(), id);
    // `#releaseHeldAgents(agentIds)`: `wake()` (the dispatch, not in Rust yet), then `schedule` for each agent.
    let hooks = super::hooks(host);
    for agent_id in &agent_ids {
        hooks.schedule(agent_id);
    }
    let revision = channel["revision"].as_i64().unwrap_or(0);
    hooks.changed(id, revision + 1, false);
    Ok(())
}
