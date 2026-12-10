//! `MailboxDeliveryGate` (`src/backend/mailbox-delivery-gate.ts`): an agent that is being deleted gets no new
//! delivery. `block(agentId)` holds the agent until the returned release runs; `prepare(agentIds)` checks the
//! recipients now and gives a check to run again after a wait (a file copy): it fails when a recipient was blocked
//! meanwhile, even when the block already ended (the version moved).
use crate::error::AgentError;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Default)]
pub struct MailboxDeliveryGate {
    blocked: HashSet<String>,
    versions: HashMap<String, u64>,
}

/// The versions of the recipients when a delivery was prepared (`prepare`); [`MailboxDeliveryGate::validate`] checks
/// them again.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedDelivery {
    agents: Vec<(String, u64)>,
}

fn recipient_deleting() -> AgentError {
    AgentError::text("error.backend.recipientDeleting")
}

impl MailboxDeliveryGate {
    /// `block(agentId)`: the agent gets no delivery until [`MailboxDeliveryGate::release`].
    pub fn block(&mut self, agent_id: &str) {
        self.blocked.insert(agent_id.to_string());
        *self.versions.entry(agent_id.to_string()).or_insert(0) += 1;
    }

    /// The release that `block` returns: `this.#blockedAgents.delete(agentId)`.
    pub fn release(&mut self, agent_id: &str) {
        self.blocked.remove(agent_id);
    }

    /// `prepare(agentIds)`: fails at once when a recipient is blocked.
    pub fn prepare(&self, agent_ids: &[String]) -> Result<PreparedDelivery, AgentError> {
        let prepared = PreparedDelivery {
            agents: agent_ids.iter().map(|id| (id.clone(), self.versions.get(id).copied().unwrap_or(0))).collect(),
        };
        self.validate(&prepared)?;
        Ok(prepared)
    }

    /// The check that `prepare` returns.
    pub fn validate(&self, prepared: &PreparedDelivery) -> Result<(), AgentError> {
        if prepared
            .agents
            .iter()
            .any(|(id, version)| self.blocked.contains(id) || self.versions.get(id).copied().unwrap_or(0) != *version)
        {
            return Err(recipient_deleting());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_during_the_wait_fails_the_second_check_even_after_release() {
        let mut gate = MailboxDeliveryGate::default();
        let prepared = gate.prepare(&["a".into(), "b".into()]).unwrap();
        gate.block("b");
        assert_eq!(gate.validate(&prepared).unwrap_err().message, crate::texts::text("error.backend.recipientDeleting"));
        gate.release("b");
        assert!(gate.validate(&prepared).is_err());
        let again = gate.prepare(&["b".into()]).unwrap();
        assert!(gate.validate(&again).is_ok());
        gate.block("a");
        assert!(gate.prepare(&["a".into()]).is_err());
    }
}
