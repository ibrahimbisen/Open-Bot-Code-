//! `readPreferences` and `applyPreferences` against the TS (`tools/transfer-fixtures.ts`): a fake port and agent
//! service record their calls; the calls, their order, the results and the warnings must be the same.
use std::sync::Mutex;

use async_trait::async_trait;
use codebot_instance_transfer::ports::{Outcome, TransferPreferenceAgents, TransferPreferencePort};
use codebot_instance_transfer::preferences::{apply_preferences, hidden_agent_was_stopped, read_preferences};
use serde_json::{Value, json};

struct Fake {
    state: Value,
    calls: Mutex<Vec<Value>>,
}

impl Fake {
    fn new(state: &Value) -> Self {
        Self { state: state.clone(), calls: Mutex::new(Vec::new()) }
    }

    fn call(&self, name: &str, args: Vec<Value>) -> Outcome<Value> {
        let mut call = vec![json!(name)];
        call.extend(args);
        self.calls.lock().expect("calls").push(Value::Array(call));
        match self.state["fail"][name].as_str() {
            Some("plain") => Err(None),
            Some("cause") => Err(Some(format!("inner {}", "x".repeat(600)))),
            Some(_) => Err(Some("It broke.".to_owned())),
            None => Ok(json!({})),
        }
    }
}

#[async_trait]
impl TransferPreferencePort for Fake {
    fn notification_level(&self, _agent_id: &str) -> Option<String> {
        self.state["level"].as_str().map(str::to_owned)
    }
    async fn set_notification_level(&self, agent_id: &str, level: &str) -> Outcome<Value> {
        self.call("setNotificationLevel", vec![json!(agent_id), json!(level)])
    }
    fn pinned(&self, _agent_id: &str) -> bool {
        self.state["pinned"] == json!(true)
    }
    async fn pin(&self, agent_id: &str) -> Outcome<Value> {
        self.call("pin", vec![json!(agent_id)])
    }
    fn auto_approves(&self, _agent_id: &str) -> bool {
        self.state["autoApproves"] == json!(true)
    }
    async fn set_auto_approve(&self, agent_id: &str, auto_approve: bool) -> Outcome<Value> {
        self.call("setAutoApprove", vec![json!(agent_id), json!(auto_approve)])
    }
    async fn api_key_names(&self, _agent_id: &str) -> Outcome<Vec<String>> {
        match &self.state["apiKeyNames"] {
            Value::String(_) => Err(Some("no keys".to_owned())),
            names => Ok(serde_json::from_value(names.clone()).unwrap_or_default()),
        }
    }
}

#[async_trait]
impl TransferPreferenceAgents for Fake {
    async fn update_agent(&self, input: Value) -> Outcome<Value> {
        self.call("updateAgent", vec![input])
    }
    async fn set_agent_hidden(&self, input: Value) -> Outcome<Value> {
        self.call("setAgentHidden", vec![input])
    }
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/transfer-preferences.json")).expect("fixture")
}

fn text(value: &Value) -> String {
    serde_json::to_string(value).expect("json")
}

#[tokio::test]
async fn agent_settings_are_read_like_the_app() {
    let fixture = fixture();
    let reads = fixture["reads"].as_array().expect("reads");
    assert_eq!(reads.len(), 3);
    for read in reads {
        let fake = Fake::new(&read["state"]);
        assert_eq!(text(&read_preferences(&read["agent"], &fake).await), text(&read["preferences"]), "{}", read["agent"]);
    }
}

#[tokio::test]
async fn agent_settings_are_applied_like_the_app() {
    let fixture = fixture();
    let applies = fixture["applies"].as_array().expect("applies");
    assert_eq!(applies.len(), 10);
    let agent = json!({ "id": "agent-1", "name": "Ada" });
    for apply in applies {
        let fake = Fake::new(&apply["state"]);
        let port: Option<&dyn TransferPreferencePort> = if apply["withPort"] == json!(true) { Some(&fake) } else { None };
        let mut warnings = Vec::new();
        let owner = apply["owner"] == json!(true);
        apply_preferences(&agent, &apply["value"], &fake, port, owner, &mut warnings).await;
        let calls = Value::Array(fake.calls.lock().expect("calls").clone());
        assert_eq!(text(&calls), text(&apply["calls"]), "{}", apply["value"]);
        assert_eq!(Value::from(warnings), apply["warnings"], "{}", apply["value"]);
    }
    for pair in fixture["stopped"].as_array().expect("stopped") {
        assert_eq!(json!(hidden_agent_was_stopped(&pair[0])), pair[1], "{}", pair[0]);
    }
}
