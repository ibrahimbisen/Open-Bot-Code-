//! The handlers of `hostAdminIpcHandlers` (src/main/ipc/host-admin-handlers.ts), one arm per channel, with the local
//! branch (this computer) and the remote branch (another server) of each, in the order of the TypeScript source.
use std::sync::Arc;

use codebot_app_services::RemoteServers;
use serde_json::{Map, Value, json};

use crate::decoders as decode;
use crate::fail::{Failure, Outcome};
use crate::identity::{self, require_string};
use crate::remote::{self, capability as cap, route};
use crate::settings::{self as set, SKILL_LEARNING_MODES};
use crate::store::Store;
use crate::texts;
use crate::values::{int, record};
use crate::{HostAdmin, LOCAL_SERVER_ID};

/// `parseAgentRequest` (src/main/ipc/agent-inputs.ts): the server and the payload (`None`: `undefined`).
pub fn agent_request(value: &Value) -> Outcome<(String, Option<&Value>)> {
    let fields = record(value).ok_or_else(|| Failure::invalid("Invalid agent request."))?;
    let server_id = require_string(fields.get("serverId"), "serverId", 128)?;
    Ok((server_id, fields.get("payload")))
}

/// A payload decoder for which `null` and `undefined` are the same (every decoder of the group but those of a
/// nullable value).
fn present(payload: Option<&Value>) -> &Value {
    payload.unwrap_or(&Value::Null)
}

/// A blocking store call on a blocking thread; it ends also when the caller stops waiting.
pub(crate) async fn blocking<T: Send + 'static>(run: impl FnOnce() -> Outcome<T> + Send + 'static) -> Outcome<T> {
    tokio::task::spawn_blocking(run).await.map_err(|error| Failure::text(error.to_string()))?
}

async fn get(store: &Arc<Store>) -> Outcome<Value> {
    let store = Arc::clone(store);
    blocking(move || store.get()).await
}

async fn put(store: &Arc<Store>, value: Value) -> Outcome<Value> {
    let store = Arc::clone(store);
    blocking(move || store.set(value)).await
}

async fn replace(store: &Arc<Store>, value: Value) -> Outcome<(Value, Value)> {
    let store = Arc::clone(store);
    blocking(move || store.replace(value)).await
}

fn field(value: &Value, name: &str) -> Value {
    value.get(name).cloned().unwrap_or(Value::Null)
}

impl HostAdmin {
    /// One call of a channel of [`crate::METHODS`]: `params` is the scoped request `{ serverId, payload }`. A failure
    /// without a reference gets the one that `errorReference` finds in its message (`withReference` of
    /// src/main/trusted-ipc.ts: a service error `EACCES: ...` gives `errno/EACCES`, `HTTP 503: ...` gives `http/503`).
    pub async fn call(self: &Arc<Self>, channel: &str, params: &Value) -> Outcome<Value> {
        self.answer(channel, params).await.map_err(|mut failure| {
            if failure.reference.is_none() {
                failure.reference = crate::reference::error_reference(&failure.message, None, None);
            }
            failure
        })
    }

