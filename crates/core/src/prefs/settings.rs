//! The agent settings services: `createAgentHostSettings` (src/main/agent-host-settings.ts), `createAgentAdminSettings`
//! (agent-admin-settings.ts) and `createAgentDefaultsSettings` (agent-defaults-settings.ts), over the agent directory,
//! the approval store and the app's busy message mode and agent defaults files (the stores of `app_prefs`, shared with
//! the `app:*` channels as Electron shares one store).
use serde_json::{Map, Value, json};

use super::agents::{agent_id, field_or_null, flag_or, require_agent};
use super::fail::{Failure, Outcome};
use super::texts;
use super::{Answer, Prefs};

/// The six fields of `AgentDefaults` that `agentDefaults.get()` gives.
fn defaults_flag(defaults: &Value, key: &str) -> bool {
    defaults.get(key).and_then(Value::as_bool).unwrap_or(false)
}

impl Prefs {
    /// `agentDefaults.get()`.
    pub fn agent_defaults(&self) -> Outcome<Value> {
        self.app.agent_defaults.get().map_err(Failure::text)
    }

    /// `busyMessageMode.get().mode`.
    pub fn busy_message_mode(&self) -> Outcome<Value> {
        let preference = self.app.busy_message_mode.get().map_err(Failure::text)?;
        Ok(preference.get("mode").cloned().unwrap_or_else(|| json!("steer")))
    }

    /// `AgentHostSettingsService.read` and the results of its updates (`settings(agent)`).
    fn host_settings(&self, agent: &Value) -> Outcome<Value> {
        let computer_use = agent.get("computerUse") != Some(&Value::Bool(false));
        let defaults = self.agent_defaults()?;
        Ok(json!({
            "computerUse": computer_use,
            "allowAutomation": flag_or(agent, "allowAutomation", defaults_flag(&defaults, "allowAutomation")),
            "busyMessageMode": field_or_null(agent, "busyMessageMode"),
            "defaultBusyMessageMode": self.busy_message_mode()?,
        }))
    }

    fn backup_models(agent: &Value) -> Value {
        json!({ "backupModels": field_or_null(agent, "backupModels"), "usageLimitReturn": field_or_null(agent, "usageLimitReturn") })
    }

    fn new_chat(&self, agent: &Value) -> Outcome<Value> {
        let defaults = self.agent_defaults()?;
        Ok(json!({ "allowNewChat": flag_or(agent, "allowNewChat", defaults_flag(&defaults, "allowNewChat")) }))
    }

    fn plan_card(&self, agent: &Value) -> Outcome<Value> {
        let defaults = self.agent_defaults()?;
        let on = flag_or(agent, "quickAcknowledgement", defaults_flag(&defaults, "quickAcknowledgement"));
        Ok(json!({ "quickAcknowledgement": on }))
    }

    fn builtin_memory(agent: &Value) -> Value {
        json!({ "memory": agent.get("memory") != Some(&Value::Bool(false)) })
    }

    fn fast_mode(agent: &Value) -> Value {
        json!({ "fastMode": field_or_null(agent, "fastMode") })
    }

    /// The reads of `AgentHostSettingsService` (`read`, `readBackupModels`, `readNewChat`, `readPlanCard`,
    /// `readBuiltinMemory`, `readFastMode`).
    pub(super) fn read_host(&self, method: &str, agent_id: &str) -> Outcome<Value> {
        let directory = self.agents();
        let agent = require_agent(directory.as_ref(), agent_id)?;
        self.host_view(method, &agent)
    }

    fn host_view(&self, method: &str, agent: &Value) -> Outcome<Value> {
        match method {
            "host-settings" => self.host_settings(agent),
            "backup-models" => Ok(Self::backup_models(agent)),
            "new-chat" => self.new_chat(agent),
            "plan-card" => self.plan_card(agent),
            "builtin-memory" => Ok(Self::builtin_memory(agent)),
            _ => Ok(Self::fast_mode(agent)),
        }
    }

    /// The updates of `AgentHostSettingsService`: `requireAgent`, then `updateAgent({ agentId, ...changes })`, then the
    /// view of the updated agent. `input` is the decoded payload (`{ agentId, ...changes }`).
    pub(super) fn update_host(&self, method: &str, input: &Value) -> Outcome<Value> {
        let agent_id = input["agentId"].as_str().unwrap_or_default();
        let directory = self.agents();
        require_agent(directory.as_ref(), agent_id)?;
        let update = match method {
            "fast-mode" => {
                let fast = input["fastMode"].as_bool().unwrap_or(false);
                let mut update = json!({ "agentId": agent_id, "fastMode": fast });
                if fast && input.get("ultrafast") == Some(&Value::Bool(true)) {
                    update["ultrafast"] = json!(true);
                }
                update
            }
            _ => input.clone(),
        };
        let agent = directory.update_agent(&update)?;
        self.host_view(method, &agent)
    }

    /// `AgentAdminSettingsService.settings(agent)`.
    fn admin_settings(&self, agent: &Value) -> Outcome<Value> {
        let known = super::agents::agent_ids(self.agents().as_ref())?;
        let preference = self.approval.current(&known)?;
        let id = agent_id(agent).unwrap_or_default();
        Ok(json!({
            "access": agent.get("access").filter(|access| !access.is_null()).cloned().unwrap_or_else(|| json!("full")),
            "autoApprove": preference.enabled(id),
            "autoApproveLocked": false,
        }))
    }

