//! The renderer's `agentAdmin`, `replies` and `agentInstructions` channels, answered by the core in an app without a
//! TypeScript main process (the Tauri shell): the handlers of src/main/ipc/agent-admin-handlers.ts, reply-handlers.ts
//! and agent-instructions-handlers.ts with the services and stores they compose. Each channel takes the Electron payload
//! (the scoped ones `{ serverId, payload }`), decodes it with Electron's decoders and texts, does what the TypeScript
//! service does, sends the same events, and fails with Electron's message and reference (`fail.rs`). The group modules
//! (`channels::agent_admin`, `channels::replies`, `channels::agent_instructions`) register the channels.
//!
//! Only the local server is served (the Tauri shell refuses other servers before the core too). The agent service is
//! the shared one of `codebot_app_services`, read at each call.
//!
//! Parity: `tools/record-prefs.ts` runs the TypeScript handlers with their real stores and services on temporary
//! folders and records their results, errors, events and files in `tests/fixtures/prefs.json`; `tests.rs` replays them.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use codebot_app_services::AppServices;
use codebot_bridge::protocol::{RpcError, code};
use codebot_bridge::server::Call;
use codebot_workspace::desktop::Desktop;
use serde_json::{Value, json};

use crate::app_prefs::{AppPreferences, Damage, Kind, versioned};

pub mod agents;
pub mod approval;
pub mod fail;
pub mod files;
pub mod inputs;
mod instructions;
mod settings;
pub mod store;
pub mod texts;
pub mod turn_steps;

#[cfg(test)]
mod tests;

use agents::wait;
use fail::{Failure, Outcome};
use store::FileStore;

/// `REPLY_RULE_PREFERENCE_FILE` (reply-rule-preference-store.ts).
pub static REPLY_RULE: Kind = Kind {
    file: "codebot-reply-rule-v1.json",
    default: || json!({ "rule": null }),
    decode: |parsed| {
        let record = versioned(parsed, 1.0)?;
        let rule = inputs::nullable_bounded_string(record.get("rule"), inputs::REPLY_RULE_LIMIT)?;
        Some(json!({ "rule": rule }))
    },
    damage: Damage::KeepDefaultIfMissingOrInvalid,
};

/// `WORKING_STYLE_PREFERENCE_FILE` (working-style-preference-store.ts).
pub static WORKING_STYLE: Kind = Kind {
    file: "codebot-working-style-v1.json",
    default: || json!({ "style": null }),
    decode: |parsed| {
        let record = versioned(parsed, 1.0)?;
        let style = inputs::nullable_bounded_string(record.get("style"), inputs::WORKING_STYLE_LIMIT)?;
        Some(json!({ "style": style }))
    },
    damage: Damage::KeepDefaultIfMissingOrInvalid,
};

