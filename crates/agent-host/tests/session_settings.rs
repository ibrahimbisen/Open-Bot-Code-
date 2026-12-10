//! Parity with the TypeScript `SessionSettings`: `tests/fixtures/session_settings.json`, recorded by
//! `tools/record-session-settings.ts` (the real class on fakes of its options). Each call is replayed on the same
//! fakes through `session_settings::{read, set, reset}`; the result and the steps taken must be the same.
use async_trait::async_trait;
use codebot_agent_host::error::{AgentError, AgentResult};
use codebot_agent_host::session_settings::{self as settings, SettingsPorts};
use serde_json::{Value, json};
use std::sync::Mutex;

struct World {
    agent: Value,
    snapshot: Value,
    log: Vec<String>,
}

struct Fake {
    scenario: Value,
    world: Mutex<World>,
}

#[derive(Clone)]
struct Client;

impl Fake {
    fn new(scenario: &Value) -> Self {
        let mut agent = scenario["agent"].clone();
        if agent.get("threadId").is_some_and(Value::is_null) {
            agent.as_object_mut().unwrap().remove("threadId");
        }
        let snapshot = scenario["client"]["snapshot"].clone();
        Self { scenario: scenario.clone(), world: Mutex::new(World { agent, snapshot, log: Vec::new() }) }
    }

    fn log(&self, step: impl Into<String>) {
        self.world.lock().unwrap().log.push(step.into());
    }

    fn flag(&self, key: &str) -> bool {
        self.scenario.get(key).and_then(Value::as_bool).unwrap_or(false)
    }
}

#[async_trait]
impl SettingsPorts for Fake {
    type Client = Client;
    type Hold = ();

    async fn hold(&self, _: &str) -> AgentResult<()> {
        self.log("hold");
        Ok(())
    }
    async fn release(&self, _: ()) {
        self.log("release");
    }
    async fn wait_drain(&self, _: &str) {
        self.log("drain");
    }
    fn agent(&self, agent_id: &str) -> Option<Value> {
        let agent = self.world.lock().unwrap().agent.clone();
        (agent["id"] == agent_id).then_some(agent)
    }
    fn busy(&self, _: &str) -> bool {
        self.log("busy");
        self.flag("busy")
    }
    async fn provider_context_busy(&self, _: &Value) -> AgentResult<bool> {
        self.log("providerContextBusy");
        Ok(self.flag("contextBusy"))
    }
    async fn ensure_agent_client(&self, _: &Value) -> AgentResult<()> {
        self.log("ensureAgentClient");
        Ok(())
    }
    fn client_for_agent(&self, _: &Value) -> Option<Client> {
        self.log("clientForAgent");
        Some(Client)
    }
    fn active_external_session(&self, agent: &Value) -> Option<String> {
        self.log(format!(
            "activeProviderSession {} {}",
            agent["threadId"].as_str().unwrap_or_default(),
            agent["provider"].as_str().unwrap_or_default()
        ));
        self.scenario.get("activeSession").and_then(Value::as_str).map(str::to_owned)
    }
    async fn apply_pending_runtime_refresh(&self, _: &Value) -> AgentResult<()> {
        self.log("applyPendingRuntimeRefresh");
        Ok(())
    }
    fn require_ready_client(&self, _: &Value) -> AgentResult<Client> {
        self.log("requireReadyClient");
        match self.scenario.get("notReady").and_then(Value::as_str) {
            Some(message) => Err(AgentError::new(message)),
            None => Ok(Client),
        }
    }
    fn reads_settings(&self, _: &Client) -> bool {
        self.scenario["client"]["reads"].as_bool().unwrap_or(false)
    }
    fn sets_settings(&self, _: &Client) -> bool {
        self.scenario["client"]["reads"].as_bool().unwrap_or(false)
    }
    async fn ensure_thread(&self, _: &Value, _: &Client) -> AgentResult<String> {
        self.log("ensureThread");
        Ok(self.scenario["ensureThread"].as_str().unwrap_or_default().to_owned())
    }
    async fn read_settings(&self, _: &Client, thread_id: &str) -> AgentResult<Value> {
        self.log(format!("readSessionSettings {thread_id}"));
        if let Some(message) = self.scenario["client"].get("readFails").and_then(Value::as_str) {
            return Err(AgentError::new(message));
        }
        Ok(self.world.lock().unwrap().snapshot.clone())
    }
    async fn set_setting(&self, _: &Client, thread_id: &str, id: &str, value: &Value) -> AgentResult<Value> {
        self.log(format!("setSessionSetting {thread_id} {id} {value}"));
        let mut world = self.world.lock().unwrap();
        if let Some(options) = world.snapshot["options"].as_array_mut() {
            for option in options.iter_mut().filter(|option| option["id"] == id) {
                option["currentValue"] = value.clone();
            }
        }
        Ok(world.snapshot.clone())
    }
    fn save_overrides(&self, agent_id: &str, overrides: &Value, reset_identity: Option<&str>) -> AgentResult<()> {
        let mut world = self.world.lock().unwrap();
        world.log.push(format!("save {agent_id} {overrides} {}", reset_identity.unwrap_or("-")));
        world.agent["sessionSettingOverrides"] = overrides.clone();
        if let Some(identity) = reset_identity {
            let mut resets = world.agent["sessionSettingResets"].as_array().cloned().unwrap_or_default();
            if !resets.iter().any(|known| known == identity) {
                resets.push(json!(identity));
            }
            world.agent["sessionSettingResets"] = Value::Array(resets);
        }
        Ok(())
    }
    fn changed(&self, agent_id: &str) {
        self.log(format!("changed {agent_id}"));
    }
    async fn refresh_agent_runtime(&self, agent_id: &str) -> AgentResult<()> {
        self.log(format!("refreshAgentRuntime {agent_id}"));
        Ok(())
    }
    async fn runtime_refresh_pending(&self, _: &str) -> AgentResult<bool> {
        self.log("runtimeRefreshPending");
        Ok(self.flag("refreshPending"))
    }
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/session_settings.json")).unwrap()
}

