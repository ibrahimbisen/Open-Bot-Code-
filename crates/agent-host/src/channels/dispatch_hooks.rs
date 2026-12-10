//! The hooks of `ChannelService` that the task dispatch asks of its owner (`ChannelHooks` of `channel-service.ts`:
//! `busy`, `usageLimited`, `failedOver`, `usageLimitBackup`, `skipAtLimit`, `retry`, `channelTurnLimit`, `routingFailed`,
//! `interrupt`, `awaitDrain`, `generate`). They are a second trait so that the hooks of the other parts
//! ([`super::hooks::ChannelHooks`]) stay as they are; a test installs its own with [`super::dispatch::set_hooks`].
//!
//! [`ServiceDispatchHooks`] answers as the object that `AgentService` passes to `new ChannelService(..)`.
//! Differences from TypeScript:
//! - `generate` (the text model of the routing turn and of the summaries) is not in Rust yet: it fails, so a task
//!   that needs the lead's routing is paused with the routing failure text.
//! - `skipAtLimit` (`#channelRoutines.skipAtLimit`) is false: channel routines are not in Rust yet.
//! - `interrupt` is `delivery::interrupt_turn` of the main chat: it takes no execution thread (the thread id is not used).
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use async_trait::async_trait;
use serde_json::Value;
use std::sync::{Arc, Weak};

/// What the dispatch asks of the owner of the service.
#[async_trait(?Send)]
pub trait DispatchHooks: Send + Sync {
    /// `busy(agentId, channelId)`: the agent cannot take a turn of this channel now.
    fn busy(&self, agent_id: &str, channel_id: &str) -> bool;
    /// `usageLimited(agentId)`.
    fn usage_limited(&self, agent_id: &str) -> bool;
    /// `failedOver(agentId)`.
    fn failed_over(&self, agent_id: &str) -> bool;
    /// `usageLimitBackup(agentId)`.
    fn usage_limit_backup(&self, agent_id: &str) -> bool;
    /// `skipAtLimit(task)`.
    fn skip_at_limit(&self, _task: &Value) -> bool {
        false
    }
    /// `retry(agentId)`.
    fn retry(&self, _agent_id: &str) {}
    /// `channelTurnLimit(agentId)`: `None` is `undefined` (the service uses 1).
    fn channel_turn_limit(&self, _agent_id: &str) -> Option<i64> {
        None
    }
    /// `steersWhenBusy(agentId)`.
    fn steers_when_busy(&self, _agent_id: &str) -> bool {
        false
    }
    /// `routingFailed({ channelId, taskId, lead, error })`.
    fn routing_failed(&self, _channel_id: &str, _task_id: &str, _lead: Option<&Value>, _error: &str) {}
    /// `interrupt(agentId, turnId, threadId)`.
    async fn interrupt(&self, agent_id: &str, turn_id: &str, thread_id: &str) -> AgentResult<()>;
    /// `awaitDrain(agentId)`: the drain requests sent so far have run.
    async fn await_drain(&self, agent_id: &str) -> AgentResult<()>;
    /// `generate(lead, prompt, fallbacks)`: the text of one routing turn of the lead.
    async fn generate(&self, lead: &Value, prompt: &str, fallbacks: &[Value]) -> AgentResult<String>;
}

/// The hooks of `AgentService`.
pub struct ServiceDispatchHooks {
    host: Weak<AgentHost>,
}

impl ServiceDispatchHooks {
    pub fn of(host: &AgentHost) -> Self {
        Self { host: host.arc().as_ref().map_or_else(Weak::new, Arc::downgrade) }
    }

    /// `#channelHeld(agentId)`.
    fn held(host: &AgentHost, agent_id: &str) -> bool {
        let limits = host.usage_limits();
        !limits.may_drain(agent_id) && !limits.may_try(agent_id)
    }
}

