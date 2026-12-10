//! [`Parts`]: the state of the AgentService parts of AGENT-ATTN that are not channels of their own (the process
//! redaction registry, and the state of the MCP probe and sign-ins).
//!
//! Owner: AGENT-ATTN. The host holds one ([`crate::AgentHost::parts`]).
use codebot_runtime::redaction::Redactor;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The parts' state. Its state changes on the agent thread ([`crate::agent_thread`]); the locks are short and never
/// held across an `.await`.
pub struct Parts {
    /// The secret registry of `@codebot/logging` (`registerSecretValue`, `redactText`): process-wide in the TypeScript
    /// app, one per host here (the host is the only agent service of the process).
    redactor: Mutex<Redactor>,
}

impl Default for Parts {
    fn default() -> Self {
        Self { redactor: Mutex::new(Redactor::new()) }
    }
}

impl Parts {
    /// The redaction registry (a short lock).
    pub fn redactor(&self) -> MutexGuard<'_, Redactor> {
        self.redactor.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `redactText(text)` with the secrets registered so far.
    pub fn redact_text(&self, text: &str) -> String {
        self.redactor().redact_text(text)
    }

    /// `registerSecretValue(value)`.
    pub fn register_secret_value(&self, value: &str) {
        self.redactor().register_secret_value(value, false);
    }
}
