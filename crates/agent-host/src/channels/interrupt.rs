//! `ChannelService.interruptTasks(channelId, tasks, { staleOnly })` and `waitForAssignmentTerminal`
//! (`src/backend/channel-service.ts`): the assignments of the given tasks stop (a turn is interrupted, a queued delivery
//! is cancelled). While the channel is being deleted the wait ends when the interrupt ends or the assignment is
//! terminal, whichever comes first.
use super::complete::complete;
use super::dispatch::{dispatch_hooks, release_held_agents};
use super::store::{active_assignment, store};
use super::writes::ChannelChange;
use crate::error::AgentResult;
use crate::host::AgentHost;
use serde_json::{Value, json};
use std::sync::Arc;

/// `interruptTasks(channelId, tasks, options)`.
pub async fn interrupt_tasks(host: &Arc<AgentHost>, channel_id: &str, tasks: &[Value], stale_only: bool) -> AgentResult<()> {
    let channels = store(host);
    let hooks = dispatch_hooks(host);
    for mut assignment in channels.assignments(channel_id)? {
        let Some(task) = tasks.iter().find(|task| task["id"] == assignment["taskId"]) else { continue };
        if !active_assignment(&assignment) {
            continue;
        }
        if stale_only && assignment["taskRevision"].as_i64().unwrap_or(0) >= task["revision"].as_i64().unwrap_or(0) {
            continue;
        }
        if !assignment["pendingRevision"].is_null() {
            let pending_outcome = assignment["pendingOutcome"].clone();
            assignment["pendingRevision"] = Value::Null;
            assignment["pendingOutcome"] = Value::Null;
            channels.update(&channels.channel(channel_id)?, ChannelChange { assignments: vec![assignment.clone()], ..ChannelChange::default() }, None)?;
            if let (Some(outcome), Some(turn_id)) = (pending_outcome.as_str().filter(|outcome| !outcome.is_empty()), assignment["turnId"].as_str().filter(|turn| !turn.is_empty())) {
                complete(host, channel_id, turn_id, outcome)?;
                continue;
            }
        }
        let agent_id = assignment["agentId"].as_str().unwrap_or_default().to_string();
        let assignment_id = assignment["id"].as_str().unwrap_or_default().to_string();
        if let Some(turn_id) = assignment["turnId"].as_str().filter(|turn| !turn.is_empty()) {
            let deleting = host.channels().commands.is_deleted(channel_id);
            let terminal = if deleting { wait_for_assignment_terminal(host, channel_id, &assignment_id)? } else { None };
            let thread_id = channels.context(channel_id, &agent_id)?.thread_id;
            let interruption = hooks.interrupt(&agent_id, turn_id, &thread_id);
            let result = match terminal {
                Some(terminal) => {
                    let result = tokio::select! {
                        result = interruption => result,
                        _ = terminal => Ok(()),
                    };
                    host.channels().dispatch.resolve_assignment_terminal(&assignment_id);
                    result
                }
                None => interruption.await,
            };
            result?;
        } else if let Some(delivery_id) = assignment["deliveryId"].as_str().filter(|id| !id.is_empty()) {
            let queued = host.mailbox().with(|mailbox| mailbox.get_delivery(delivery_id))?.is_some_and(|context| context["delivery"]["status"] == "queued");
            if queued {
                host.mailbox().with(|mailbox| mailbox.cancel_now(&agent_id, delivery_id))?;
                let mut interrupted = assignment.clone();
                interrupted["state"] = json!("interrupted");
                channels.update(&channels.channel(channel_id)?, ChannelChange { assignments: vec![interrupted], ..ChannelChange::default() }, None)?;
                release_held_agents(host, &[agent_id])?;
            }
        }
    }
    Ok(())
}

/// `waitForAssignmentTerminal(channelId, assignmentId)`: none when the assignment is gone or not active.
fn wait_for_assignment_terminal(host: &Arc<AgentHost>, channel_id: &str, assignment_id: &str) -> AgentResult<Option<tokio::sync::oneshot::Receiver<()>>> {
    let found = store(host).assignments(channel_id)?.into_iter().find(|item| item["id"] == assignment_id);
    if !found.as_ref().is_some_and(active_assignment) {
        return Ok(None);
    }
    Ok(Some(host.channels().dispatch.terminal_waiter(assignment_id)))
}