    async fn answer(self: &Arc<Self>, channel: &str, params: &Value) -> Outcome<Value> {
        let (server_id, payload) = agent_request(params)?;
        let local = server_id == LOCAL_SERVER_ID;
        let servers = self.services.servers();
        let servers = servers.as_ref();
        let s = &self.stores;
        match channel {
            "host-admin:update-identity" => {
                let input = identity::parse_host_identity(payload)?;
                if local { self.update_local_identity(&input).await } else { update_remote_identity(servers, &server_id, &input).await }
            }
            "host-admin:restart-host" => {
                if local {
                    return Err(Failure::text(texts::HOST_RESTART_UNSUPPORTED));
                }
                let restart = (route::HOST_RESTART, json!({}), decode::accept_empty as decode::Decoder);
                remote::admin(servers, &server_id, cap::HOST_RESTART, texts::HOST_RESTART_UNSUPPORTED, restart.0, restart.1, restart.2)
                    .await
                    .map(|_| Value::Null)
            }
            "host-admin:rotate-host-key" => {
                if local {
                    self.services.host().rotate_identity_key().await?;
                    return Ok(Value::Null);
                }
                if !servers.supports_capability(&server_id, cap::HOST_KEY_ROTATION).await {
                    return Err(Failure::text(texts::HOST_KEY_ROTATION_UNSUPPORTED));
                }
                remote::post(servers, &server_id, route::HOST_KEY_ROTATE, json!({}), decode::accept_empty).await?;
                let _ = servers.refresh_identity(&server_id).await;
                Ok(Value::Null)
            }
            "host-admin:get-release-status" => {
                if local {
                    return Err(Failure::text(texts::HOST_UPDATE_UNSUPPORTED));
                }
                if !servers.supports_capability(&server_id, cap::HOST_RELEASE).await {
                    return Ok(Value::Null);
                }
                remote::post(servers, &server_id, route::HOST_RELEASE_STATUS, json!({}), decode::host_release_status).await
            }
            "host-admin:check-release" => {
                if local || !servers.supports_capability(&server_id, cap::HOST_RELEASE).await {
                    return Err(Failure::text(texts::HOST_UPDATE_UNSUPPORTED));
                }
                remote::post(servers, &server_id, route::HOST_RELEASE_CHECK, json!({}), decode::host_release_status).await
            }
            "host-admin:get-update-status" => self.update(local, servers, &server_id, route::HOST_UPDATE_STATUS, json!({})).await,
            "host-admin:check-for-update" => self.update(local, servers, &server_id, route::HOST_UPDATE_CHECK, json!({})).await,
            "host-admin:start-update" => {
                let restart = set::parse_restart_mode(present(payload))?;
                self.update(local, servers, &server_id, route::HOST_UPDATE_START, json!({ "restart": restart })).await
            }
            "host-admin:cancel-update" => self.update(local, servers, &server_id, route::HOST_UPDATE_CANCEL, json!({})).await,
            "host-admin:set-update-settings" => {
                let settings = set::parse_host_update_settings(present(payload))?;
                self.update(local, servers, &server_id, route::HOST_UPDATE_SETTINGS, settings).await
            }
            "host-admin:get-timezone" => {
                if local {
                    return self.timezone_settings().await;
                }
                remote::admin(servers, &server_id, cap::HOST_TIMEZONE, texts::HOST_TIMEZONE_UNSUPPORTED, route::HOST_TIMEZONE_SETTINGS, json!({}), decode::host_timezone_settings).await
            }
            "host-admin:set-timezone" => {
                let timezone = match payload {
                    None => return Err(Failure::invalid(texts::TIMEZONE_INVALID)),
                    Some(value) => set::parse_server_timezone(value)?,
                };
                if local {
                    put(&s.server_timezone, json!({ "timezone": timezone })).await?;
                    return self.timezone_settings().await;
                }
                remote::admin(servers, &server_id, cap::HOST_TIMEZONE, texts::HOST_TIMEZONE_UNSUPPORTED, route::HOST_TIMEZONE_UPDATE, json!({ "timezone": timezone }), decode::host_timezone_settings).await
            }
            "host-admin:get-voice-model" | "host-admin:change-voice-model" => self.voice_model(channel, local, servers, &server_id, payload).await,
            "host-admin:get-signal-home" | "host-admin:set-signal-home" => self.signal_home(channel, local, servers, &server_id, payload).await,
            "host-admin:get-turn-limits" => {
                if local {
                    return self.turn_limits().await;
                }
                remote::admin(servers, &server_id, cap::HOST_TURN_LIMITS, texts::HOST_TURN_LIMITS_UNSUPPORTED, route::HOST_TURN_LIMITS_SETTINGS, json!({}), decode::host_turn_limits).await
            }
            "host-admin:set-turn-limits" => {
                let input = set::parse_host_turn_limits_input(present(payload))?;
                if local {
                    put(&s.host_turn_limits, input).await?;
                    let saved = self.turn_limits().await?;
                    self.services.agents().turn_limits_changed().await;
                    return Ok(saved);
                }
                remote::admin(servers, &server_id, cap::HOST_TURN_LIMITS, texts::HOST_TURN_LIMITS_UNSUPPORTED, route::HOST_TURN_LIMITS_UPDATE, input, decode::host_turn_limits).await
            }
            "host-admin:get-personality" => {
                if local {
                    return get(&s.server_personality).await;
                }
                if !servers.supports_capability(&server_id, cap::HOST_PERSONALITY).await {
                    return Ok(json!({ "responseStyle": set::LEGACY_RESPONSE_STYLE }));
                }
                remote::post(servers, &server_id, route::HOST_PERSONALITY_SETTINGS, json!({}), decode::host_personality).await
            }
            "host-admin:set-personality" => {
                let personality = set::parse_server_personality(present(payload))?;
                if local {
                    let (before, after) = replace(&s.server_personality, personality).await?;
                    if before != after {
                        self.services.agents().response_style_changed().await;
                    }
                    return Ok(after);
                }
                remote::admin(servers, &server_id, cap::HOST_PERSONALITY, texts::HOST_PERSONALITY_UNSUPPORTED, route::HOST_PERSONALITY_UPDATE, personality, decode::host_personality).await
            }
            "host-admin:get-agent-memory-limit" => {
                if local {
                    let shared = Arc::clone(&self.agent_memory_limit);
                    return Ok(set::host_agent_memory_limit(&blocking(move || shared.get()).await?));
                }
                remote::admin(servers, &server_id, cap::AGENT_MEMORY_LIMIT, texts::AGENT_MEMORY_LIMIT_UNSUPPORTED, route::AGENT_MEMORY_LIMIT_SETTINGS, json!({}), decode::host_agent_memory_limit).await
            }
            "host-admin:set-agent-memory-limit" => {
                let limit = set::parse_memory_limit_count(present(payload))?;
                if local {
                    let saved = self.set_agent_memory_limit(set::agent_memory_limit_preference(limit)?).await?;
                    return Ok(set::host_agent_memory_limit(&saved));
                }
                remote::admin(servers, &server_id, cap::AGENT_MEMORY_LIMIT, texts::AGENT_MEMORY_LIMIT_UNSUPPORTED, route::AGENT_MEMORY_LIMIT_UPDATE, json!({ "limit": limit }), decode::host_agent_memory_limit).await
            }
            "host-admin:get-memory-review" => {
                if local {
                    return Ok(set::host_memory_review(&get(&s.memory_review).await?));
                }
                remote::admin(servers, &server_id, cap::MEMORY_REVIEW, texts::MEMORY_REVIEW_UNSUPPORTED, route::MEMORY_REVIEW_SETTINGS, json!({}), decode::host_memory_review).await
            }
            "host-admin:set-memory-review" => {
                let interval = set::parse_memory_review_count(present(payload))?;
                if local {
                    let saved = put(&s.memory_review, set::memory_review_preference(interval)?).await?;
                    return Ok(set::host_memory_review(&saved));
                }
                remote::admin(servers, &server_id, cap::MEMORY_REVIEW, texts::MEMORY_REVIEW_UNSUPPORTED, route::MEMORY_REVIEW_UPDATE, json!({ "interval": interval }), decode::host_memory_review).await
            }
            "host-admin:get-skill-learning" => {
                if local {
                    return Ok(set::host_skill_learning(&get(&s.skill_learning).await?));
                }
                remote::admin(servers, &server_id, cap::SKILL_LEARNING, texts::SKILL_LEARNING_UNSUPPORTED, route::SKILL_LEARNING_SETTINGS, json!({}), decode::host_skill_learning).await
            }
            "host-admin:set-skill-learning" => {
                let mode = set::parse_skill_learning_text(present(payload))?;
                if local {
                    if !SKILL_LEARNING_MODES.contains(&mode.as_str()) {
                        return Err(Failure::text("Skill learning mode is required."));
                    }
                    let (before, after) = replace(&s.skill_learning, json!({ "mode": mode })).await?;
                    let automatic = |value: &Value| value.get("mode").and_then(Value::as_str) == Some("automatic");
                    if before != after && automatic(&before) != automatic(&after) {
                        self.services.agents().skill_revision_changed().await;
                    }
                    return Ok(set::host_skill_learning(&after));
                }
                remote::admin(servers, &server_id, cap::SKILL_LEARNING, texts::SKILL_LEARNING_UNSUPPORTED, route::SKILL_LEARNING_UPDATE, json!({ "mode": mode }), decode::host_skill_learning).await
            }
            "host-admin:get-browsing-memory" => {
                if local {
                    return Ok(set::host_browsing_memory(&get(&s.browsing_memory).await?));
                }
                remote::admin(servers, &server_id, cap::BROWSING_MEMORY, texts::BROWSING_MEMORY_UNSUPPORTED, route::BROWSING_MEMORY_SETTINGS, json!({}), decode::host_browsing_memory).await
            }
            "host-admin:set-browsing-memory" => {
                let enabled = set::parse_browsing_memory_enabled(present(payload))?;
                if local {
                    let (before, after) = replace(&s.browsing_memory, json!({ "enabled": enabled })).await?;
                    if before != after && !enabled {
                        self.user_browsing().clear();
                    }
                    return Ok(set::host_browsing_memory(&after));
                }
                remote::admin(servers, &server_id, cap::BROWSING_MEMORY, texts::BROWSING_MEMORY_UNSUPPORTED, route::BROWSING_MEMORY_UPDATE, json!({ "enabled": enabled }), decode::host_browsing_memory).await
            }
            "host-admin:get-machine-alerts" => {
                if local {
                    return get(&s.machine_alerts).await;
                }
                remote::admin(servers, &server_id, cap::MACHINE_RESOURCES, texts::MACHINE_RESOURCES_UNSUPPORTED, route::MACHINE_ALERTS, json!({}), decode::machine_alert_settings).await
            }
            "host-admin:set-machine-alerts" => {
                let settings = set::parse_machine_alert_settings(present(payload))?;
                if local {
                    let monitor = self.machine_alerts();
                    if !monitor.can_be_responsible(settings["responsibleMemberId"].as_str()).await {
                        return Err(Failure::text(texts::MACHINE_ALERT_MEMBER_INVALID));
                    }
                    return monitor.set_alerts(settings).await;
                }
                remote::admin(servers, &server_id, cap::MACHINE_RESOURCES, texts::MACHINE_RESOURCES_UNSUPPORTED, route::MACHINE_ALERTS_UPDATE, settings, decode::machine_alert_settings).await
            }
            "host-admin:get-prompt-cache-ttl" => {
                if local {
                    return get(&s.prompt_cache_ttl).await;
                }
                remote::admin(servers, &server_id, cap::PROMPT_CACHE_TTL, texts::PROMPT_CACHE_TTL_UNSUPPORTED, route::PROMPT_CACHE_TTL_SETTINGS, json!({}), decode::prompt_cache_ttl_setting).await
            }
            "host-admin:set-prompt-cache-ttl" => {
                let ttl = set::parse_prompt_cache_ttl(present(payload))?;
                if local {
                    let (before, after) = replace(&s.prompt_cache_ttl, json!({ "ttl": ttl })).await?;
                    if before != after {
                        self.services.agents().notify_provider_settings_changed().await;
                    }
                    return Ok(after);
                }
                remote::admin(servers, &server_id, cap::PROMPT_CACHE_TTL, texts::PROMPT_CACHE_TTL_UNSUPPORTED, route::PROMPT_CACHE_TTL_UPDATE, json!({ "ttl": ttl }), decode::prompt_cache_ttl_setting).await
            }
            "host-admin:get-claude-user-setup" => {
                if local {
                    return get(&s.claude_user_setup).await;
                }
                remote::admin(servers, &server_id, cap::CLAUDE_USER_SETUP, texts::CLAUDE_USER_SETUP_UNSUPPORTED, route::CLAUDE_USER_SETUP_SETTINGS, json!({}), decode::claude_user_setup).await
            }
            "host-admin:set-claude-user-setup" => {
                let enabled = set::parse_claude_user_setup(present(payload))?;
                if local {
                    return self.set_noticed(&s.claude_user_setup, json!({ "enabled": enabled })).await;
                }
                remote::admin(servers, &server_id, cap::CLAUDE_USER_SETUP, texts::CLAUDE_USER_SETUP_UNSUPPORTED, route::CLAUDE_USER_SETUP_UPDATE, json!({ "enabled": enabled }), decode::claude_user_setup).await
            }
            "host-admin:get-claude-chrome" => {
                if local {
                    return get(&s.claude_chrome).await;
                }
                remote::admin(servers, &server_id, cap::CLAUDE_CHROME, texts::CLAUDE_CHROME_UNSUPPORTED, route::CLAUDE_CHROME_SETTINGS, json!({}), decode::claude_chrome).await
            }
            "host-admin:set-claude-chrome" => {
                let enabled = set::parse_claude_chrome(present(payload))?;
                if local {
                    return self.set_noticed(&s.claude_chrome, json!({ "enabled": enabled })).await;
                }
                remote::admin(servers, &server_id, cap::CLAUDE_CHROME, texts::CLAUDE_CHROME_UNSUPPORTED, route::CLAUDE_CHROME_UPDATE, json!({ "enabled": enabled }), decode::claude_chrome).await
            }
            "host-admin:get-advanced-features" => {
                if local {
                    return Ok(set::without_choice_marker(&get(&s.advanced_features).await?));
                }
                remote::admin(servers, &server_id, cap::ADVANCED_FEATURES, texts::ADVANCED_UNSUPPORTED, route::ADVANCED_FEATURES_SETTINGS, json!({}), decode::advanced_feature_settings).await
            }
            "host-admin:set-advanced-feature" => {
                let (feature, enabled) = set::decode_set_advanced_feature_input(present(payload))?;
                if local {
                    let store = Arc::clone(&s.advanced_features);
                    let stored = blocking(move || {
                        store.update(|current| {
                            let mut next = current.as_object().cloned().unwrap_or_default();
                            let chosen = next.get("remoteDesktopChosen") == Some(&Value::Bool(true));
                            next.insert(feature.clone(), Value::Bool(enabled));
                            next.insert("remoteDesktopChosen".into(), Value::Bool(chosen || feature == "remoteDesktop"));
                            Value::Object(next)
                        })
                    })
                    .await?;
                    return Ok(set::without_choice_marker(&stored));
                }
                remote::admin(servers, &server_id, cap::ADVANCED_FEATURES, texts::ADVANCED_UNSUPPORTED, route::ADVANCED_FEATURES_UPDATE, json!({ "feature": feature, "enabled": enabled }), decode::advanced_feature_settings).await
            }
            "host-admin:get-browser-switch" => {
                if local {
                    return get(&s.browser_switch).await;
                }
                remote::admin(servers, &server_id, cap::BROWSER_SWITCH, texts::BROWSER_UNSUPPORTED, route::BROWSER_SWITCH_SETTINGS, json!({}), decode::host_browser_switch).await
            }
            "host-admin:set-browser-switch" => {
                let enabled = set::parse_browser_switch(present(payload))?;
                if local {
                    let next = put(&s.browser_switch, json!({ "enabled": enabled })).await?;
                    if next.get("enabled") == Some(&Value::Bool(false)) {
                        self.browser().close_all().await?;
                    }
                    return Ok(next);
                }
                remote::admin(servers, &server_id, cap::BROWSER_SWITCH, texts::BROWSER_UNSUPPORTED, route::BROWSER_SWITCH_UPDATE, json!({ "enabled": enabled }), decode::host_browser_switch).await
            }
            "host-admin:get-browser-tab-limit" => {
                if local {
                    return get(&s.browser_tab_limit).await;
                }
                remote::admin(servers, &server_id, cap::BROWSER_TAB_LIMIT, texts::BROWSER_TAB_LIMIT_UNSUPPORTED, route::BROWSER_TAB_LIMIT_SETTINGS, json!({}), decode::host_browser_tab_limit).await
            }
            "host-admin:set-browser-tab-limit" => {
                let limit = set::parse_browser_tab_limit(present(payload))?;
                if local {
                    let next = put(&s.browser_tab_limit, json!({ "limit": limit })).await?;
                    self.browser().apply_agent_tab_limit().await?;
                    return Ok(next);
                }
                remote::admin(servers, &server_id, cap::BROWSER_TAB_LIMIT, texts::BROWSER_TAB_LIMIT_UNSUPPORTED, route::BROWSER_TAB_LIMIT_UPDATE, json!({ "limit": limit }), decode::host_browser_tab_limit).await
            }
            "host-admin:get-cache-expiry-compaction" => {
                if local {
                    return get(&s.cache_expiry_compaction).await;
                }
                remote::admin(servers, &server_id, cap::CACHE_EXPIRY_COMPACTION, texts::CACHE_EXPIRY_COMPACTION_UNSUPPORTED, route::CACHE_EXPIRY_COMPACTION_SETTINGS, json!({}), decode::cache_expiry_compaction).await
            }
            "host-admin:set-cache-expiry-compaction" => {
                let enabled = set::parse_cache_expiry_compaction(present(payload))?;
                if local {
                    return put(&s.cache_expiry_compaction, json!({ "enabled": enabled })).await;
                }
                remote::admin(servers, &server_id, cap::CACHE_EXPIRY_COMPACTION, texts::CACHE_EXPIRY_COMPACTION_UNSUPPORTED, route::CACHE_EXPIRY_COMPACTION_UPDATE, json!({ "enabled": enabled }), decode::cache_expiry_compaction).await
            }
            "host-admin:get-project-scaffold" => {
                if local {
                    return get(&s.project_scaffold).await;
                }
                remote::admin(servers, &server_id, cap::PROJECT_SCAFFOLD, texts::PROJECT_SCAFFOLD_UNSUPPORTED, route::PROJECT_SCAFFOLD_SETTINGS, json!({}), decode::project_scaffold).await
            }
            "host-admin:set-project-scaffold" => {
                let setting = set::parse_project_scaffold(present(payload))?;
                if local {
                    let current = get(&s.project_scaffold).await?;
                    if current.get("templateFolder").and_then(Value::as_str) != Some(setting.template_folder.as_str()) {
                        codebot_workflows::scaffold::check_template_folder(&setting.template_folder).map_err(Failure::text)?;
                    }
                    return put(&s.project_scaffold, setting.to_value()).await;
                }
                remote::admin(servers, &server_id, cap::PROJECT_SCAFFOLD, texts::PROJECT_SCAFFOLD_UNSUPPORTED, route::PROJECT_SCAFFOLD_UPDATE, setting.to_value(), decode::project_scaffold).await
            }
            "host-admin:get-claude-compact-window" => {
                if local {
                    return get(&s.claude_compact_window).await;
                }
                remote::admin(servers, &server_id, cap::CLAUDE_COMPACT_WINDOW, texts::CLAUDE_COMPACT_WINDOW_UNSUPPORTED, route::CLAUDE_COMPACT_WINDOW_SETTINGS, json!({}), decode::claude_compact_window).await
            }
            "host-admin:set-claude-compact-window" => {
                let tokens = match payload {
                    None => return Err(Failure::invalid("Invalid Claude compaction size.")),
                    Some(value) => set::parse_claude_compact_window(value)?,
                };
                if local {
                    return self.set_noticed(&s.claude_compact_window, json!({ "tokens": tokens })).await;
                }
                remote::admin(servers, &server_id, cap::CLAUDE_COMPACT_WINDOW, texts::CLAUDE_COMPACT_WINDOW_UNSUPPORTED, route::CLAUDE_COMPACT_WINDOW_UPDATE, json!({ "tokens": tokens }), decode::claude_compact_window).await
            }
            "host-admin:get-provider-environment"
            | "host-admin:set-provider-environment"
            | "host-admin:get-provider-instance"
            | "host-admin:set-provider-instance" => self.provider_settings(channel, local, servers, &server_id, payload).await,
            "host-admin:get-model-visibility" | "host-admin:set-model-visibility" | "host-admin:set-model-name" => {
                self.model_visibility(channel, local, servers, &server_id, payload).await
            }
            "host-admin:get-agent-access" | "host-admin:set-agent-access" | "host-admin:get-audit-log" => {
                self.agent_access(channel, local, servers, &server_id, payload).await
            }
            _ => Err(Failure::text(format!("Unknown hostAdmin channel: {channel}"))),
        }
    }