    pub(super) fn read_admin(&self, agent_id: &str) -> Outcome<Value> {
        let agent = require_agent(self.agents().as_ref(), agent_id)?;
        self.admin_settings(&agent)
    }

    /// `AgentAdminSettingsService.update`: one at a time; for `workspace` access the access is written before the
    /// grant, else after it.
    pub(super) fn update_admin(&self, input: &Value, answer: &mut Answer) -> Outcome<Value> {
        let _one_at_a_time = self.admin_writes.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let agent_id = input["agentId"].as_str().unwrap_or_default();
        let directory = self.agents();
        let mut agent = require_agent(directory.as_ref(), agent_id)?;
        let access = input.get("access");
        let auto_approve = input.get("autoApprove").and_then(Value::as_bool);
        let write_access = |agent: &mut Value| -> Outcome<()> {
            if let Some(access) = access {
                *agent = directory.update_agent(&json!({ "agentId": agent_id, "access": access }))?;
            }
            Ok(())
        };
        let write_grant = |answer: &mut Answer| -> Outcome<()> {
            if let Some(auto_approve) = auto_approve {
                self.set_approval(agent_id, auto_approve, answer)?;
            }
            Ok(())
        };
        if access == Some(&json!("workspace")) {
            write_access(&mut agent)?;
            write_grant(answer)?;
        } else {
            write_grant(answer)?;
            write_access(&mut agent)?;
        }
        self.admin_settings(&agent)
    }

    /// `approvalAutomation.set(...)` and its listeners in their order: the agent service's `notifyAgentsChanged`
    /// (application-services.ts), then `app:approval-automation` to the windows (index.ts).
    pub(super) fn set_approval(&self, agent_id: &str, auto_approve: bool, answer: &mut Answer) -> Outcome<Value> {
        let directory = self.agents();
        let known = super::agents::agent_ids(directory.as_ref())?;
        let current = self.approval.set(agent_id, auto_approve, &known)?.to_json();
        if let Some(event) = directory.notify_agents_changed() {
            answer.agent_event(event);
        }
        answer.events.push((super::approval::EVENT, current.clone()));
        Ok(current)
    }

    /// `AgentDefaultsSettingsService.read()`.
    pub(super) fn defaults_overview(&self) -> Outcome<Value> {
        let defaults = self.agent_defaults()?;
        let mode = self.busy_message_mode()?;
        let agents: Vec<Value> = self
            .agents()
            .list_agents()?
            .iter()
            .map(|agent| {
                json!({
                    "agentId": agent.get("id").cloned().unwrap_or(Value::Null),
                    "allowAutomation": field_or_null(agent, "allowAutomation"),
                    "allowNewChat": field_or_null(agent, "allowNewChat"),
                    "quickAcknowledgement": field_or_null(agent, "quickAcknowledgement"),
                    "busyMessageMode": field_or_null(agent, "busyMessageMode"),
                })
            })
            .collect();
        Ok(json!({ "defaults": defaults, "busyMessageMode": mode, "agents": agents }))
    }

    /// `AgentDefaultsSettingsService.update(input)`: one at a time. A changed busy message mode is written first, then
    /// changed defaults; the agent service hears of it (`agentDefaultsChanged(previous)`) also when a write failed.
    pub(super) fn update_defaults(&self, input: &Value) -> Outcome<Value> {
        let _one_at_a_time = self.defaults_updates.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous = self.agent_defaults()?;
        let mode = input.get("busyMessageMode");
        let mode_changed = match mode {
            Some(mode) => *mode != self.busy_message_mode()?,
            None => false,
        };
        let mut next: Map<String, Value> = previous.as_object().cloned().unwrap_or_default();
        for (key, value) in input.as_object().into_iter().flatten() {
            if key != "busyMessageMode" {
                next.insert(key.clone(), value.clone());
            }
        }
        let next = Value::Object(next);
        let defaults_changed = next.to_string() != previous.to_string();
        if !mode_changed && !defaults_changed {
            return self.defaults_overview();
        }
        let written = (|| {
            if mode_changed && let Some(mode) = mode {
                self.app.busy_message_mode.set_with(json!({ "mode": mode }), |path, text| {
                    super::files::write_atomically(path, text.as_bytes())
                })?;
            }
            if defaults_changed {
                self.app.agent_defaults.set_with(next, |path, text| super::files::write_atomically(path, text.as_bytes()))?;
            }
            Ok::<(), Failure>(())
        })();
        self.agents().agent_defaults_changed(&previous);
        written?;
        self.defaults_overview()
    }

    /// `AgentDefaultsSettingsService.setChoice(input)`: every agent must be known; then one `updateAgent` each.
    pub(super) fn set_default_choice(&self, input: &Value) -> Outcome<Value> {
        let directory = self.agents();
        let known = super::agents::agent_ids(directory.as_ref())?;
        let ids: Vec<&str> = input["agentIds"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if ids.iter().any(|id| !known.iter().any(|known| known == id)) {
            return Err(Failure::text(texts::AGENT_NOT_FOUND));
        }
        let setting = input["setting"].as_str().unwrap_or_default();
        let choice = input["choice"].as_str().unwrap_or_default();
        let value = match (setting, choice) {
            (_, "default") => Value::Null,
            ("busyMessageMode", "on") => json!("steer"),
            ("busyMessageMode", _) => json!("queue"),
            (_, on) => json!(on == "on"),
        };
        for id in ids {
            let mut update = Map::new();
            update.insert("agentId".into(), json!(id));
            update.insert(setting.into(), value.clone());
            directory.update_agent(&Value::Object(update))?;
        }
        self.defaults_overview()
    }
}
