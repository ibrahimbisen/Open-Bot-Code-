//! `approval-automation.ts`: which agents answer approval requests on their own.
//! The real policy (the stored preference) belongs to the settings store; the registry only asks `auto_approves`.
use serde_json::{Value, json};

/// `ApprovalAutomationPolicy`.
pub trait ApprovalAutomationPolicy {
    /// `autoApproves(agentId)`.
    fn auto_approves(&self, agent_id: &str) -> bool;
    /// `set({ agentId, autoApprove: false })`: the stored preference afterwards, `{ defaultAutoApprove, autoApproveOverrides }`.
    fn turn_off(&mut self, agent_id: &str) -> Value;
}

/// `NO_APPROVAL_AUTOMATION`: nobody auto-approves, and `set` leaves the empty preference.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoApprovalAutomation;

impl ApprovalAutomationPolicy for NoApprovalAutomation {
    fn auto_approves(&self, _agent_id: &str) -> bool {
        false
    }

    fn turn_off(&mut self, _agent_id: &str) -> Value {
        json!({ "defaultAutoApprove": false, "autoApproveOverrides": {} })
    }
}

/// `shouldAutoApprove(policy, approval)`.
pub fn should_auto_approve(policy: &dyn ApprovalAutomationPolicy, approval_agent_id: &str) -> bool {
    policy.auto_approves(approval_agent_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Granted(Vec<&'static str>);

    impl ApprovalAutomationPolicy for Granted {
        fn auto_approves(&self, agent_id: &str) -> bool {
            self.0.contains(&agent_id)
        }

        fn turn_off(&mut self, agent_id: &str) -> Value {
            self.0.retain(|id| *id != agent_id);
            json!({ "defaultAutoApprove": false, "autoApproveOverrides": {} })
        }
    }

    #[test]
    fn nobody_auto_approves_without_a_policy() {
        let mut none = NoApprovalAutomation;
        assert!(!should_auto_approve(&none, "a1"));
        assert_eq!(
            none.turn_off("a1"),
            json!({ "defaultAutoApprove": false, "autoApproveOverrides": {} })
        );
    }

    #[test]
    fn the_policy_decides_per_agent() {
        let mut policy = Granted(vec!["a1"]);
        assert!(should_auto_approve(&policy, "a1"));
        assert!(!should_auto_approve(&policy, "a2"));
        policy.turn_off("a1");
        assert!(!should_auto_approve(&policy, "a1"));
    }
}
