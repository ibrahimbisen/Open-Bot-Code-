//! `ChannelService.event(event)` (`src/backend/channel-service.ts`), the first stage of `#emit` that may take an event:
//! the end of a turn of a channel thread completes its assignment (`complete`), a turn that is not a channel's wakes the
//! pumps, and a changed queue wakes the channels that wait for an agent.
//!
//! Differences from TypeScript: the capture of conversation snapshots (`conversation`, `conversation-delta`,
//! `turn-progress`), the acceptance of a started turn (`turn-started`: `#accepted`), the late provider turns and the
//! channel summaries (`#summarizeAhead`) are other parts of the service and are not here yet: those events pass on.
use super::complete::complete;
use super::dispatch::wake;
use super::store::store;
use crate::host::AgentHost;
use serde_json::Value;
use std::sync::Arc;

/// Puts the stage in place (`host.intercept_events`); it runs before the stages of the messaging and of the tasks.
pub fn install(host: &Arc<AgentHost>) {
    host.intercept_events(event);
}

/// `event(event)`: whether the channels took the event as their own.
pub fn event(host: &Arc<AgentHost>, event: &Value) -> bool {
    match event.get("type").and_then(Value::as_str) {
        Some("turn-completed") => {
            let thread_id = event.get("threadId").and_then(Value::as_str).unwrap_or_default();
            let channel_id = match store(host).channel_for_thread(thread_id) {
                Ok(found) => found,
                Err(error) => {
                    report(host, &error.message);
                    return false;
                }
            };
            let Some(channel_id) = channel_id else {
                spawn(host, move |host| wake(&host, None));
                return false;
            };
            let turn_id = event.get("turnId").and_then(Value::as_str).unwrap_or_default().to_string();
            let status = event.get("status").and_then(Value::as_str).unwrap_or_default().to_string();
            spawn(host, move |host| complete(&host, &channel_id, &turn_id, &status));
            true
        }
        Some("queue-changed") => {
            let waiting = host.channels().dispatch.waiting_for_agents();
            for channel_id in &waiting {
                host.channels().dispatch.clear_waiting_for_agents(channel_id);
            }
            if !waiting.is_empty() {
                spawn(host, move |host| waiting.iter().try_for_each(|channel_id| wake(&host, Some(channel_id))));
            }
            false
        }
        _ => false,
    }
}

/// `#dispatchEvent(effect)`: the work runs apart from the emit; a failure goes to `hooks.error`.
fn spawn(host: &Arc<AgentHost>, work: impl FnOnce(Arc<AgentHost>) -> crate::error::AgentResult<()> + Send + 'static) {
    host.spawn(move |host| async move {
        if let Err(error) = work(Arc::clone(&host)) {
            report(&host, &error.message);
        }
    });
}

fn report(host: &AgentHost, message: &str) {
    super::hooks(host).error(message);
}