#[tokio::test]
async fn the_session_settings_flow_is_the_one_of_ts() {
    for scenario in fixture()["scenarios"].as_array().unwrap() {
        let fake = Fake::new(scenario);
        for call in scenario["calls"].as_array().unwrap() {
            fake.world.lock().unwrap().log.clear();
            let result = match call["op"].as_str().unwrap() {
                "read" => settings::read(&fake, call["agentId"].as_str().unwrap()).await,
                "set" => settings::set(&fake, &settings::parse_set(&call["input"]).unwrap()).await,
                _ => settings::reset(&fake, &settings::parse_reset(&call["input"]).unwrap()).await,
            };
            let name = scenario["name"].as_str().unwrap();
            match (&result, call.get("ok")) {
                (Ok(value), Some(expected)) => assert_eq!(value, expected, "{name}: {call}"),
                (Err(error), None) => assert_eq!(error.to_string(), call["error"].as_str().unwrap(), "{name}"),
                other => panic!("{name}: {other:?} against {call}"),
            }
            let steps = fake.world.lock().unwrap().log.clone();
            let expected: Vec<String> = call["steps"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_owned()).collect();
            assert_eq!(steps, expected, "{name}: steps of {}", call["op"]);
        }
    }
}

#[test]
fn the_decoders_are_the_ones_of_ts() {
    for case in fixture()["decoders"].as_array().unwrap() {
        let set = case["kind"] == "set";
        let outcome = if set {
            settings::parse_set(&case["input"]).map(|input| json!({ "agentId": input.agent_id, "settingId": input.setting_id, "value": input.value }))
        } else {
            settings::parse_reset(&case["input"]).map(|input| json!({ "agentId": input.agent_id, "settingId": input.setting_id }))
        };
        match (outcome, case.get("ok")) {
            (Ok(value), Some(expected)) => assert_eq!(&value, expected, "{case}"),
            (Err(error), None) => assert_eq!(error.to_string(), case["error"].as_str().unwrap(), "{case}"),
            (other, _) => panic!("{other:?} against {case}"),
        }
    }
}