    /// The local branch of `updateIdentity`: the host changes its identity, then the local server of the list with the
    /// new host status.
    async fn update_local_identity(&self, input: &identity::IdentityInput) -> Outcome<Value> {
        let status = self.services.host().update_identity(input.to_host()).await?;
        let servers = self.services.servers().list().await;
        identity::with_local_host_summary(servers, &status)
            .into_iter()
            .find(|server| server.get("id").and_then(Value::as_str) == Some(LOCAL_SERVER_ID))
            .ok_or_else(|| Failure::text(texts::HOST_NO_SERVER))
    }

    /// `remoteUpdate`, and `localUpdate` for this computer.
    async fn update(&self, local: bool, servers: &dyn RemoteServers, server_id: &str, admin_route: &str, body: Value) -> Outcome<Value> {
        if local {
            return Err(Failure::text(texts::HOST_UPDATE_UNSUPPORTED));
        }
        let role = servers
            .list()
            .await
            .into_iter()
            .find(|server| server.get("id").and_then(Value::as_str) == Some(server_id))
            .and_then(|server| server.get("role").cloned());
        let member_route = (role.as_ref().and_then(Value::as_str) == Some("member")).then(|| route::member_update_route(admin_route)).flatten();
        if let Some(member_route) = member_route
            && servers.supports_capability(server_id, cap::HOST_MEMBER_UPDATE).await
        {
            return remote::post(servers, server_id, member_route, json!({}), decode::host_update_status).await;
        }
        remote::admin(servers, server_id, cap::HOST_UPDATE, texts::HOST_UPDATE_UNSUPPORTED, admin_route, body, decode::host_update_status).await
    }

