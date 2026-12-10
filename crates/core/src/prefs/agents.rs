//! The agent service as these channels see it: the `Pick` of `AgentService` that `agent-host-settings.ts`,
//! `agent-admin-settings.ts`, `agent-defaults-settings.ts`, `agent-instructions-files.ts` and the approval store use.
//! The Rust agent host implements [`AgentDirectory`] and attaches it (`Prefs::attach_agents`). Until then
//! [`RosterAgents`] answers the reads from the app database (the stored `AgentSummary` of each agent,
//! `projection_agents`, which is what `AgentStore.list()` holds) and refuses every change with `error.app.notReady`.
//!
//! Values travel as the JSON of the TypeScript types (`AgentSummary`, `UpdateAgentInput`, `AgentDefaults`).
use std::sync::Arc;

use codebot_db::endpoints::MainDb;
use serde_json::{Value, json};

use super::fail::{Failure, Outcome};
use super::texts;

/// What `instructionsSaving` gives back: called once with whether the file was written.
pub type SavingDone = Box<dyn FnOnce(bool) + Send>;

pub trait AgentDirectory: Send + Sync {
    /// `listAgents()`: every `AgentSummary`.
    fn list_agents(&self) -> Outcome<Vec<Value>>;
    /// `updateAgent(update)`: the updated `AgentSummary`. The host sends its own events.
    fn update_agent(&self, update: &Value) -> Outcome<Value>;
    /// `agentDefaultsChanged(previous)`.
    fn agent_defaults_changed(&self, previous: &Value);
    /// `notifyAgentsChanged()`: the `AgentEvent` to send (`{ type: "agents-changed", agents }`), after the host did
    /// its own part (`answerGrantedRequests`).
    fn notify_agents_changed(&self) -> Option<Value>;
    /// `instructionsSaving(agentId, text)`.
    fn instructions_saving(&self, agent_id: &str, text: &str) -> SavingDone;
}

/// The reads of the agent list from `codebot.db` for an app without a Rust agent service yet.
pub struct RosterAgents {
    db: Arc<MainDb>,
}

impl RosterAgents {
    pub fn new(db: Arc<MainDb>) -> Self {
        Self { db }
    }
}

impl AgentDirectory for RosterAgents {
    fn list_agents(&self) -> Outcome<Vec<Value>> {
        self.db.call("db:init", &json!({})).map_err(|error| Failure::text(error.message))?;
        let texts = self
            .db
            .with_db(|db| codebot_db::roster::AgentRoster::new(db).list_agents())
            .ok_or_else(|| Failure::text("The database is not open."))?
            .map_err(|error| Failure::text(error.to_string()))?;
        Ok(texts.iter().filter_map(|text| codebot_bridge::line_json::parse_value(text.as_bytes()).ok()).collect())
    }

    fn update_agent(&self, _update: &Value) -> Outcome<Value> {
        Err(Failure::text(texts::NOT_READY))
    }

    fn agent_defaults_changed(&self, _previous: &Value) {}

    fn notify_agents_changed(&self) -> Option<Value> {
        let agents = self.list_agents().ok()?;
        Some(json!({ "type": "agents-changed", "agents": agents }))
    }

    fn instructions_saving(&self, _agent_id: &str, _text: &str) -> SavingDone {
        Box::new(|_| {})
    }
}

/// The id of an `AgentSummary`.
pub fn agent_id(agent: &Value) -> Option<&str> {
    agent.get("id").and_then(Value::as_str)
}

/// `listAgents().find((candidate) => candidate.id === agentId)`.
pub fn find_agent(agents: Vec<Value>, wanted: &str) -> Option<Value> {
    agents.into_iter().find(|agent| agent_id(agent) == Some(wanted))
}

/// `requireAgent(agentId)` of the settings services: `AgentNotFoundError` ("Agent not found.").
pub fn require_agent(directory: &dyn AgentDirectory, wanted: &str) -> Outcome<Value> {
    find_agent(directory.list_agents()?, wanted).ok_or_else(|| Failure::text(texts::AGENT_NOT_FOUND))
}

/// The ids of every agent (`store.list().map((agent) => agent.id)`).
pub fn agent_ids(directory: &dyn AgentDirectory) -> Outcome<Vec<String>> {
    Ok(directory.list_agents()?.iter().filter_map(agent_id).map(str::to_owned).collect())
}

/// `agent[field] ?? fallback` for a field that holds a boolean.
pub fn flag_or(agent: &Value, field: &str, fallback: bool) -> bool {
    match agent.get(field) {
        None | Some(Value::Null) => fallback,
        Some(value) => value.as_bool().unwrap_or(fallback),
    }
}

/// `agent[field] ?? null`.
pub fn field_or_null(agent: &Value, field: &str) -> Value {
    agent.get(field).cloned().unwrap_or(Value::Null)
}

/// A test directory: agents in memory, changes merged into them, calls recorded.
#[cfg(test)]
pub mod memory {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct MemoryAgents {
        pub agents: Mutex<Vec<Value>>,
        pub calls: Mutex<Vec<Value>>,
        pub refuse: Mutex<Option<Failure>>,
    }

    impl MemoryAgents {
        pub fn with(agents: Vec<Value>) -> Arc<Self> {
            Arc::new(Self { agents: Mutex::new(agents), ..Self::default() })
        }

        pub fn calls(&self) -> Vec<Value> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl AgentDirectory for MemoryAgents {
        fn list_agents(&self) -> Outcome<Vec<Value>> {
            Ok(self.agents.lock().unwrap().clone())
        }

        fn update_agent(&self, update: &Value) -> Outcome<Value> {
            self.calls.lock().unwrap().push(json!({ "updateAgent": update }));
            if let Some(failure) = self.refuse.lock().unwrap().clone() {
                return Err(failure);
            }
            let wanted = update["agentId"].as_str().unwrap_or_default();
            let mut agents = self.agents.lock().unwrap();
            let agent = agents.iter_mut().find(|agent| agent_id(agent) == Some(wanted)).ok_or_else(|| Failure::text("gone"))?;
            for (key, value) in update.as_object().into_iter().flatten() {
                if key != "agentId" {
                    agent[key] = value.clone();
                }
            }
            Ok(agent.clone())
        }

        fn agent_defaults_changed(&self, previous: &Value) {
            self.calls.lock().unwrap().push(json!({ "agentDefaultsChanged": previous }));
        }

        fn notify_agents_changed(&self) -> Option<Value> {
            self.calls.lock().unwrap().push(json!("notifyAgentsChanged"));
            Some(json!({ "type": "agents-changed", "agents": self.agents.lock().unwrap().clone() }))
        }

        fn instructions_saving(&self, agent_id: &str, text: &str) -> SavingDone {
            self.calls.lock().unwrap().push(json!({ "instructionsSaving": [agent_id, text] }));
            Box::new(|_| {})
        }
    }
}