#[async_trait(?Send)]
impl DispatchHooks for ServiceDispatchHooks {
    fn busy(&self, agent_id: &str, channel_id: &str) -> bool {
        let Some(host) = self.host.upgrade() else { return false };
        if Self::held(&host, agent_id) {
            return true;
        }
        if crate::engine_routes::drain::channel_turn_full(&host, agent_id, channel_id).unwrap_or(false) {
            return true;
        }
        if !crate::threads::tasks::one_turn_at_a_time(&host, agent_id).unwrap_or(false) {
            return false;
        }
        let active = |snapshot: &Value| snapshot.get("activeTurnId").is_some_and(|turn| !turn.is_null() && turn != "");
        let (working, tasks) = host
            .conversation()
            .with(&host, |runtime| (runtime.working_snapshot(agent_id), runtime.working_task_snapshots(agent_id)))
            .unwrap_or_default();
        working.as_ref().is_some_and(active)
            || host.mailbox().with(|mailbox| mailbox.next_queued(agent_id, None)).ok().flatten().is_some()
            || host.mailbox().with(|mailbox| mailbox.lane_active(agent_id, None))
            || tasks.iter().any(active)
    }

    fn usage_limited(&self, agent_id: &str) -> bool {
        self.host.upgrade().is_some_and(|host| Self::held(&host, agent_id))
    }

    fn failed_over(&self, agent_id: &str) -> bool {
        let Some(host) = self.host.upgrade() else { return false };
        host.store().ok().is_some_and(|store| store.get(agent_id).is_some())
            && host.usage_limits().passes_over(agent_id)
            && self.usage_limit_backup(agent_id)
    }

    fn usage_limit_backup(&self, agent_id: &str) -> bool {
        let Some(host) = self.host.upgrade() else { return false };
        crate::providers::failover::usage_limit_backup(&host, agent_id, false).is_some()
            || crate::providers::failover::pool_backup(&host, agent_id)
    }

    fn retry(&self, agent_id: &str) {
        if let Some(host) = self.host.upgrade() {
            host.usage_limits().retry(agent_id);
        }
    }

    fn channel_turn_limit(&self, agent_id: &str) -> Option<i64> {
        let host = self.host.upgrade()?;
        crate::engine_routes::drain::channel_turn_limit(&host, agent_id).ok()
    }

    async fn interrupt(&self, agent_id: &str, turn_id: &str, _thread_id: &str) -> AgentResult<()> {
        let Some(host) = self.host.upgrade() else { return Ok(()) };
        crate::delivery::interrupt_turn(&host, agent_id, turn_id).await.map(drop)
    }

    async fn await_drain(&self, agent_id: &str) -> AgentResult<()> {
        let Some(host) = self.host.upgrade() else { return Ok(()) };
        let _ = agent_id;
        match crate::engine_routes::drain::task_for(&host) {
            Some(wait) => {
                wait.await;
                Ok(())
            }
            None => Ok(()),
        }
    }

    async fn generate(&self, _lead: &Value, _prompt: &str, _fallbacks: &[Value]) -> AgentResult<String> {
        Err(AgentError::new("The text model of the channels is not ported yet."))
    }
}

/// Hooks for a replay that must not dispatch: every agent is busy, so a pump changes nothing (the TypeScript recorder's
/// pump has not run when a step ends; the Rust pump is a job that does).
pub struct BusyDispatchHooks;

#[async_trait(?Send)]
impl DispatchHooks for BusyDispatchHooks {
    fn busy(&self, _agent_id: &str, _channel_id: &str) -> bool {
        true
    }
    fn usage_limited(&self, _agent_id: &str) -> bool {
        false
    }
    fn failed_over(&self, _agent_id: &str) -> bool {
        false
    }
    fn usage_limit_backup(&self, _agent_id: &str) -> bool {
        false
    }
    async fn interrupt(&self, _agent_id: &str, _turn_id: &str, _thread_id: &str) -> AgentResult<()> {
        Ok(())
    }
    async fn await_drain(&self, _agent_id: &str) -> AgentResult<()> {
        Ok(())
    }
    async fn generate(&self, _lead: &Value, _prompt: &str, _fallbacks: &[Value]) -> AgentResult<String> {
        Err(AgentError::new("no model in a replay"))
    }
}
