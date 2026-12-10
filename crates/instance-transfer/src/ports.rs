//! What the transfer needs from the rest of the app, as traits (the TS `InstanceTransferAgents`,
//! `InstanceTransferSettings`, `TransferPreferencePort`, ...). The app wires them to the agent service and the
//! settings; until a method lands there (RT-WIRE3-B's AgentService list), its default answers "not ready", so the
//! steps that need it are skipped with a warning as the TS does for a failed step.
use async_trait::async_trait;
use serde_json::Value;

/// A failed call: the text of the error the TS would see (`error.cause` when it has one, then `error.message`), or
/// `None` for a failure that is not an `Error` (the TS then shows `error.import.transferStepFailed`).
pub type Failure = Option<String>;

pub type Outcome<T> = Result<T, Failure>;

/// The failure of a method that the app has not wired yet.
pub fn not_ready<T>() -> Outcome<T> {
    Err(Some("This part of the app is not ready yet.".to_owned()))
}

/// `TransferPreferencePort` (`instance-transfer-preferences.ts`): the agent settings that live outside the agent
/// summary (notification level, pin, auto approve, API key names).
#[async_trait]
pub trait TransferPreferencePort: Send + Sync {
    fn notification_level(&self, agent_id: &str) -> Option<String>;
    async fn set_notification_level(&self, agent_id: &str, level: &str) -> Outcome<Value>;
    fn pinned(&self, agent_id: &str) -> bool;
    async fn pin(&self, agent_id: &str) -> Outcome<Value>;
    fn auto_approves(&self, agent_id: &str) -> bool;
    async fn set_auto_approve(&self, agent_id: &str, auto_approve: bool) -> Outcome<Value>;
    async fn api_key_names(&self, agent_id: &str) -> Outcome<Vec<String>>;
}

/// `TransferPreferenceAgents`: the two agent service calls that apply the settings (`UpdateAgentInput` and
/// `SetAgentHiddenInput` as JSON).
#[async_trait]
pub trait TransferPreferenceAgents: Send + Sync {
    async fn update_agent(&self, input: Value) -> Outcome<Value>;
    async fn set_agent_hidden(&self, _input: Value) -> Outcome<Value> {
        not_ready()
    }
}