    /// `serverTimezone.get()`.
    async fn timezone_settings(&self) -> Outcome<Value> {
        let chosen = get(&self.stores.server_timezone).await?;
        Ok(json!({ "timezone": field(&chosen, "timezone"), "systemTimezone": (self.system_timezone)() }))
    }

    /// `hostTurnLimits.get()`.
    async fn turn_limits(&self) -> Outcome<Value> {
        let saved = get(&self.stores.host_turn_limits).await?;
        let automatic = self.host_memory().turn_limit().map_or(Value::Null, int);
        Ok(json!({
            "turnLimit": field(&saved, "turnLimit"),
            "agentTaskLimit": field(&saved, "agentTaskLimit"),
            "automaticTurnLimit": automatic,
            "defaultAgentTaskLimit": set::AGENT_TASK_LIMIT_DEFAULT,
        }))
    }

    /// The `set` of the Claude switches and the compaction size: the agent service hears of a change of the value
    /// (`notifyProviderSettingsChanged`).
    async fn set_noticed(&self, store: &Arc<Store>, value: Value) -> Outcome<Value> {
        let (before, after) = replace(store, value).await?;
        if before != after {
            self.services.agents().notify_provider_settings_changed().await;
        }
        Ok(after)
    }
}

/// The remote branch of `updateIdentity`.
async fn update_remote_identity(servers: &dyn RemoteServers, server_id: &str, input: &identity::IdentityInput) -> Outcome<Value> {
    let changes_identity = input.changes_identity();
    if changes_identity && !servers.supports_capability(server_id, cap::HOST_ADMIN).await {
        return Err(Failure::text(texts::IDENTITY_LOCAL_ONLY));
    }
    if input.appearance.is_some() && !servers.supports_capability(server_id, cap::HOST_APPEARANCE).await {
        return Err(Failure::text(texts::HOST_IDENTITY_UNSUPPORTED));
    }
    if changes_identity {
        remote::post(servers, server_id, route::HOST_ADMIN_IDENTITY, input.wire(), decode::accept_empty).await?;
    }
    if let Some(appearance) = &input.appearance {
        let mut body = Map::new();
        body.insert("appearance".into(), appearance.clone());
        remote::post(servers, server_id, route::HOST_APPEARANCE, Value::Object(body), decode::accept_empty).await?;
        let applied = servers.apply_appearance(server_id, appearance.clone()).await;
        if !changes_identity {
            return applied.map_err(Failure::from);
        }
        applied?;
    }
    servers.refresh_identity(server_id).await.map_err(Failure::from)
}
