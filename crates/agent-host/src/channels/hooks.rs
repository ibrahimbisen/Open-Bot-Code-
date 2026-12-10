//! `ChannelHooks` (`src/backend/channel-service.ts`): what `ChannelService` asks of its owner. [`ServiceHooks`] answers
//! as the object that `AgentService` passes to `new ChannelService(..)` (`agent-service.ts`); a test installs its own
//! with [`super::set_hooks`], as the TS recorder passes its own object.
//!
//! Only the hooks of the ported parts of the service are here; each later part adds its own.
use crate::host::{AgentHost, ReportedError};
use serde_json::{Value, json};
use std::sync::{Arc, Weak};

/// The hooks of `ChannelService`.
pub trait ChannelHooks: Send + Sync {
    /// `agents()`: the agent summaries of `listAgents()`.
    fn agents(&self) -> Vec<Value>;
    /// `schedule(agentId)`: the drain of the agent runs again.
    fn schedule(&self, agent_id: &str);
    /// `changed(channelId, revision, messagesOnly)`.
    fn changed(&self, channel_id: &str, revision: i64, messages_only: bool);
    /// `queueHoldChanged()`.
    fn queue_hold_changed(&self);
    /// `error(error)`.
    fn error(&self, message: &str);
}

/// The hooks of `AgentService`.
pub struct ServiceHooks {
    host: Weak<AgentHost>,
}

impl ServiceHooks {
    /// The hooks of `host` (none once it is dropped).
    pub fn of(host: &AgentHost) -> Self {
        Self { host: host.arc().as_ref().map_or_else(Weak::new, Arc::downgrade) }
    }
}

impl ChannelHooks for ServiceHooks {
    fn agents(&self) -> Vec<Value> {
        let Some(host) = self.host.upgrade() else { return Vec::new() };
        match crate::lifecycle::list_agents_value(&host) {
            Ok(Value::Array(agents)) => agents,
            Ok(_) => Vec::new(),
            Err(error) => {
                tracing::warn!(error = %error.message, "the channels could not list the agents");
                Vec::new()
            }
        }
    }

    fn schedule(&self, agent_id: &str) {
        if let Some(host) = self.host.upgrade() {
            host.schedule_drain(agent_id);
        }
    }

    /// `#channelRoutines.reconcile`, `#returnChannelResults` and `#routineTimer.arm` (unless only messages changed),
    /// then the event `channels-changed`.
    fn changed(&self, channel_id: &str, revision: i64, messages_only: bool) {
        let Some(host) = self.host.upgrade() else { return };
        if !messages_only {
            crate::threads::deps::channel_changed(&host, channel_id);
        }
        host.emit(json!({ "type": "channels-changed", "channelId": channel_id, "revision": revision }));
    }

    /// The queue of each stored agent with queued deliveries is sent again (`#store.list()`).
    fn queue_hold_changed(&self) {
        let Some(host) = self.host.upgrade() else { return };
        let agents = match host.store() {
            Ok(store) => store.list(),
            Err(error) => {
                tracing::warn!(error = %error.message, "the channels could not list the stored agents");
                return;
            }
        };
        for agent in agents {
            let Some(agent_id) = agent.get("id").and_then(Value::as_str) else { continue };
            if !host.mailbox().with(|mailbox| mailbox.queued_delivery_ids(agent_id)).is_empty() {
                crate::mailbox::sync::emit_queue(&host, agent_id);
            }
        }
    }

    /// `#emitError("channel_coordination_failed", error)`.
    fn error(&self, message: &str) {
        if let Some(host) = self.host.upgrade() {
            host.emit_error("channel_coordination_failed", &ReportedError::error(message, None), None, None, None);
        }
    }
}