/// Sends an event to the renderer at once, from the blocking thread of the call (Electron sends them inside the
/// call, in this order, before the result).
pub type Emit<'a> = &'a dyn Fn(&'static str, Value);

pub struct Prefs {
    app: Arc<AppPreferences>,
    services: AppServices,
    reply_rule: FileStore,
    working_style: FileStore,
    approval: approval::ApprovalAutomation,
    desktop: Arc<dyn Desktop>,
    /// `AgentDefaultsSettingsService`'s `updates` semaphore.
    defaults_updates: Mutex<()>,
    /// `AgentAdminSettingsService`'s `writes` semaphore.
    admin_writes: Mutex<()>,
    instruction_saves: instructions::PerKey,
}

/// The `CODEBOT_SHELL_TEST` switch of the Tauri shell: nothing opens on the user's screen.
fn test_mode() -> bool {
    std::env::var("CODEBOT_SHELL_TEST")
        .is_ok_and(|value| ["1", "true", "on", "yes"].contains(&value.trim().to_ascii_lowercase().as_str()))
}

impl Prefs {
    /// The stores of the app data folder `folder`, with the app's shared preference stores and services.
    pub fn new(folder: &Path, app: Arc<AppPreferences>, services: AppServices) -> Self {
        let desktop: Arc<dyn Desktop> = if test_mode() {
            Arc::new(codebot_workspace::desktop::RecordingDesktop::default())
        } else {
            Arc::new(codebot_workspace::desktop::SystemDesktop)
        };
        Self::with_desktop(folder, app, services, desktop)
    }

    pub fn with_desktop(folder: &Path, app: Arc<AppPreferences>, services: AppServices, desktop: Arc<dyn Desktop>) -> Self {
        Self {
            app,
            services,
            reply_rule: FileStore::new(&REPLY_RULE, folder),
            working_style: FileStore::new(&WORKING_STYLE, folder),
            approval: approval::ApprovalAutomation::new(folder),
            desktop,
            defaults_updates: Mutex::new(()),
            admin_writes: Mutex::new(()),
            instruction_saves: instructions::PerKey::default(),
        }
    }

    /// `replyRule.rule()`, for the agent service.
    pub fn reply_rule(&self) -> Outcome<Value> {
        Ok(self.reply_rule.get()?.get("rule").cloned().unwrap_or(Value::Null))
    }

    /// `workingStyle.get().style`, for the agent service.
    pub fn working_style(&self) -> Outcome<Value> {
        Ok(self.working_style.get()?.get("style").cloned().unwrap_or(Value::Null))
    }

    /// The approval store (`autoApproves`, `deleteAgent` for the agent service).
    pub fn approval(&self) -> &approval::ApprovalAutomation {
        &self.approval
    }

    /// `app:get-approval-automation`: `approvalAutomation.current()`.
    pub fn approval_automation(&self) -> Outcome<Value> {
        let known = agents::agent_ids(&self.services)?;
        Ok(self.approval.current(&known)?.to_json())
    }

    /// The path of the reply rule file (tests).
    pub fn reply_rule_path(&self) -> PathBuf {
        self.reply_rule.path().to_path_buf()
    }

    /// One channel, blocking (file work; the agent service calls wait on this thread). Unknown names are not answered
    /// (`None`).
    pub fn answer(&self, method: &str, params: &Value, emit: Emit<'_>) -> Option<Outcome<Value>> {
        use inputs::{scoped, scoped_query};
        let host = |kind: &str| scoped(params, inputs::agent_id).and_then(|id| self.read_host(kind, &id));
        let update_host = |kind: &str, decode: fn(&Value) -> Outcome<Value>| {
            scoped(params, decode).and_then(|input| self.update_host(kind, &input))
        };
        Some(match method {
            "agent:admin:get-host-settings" => host("host-settings"),
            "agent:admin:update-host-settings" => update_host("host-settings", inputs::update_agent_host_settings),
            "agent:admin:get-backup-models" => host("backup-models"),
            "agent:admin:update-backup-models" => update_host("backup-models", inputs::update_agent_backup_models),
            "agent:admin:get-new-chat" => host("new-chat"),
            "agent:admin:update-new-chat" => update_host("new-chat", inputs::update_agent_new_chat),
            "agent:admin:get-plan-card" => host("plan-card"),
            "agent:admin:update-plan-card" => update_host("plan-card", inputs::update_agent_plan_card),
            "agent:admin:get-builtin-memory" => host("builtin-memory"),
            "agent:admin:update-builtin-memory" => update_host("builtin-memory", inputs::update_agent_builtin_memory),
            "agent:admin:get-fast-mode" => host("fast-mode"),
            "agent:admin:update-fast-mode" => update_host("fast-mode", inputs::update_agent_fast_mode),
            "agent:admin:get-agent-defaults" => scoped_query(params).and_then(|()| self.defaults_overview()),
            "agent:admin:update-agent-defaults" => {
                scoped(params, inputs::update_agent_defaults).and_then(|input| self.update_defaults(&input))
            }
            "agent:admin:set-agent-default-choice" => {
                scoped(params, inputs::set_agent_default_choice).and_then(|input| self.set_default_choice(&input))
            }
            "agent:admin:get-browser-computer-sharing" => scoped_query(params).map(|()| Value::Null),
            "agent:admin:set-browser-computer-sharing" => scoped(params, inputs::browser_computer_sharing)
                .and_then(|_| Err(Failure::text(texts::AGENT_SETTINGS_UNSUPPORTED))),
            "agent:admin:get-settings" => scoped(params, inputs::agent_id).and_then(|id| self.read_admin(&id)),
            "agent:admin:update-settings" => {
                scoped(params, inputs::update_agent_admin_settings).and_then(|input| self.update_admin(&input, emit))
            }
            "agent:instructions:read" => scoped(params, inputs::agent_id).and_then(|id| self.read_instructions(&id)),
            "agent:instructions:save" => scoped(params, inputs::save_agent_instructions)
                .and_then(|(id, text, expected)| self.save_instructions(&id, &text, &expected)),
            "agent:instructions:reveal" => inputs::agent_id(params).and_then(|id| self.reveal_instructions(&id)),
            "replies:get-rule" => scoped_query(params).and_then(|()| self.reply_rule.get()),
            "replies:set-rule" => scoped(params, inputs::reply_rule_settings).and_then(|rule| self.reply_rule.set(rule)),
            "replies:get-working-style" => scoped_query(params).and_then(|()| self.working_style.get()),
            "replies:set-working-style" => {
                scoped(params, inputs::working_style_settings).and_then(|style| self.working_style.set(style))
            }
            "replies:read-turn-steps" => scoped(params, inputs::turn_step_details).and_then(|(agent_id, turn_id)| {
                Ok(wait(self.services.agents().read_turn_step_details(&agent_id, &turn_id))?)
            }),
            _ => return None,
        })
    }

    /// One channel through the bridge: the work and its events on a blocking thread, then the result.
    pub async fn call(self: Arc<Self>, call: Call) -> Result<Value, RpcError> {
        let Call { method, params, events, .. } = call;
        let prefs = Arc::clone(&self);
        let outcome = tokio::task::spawn_blocking(move || {
            prefs.answer(&method, &params, &|event, payload| {
                wait(events.emit(event, payload));
            })
        })
        .await
        .map_err(|error| RpcError::internal(format!("The preference task failed: {error}")))?
        .ok_or_else(|| RpcError::new(code::METHOD_NOT_FOUND, "Unknown preference channel."))?;
        outcome.map_err(Failure::into_rpc)
    }
}

/// Registers `channels` for `prefs` (the group modules call it with their `requests`).
pub fn register(registry: &mut codebot_bridge::server::Registry, prefs: &Arc<Prefs>, channels: &[&str]) {
    for method in channels {
        let prefs = Arc::clone(prefs);
        registry.register(method, move |call: Call| Arc::clone(&prefs).call(call));
    }
}
