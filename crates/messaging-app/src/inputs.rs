//! The input checks of the `messaging` channels: src/main/ipc/messaging-inputs.ts, the scope of the `host-*` channels
//! (`parseAgentRequest`, `agentRequest`, `agentScope` of src/main/ipc/agent-inputs.ts) and the checks of
//! packages/contracts (`parseDiscordAllowedRoles`, `isAgentProvider`, `isAgentModel`, `isReasoningEffort`,
//! `MESSAGING_DIRECT_LIMITS`). Same order of checks and same texts; a failed check is a plain `Error` there (no
//! reference).
use codebot_messaging::js::{js_trim, utf16_len};
use codebot_messaging::types::Platform;
use serde_json::{Map, Value};

use crate::error::{AppError, AppResult};
use crate::texts::INVALID_REQUEST;

/// `INPUT_LIMITS.identifier`.
pub const IDENTIFIER_LIMIT: usize = 128;
/// `MESSAGING_DIRECT_LIMITS.token`.
pub const DIRECT_TOKEN_LIMIT: usize = 512;
/// `MESSAGING_DIRECT_LIMITS.placeId`.
pub const DIRECT_PLACE_ID_LIMIT: usize = 64;
/// `MESSAGING_LIMITS.allowedRoles`.
pub const ALLOWED_ROLES_LIMIT: usize = 50;
/// `MESSAGING_LIMITS.roleName`.
pub const ROLE_NAME_LIMIT: usize = 100;

/// `AGENT_PROVIDERS` (packages/contracts/src/agent-providers.ts).
pub const AGENT_PROVIDERS: &[&str] = &[
    "codex",
    "claude",
    "grok",
    "opencode",
    "antigravity",
    "cursor",
    "cline",
    "pi",
    "muse",
    "inception",
    "deepseek",
    "openrouter",
    "hermes",
    "acp",
    "kimi",
    "devin",
    "copilot",
    "mistral",
];

/// `AGENT_REASONING_EFFORTS` (packages/contracts/src/ipc-agent-identity.ts).
pub const AGENT_REASONING_EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

fn invalid() -> AppError {
    AppError::invalid(INVALID_REQUEST)
}

/// `isObject` (`isDynamicRecord`): an object that is not an array or null.
pub(crate) fn object(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

fn record(value: &Value) -> AppResult<&Map<String, Value>> {
    object(value).ok_or_else(invalid)
}

/// `requireString(value, field, maxLength)` of src/main/ipc/validation.ts: a string with more than white space
/// (JavaScript's `trim`), at most `max` UTF-16 units.
pub(crate) fn require_string(value: Option<&Value>, field: &str, max: usize) -> AppResult<String> {
    let text = match value {
        Some(Value::String(text)) if !js_trim(text).is_empty() => text,
        _ => return Err(AppError::invalid(format!("{field} is required."))),
    };
    if utf16_len(text) > max {
        return Err(AppError::invalid(format!("{field} is too long.")));
    }
    Ok(text.clone())
}

/// `agentRequest(decode)`: the server of a scoped call (`parseAgentRequest`), then its decoded payload.
pub(crate) fn agent_request<T>(params: &Value, decode: impl FnOnce(&Value) -> AppResult<T>) -> AppResult<(String, T)> {
    let request = object(params).ok_or_else(|| AppError::invalid("Invalid agent request."))?;
    let server_id = require_string(request.get("serverId"), "serverId", IDENTIFIER_LIMIT)?;
    let payload = request.get("payload").unwrap_or(&Value::Null);
    Ok((server_id, decode(payload)?))
}

/// `agentScope`: only the server of a scoped call (the payload is not read).
pub(crate) fn agent_scope(params: &Value) -> AppResult<String> {
    agent_request(params, |_| Ok(())).map(|(server_id, ())| server_id)
}

/// `parsePlatform`: one of `CONNECTOR_MESSAGING_PLATFORMS` (Slack, Discord, Telegram).
pub(crate) fn parse_platform(value: Option<&Value>) -> AppResult<Platform> {
    match value.and_then(Value::as_str) {
        Some("slack") => Ok(Platform::Slack),
        Some("discord") => Ok(Platform::Discord),
        Some("telegram") => Ok(Platform::Telegram),
        _ => Err(invalid()),
    }
}

/// `parseMessagingWorkspaceInput`: `{ workspaceId }`.
pub(crate) fn parse_messaging_workspace_input(value: &Value) -> AppResult<String> {
    let input = record(value)?;
    require_string(input.get("workspaceId"), "Workspace id", IDENTIFIER_LIMIT)
}

/// `SetMessagingEnabledInput`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SetEnabledInput {
    pub workspace_id: String,
    pub enabled: bool,
}

/// `parseSetMessagingEnabledInput`.
pub(crate) fn parse_set_messaging_enabled_input(value: &Value) -> AppResult<SetEnabledInput> {
    let input = record(value)?;
    let Some(enabled) = input.get("enabled").and_then(Value::as_bool) else {
        return Err(invalid());
    };
    Ok(SetEnabledInput {
        workspace_id: require_string(input.get("workspaceId"), "Workspace id", IDENTIFIER_LIMIT)?,
        enabled,
    })
}

/// `ConnectTelegramChatInput["place"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TelegramPlace {
    Group,
    Direct,
}

impl TelegramPlace {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            TelegramPlace::Group => "group",
            TelegramPlace::Direct => "direct",
        }
    }
}

fn telegram_place(value: Option<&Value>) -> Option<TelegramPlace> {
    match value.and_then(Value::as_str) {
        Some("group") => Some(TelegramPlace::Group),
        Some("direct") => Some(TelegramPlace::Direct),
        _ => None,
    }
}

/// `parseConnectTelegramChatInput`: `{ place: "group" | "direct" }`.
pub(crate) fn parse_connect_telegram_chat_input(value: &Value) -> AppResult<TelegramPlace> {
    telegram_place(record(value)?.get("place")).ok_or_else(invalid)
}

/// `AddTelegramOrchestratorInput`: the model of a new orchestrator, each part optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OrchestratorInput {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
}

/// `isAgentModel`: 1 to 160 characters, a letter or digit first, then letters, digits and `._:/[],=-`.
pub(crate) fn is_agent_model(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    value.len() <= 160
        && first.is_ascii_alphanumeric()
        && chars.all(|c| c.is_ascii_alphanumeric() || "._:/[],=-".contains(c))
}

/// `parseAddTelegramOrchestratorInput`: a present `provider`, `model` or `reasoningEffort` must be valid.
pub(crate) fn parse_add_telegram_orchestrator_input(value: &Value) -> AppResult<OrchestratorInput> {
    let input = record(value)?;
    let mut result = OrchestratorInput::default();
    if let Some(provider) = input.get("provider") {
        match provider.as_str() {
            Some(provider) if AGENT_PROVIDERS.contains(&provider) => result.provider = Some(provider.to_owned()),
            _ => return Err(invalid()),
        }
    }
    if let Some(model) = input.get("model") {
        match model.as_str() {
            Some(model) if is_agent_model(model) => result.model = Some(model.to_owned()),
            _ => return Err(invalid()),
        }
    }
    if let Some(effort) = input.get("reasoningEffort") {
        match effort.as_str() {
            Some(effort) if AGENT_REASONING_EFFORTS.contains(&effort) => {
                result.reasoning_effort = Some(effort.to_owned());
            }
            _ => return Err(invalid()),
        }
    }
    Ok(result)
}

/// `parseAddMessagingOrchestratorInput`: the workspace first, then the model.
pub(crate) fn parse_add_messaging_orchestrator_input(value: &Value) -> AppResult<(String, OrchestratorInput)> {
    let input = record(value)?;
    let workspace_id = require_string(input.get("workspaceId"), "Workspace id", IDENTIFIER_LIMIT)?;
    Ok((workspace_id, parse_add_telegram_orchestrator_input(value)?))
}

/// `parseHostMessagingPlatformInput`: `{ platform }`.
pub(crate) fn parse_host_messaging_platform_input(value: &Value) -> AppResult<Platform> {
    parse_platform(record(value)?.get("platform"))
}

/// `HostMessagingConnectInput`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HostConnectInput {
    pub platform: Platform,
    pub place: Option<TelegramPlace>,
}

/// `parseHostMessagingConnectInput`: `place` must be there, `null`, `"group"` or `"direct"`; then the platform.
pub(crate) fn parse_host_messaging_connect_input(value: &Value) -> AppResult<HostConnectInput> {
    let input = record(value)?;
    let place = match input.get("place") {
        Some(Value::Null) => None,
        other => Some(telegram_place(other).ok_or_else(invalid)?),
    };
    Ok(HostConnectInput { platform: parse_platform(input.get("platform"))?, place })
}

/// `parseHostMessagingWorkspaceInput`: the platform, then the workspace.
pub(crate) fn parse_host_messaging_workspace_input(value: &Value) -> AppResult<(Platform, String)> {
    let platform = parse_platform(record(value)?.get("platform"))?;
    Ok((platform, parse_messaging_workspace_input(value)?))
}

/// `parseHostSetMessagingEnabledInput`: the platform, then `enabled`, then the workspace.
pub(crate) fn parse_host_set_messaging_enabled_input(value: &Value) -> AppResult<(Platform, SetEnabledInput)> {
    let platform = parse_platform(record(value)?.get("platform"))?;
    Ok((platform, parse_set_messaging_enabled_input(value)?))
}

/// `parseHostAddMessagingOrchestratorInput`: the platform, then the workspace (`null`: the shared orchestrator).
pub(crate) fn parse_host_add_messaging_orchestrator_input(value: &Value) -> AppResult<(Platform, Option<String>)> {
    let input = record(value)?;
    let platform = parse_platform(input.get("platform"))?;
    let workspace_id = match input.get("workspaceId") {
        Some(Value::Null) => None,
        other => Some(require_string(other, "Workspace id", IDENTIFIER_LIMIT)?),
    };
    Ok((platform, workspace_id))
}

/// `MessagingRole`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Role {
    pub id: String,
    pub name: String,
}

/// `isMessagingRole`: an id of 1 to 24 digits, a name of at most 100 UTF-16 units.
fn role(value: &Value) -> Option<Role> {
    let role = object(value)?;
    let id = role.get("id")?.as_str()?;
    let name = role.get("name")?.as_str()?;
    let id_ok = (1..=24).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit());
    (id_ok && utf16_len(name) <= ROLE_NAME_LIMIT).then(|| Role { id: id.to_owned(), name: name.to_owned() })
}

/// `parseDiscordAllowedRoles`: at most 50 roles, each valid, no id twice.
pub(crate) fn parse_discord_allowed_roles(value: Option<&Value>) -> Option<Vec<Role>> {
    let list = value?.as_array()?;
    if list.len() > ALLOWED_ROLES_LIMIT {
        return None;
    }
    let roles: Vec<Role> = list.iter().map(role).collect::<Option<_>>()?;
    let mut ids: Vec<&str> = roles.iter().map(|role| role.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    (ids.len() == roles.len()).then_some(roles)
}

/// `parseSetDiscordAccessInput`: the roles, then the workspace.
pub(crate) fn parse_set_discord_access_input(value: &Value) -> AppResult<(String, Vec<Role>)> {
    let input = record(value)?;
    let roles = parse_discord_allowed_roles(input.get("allowedRoles")).ok_or_else(invalid)?;
    Ok((require_string(input.get("workspaceId"), "Workspace id", IDENTIFIER_LIMIT)?, roles))
}

/// `MessagingDirectInput`.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct DirectInput {
    pub platform: Platform,
    pub bot_token: String,
    pub app_token: Option<String>,
    pub place: Option<String>,
}

impl std::fmt::Debug for DirectInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectInput")
            .field("platform", &self.platform)
            .field("place", &self.place)
            .finish_non_exhaustive()
    }
}

fn direct_token(value: Option<&Value>) -> AppResult<String> {
    match value.and_then(Value::as_str) {
        Some(token) if utf16_len(token) <= DIRECT_TOKEN_LIMIT => Ok(token.to_owned()),
        _ => Err(invalid()),
    }
}

/// `parseMessagingDirectInput`: the platform, the bot token, then a present app token and place.
pub(crate) fn parse_messaging_direct_input(value: &Value) -> AppResult<DirectInput> {
    let input = record(value)?;
    let platform = parse_platform(input.get("platform"))?;
    let bot_token = direct_token(input.get("botToken"))?;
    let app_token = match input.get("appToken") {
        Some(token) => Some(direct_token(Some(token))?),
        None => None,
    };
    let place = match input.get("place") {
        Some(place) => Some(require_string(Some(place), "Place id", DIRECT_PLACE_ID_LIMIT)?),
        None => None,
    };
    Ok(DirectInput { platform, bot_token, app_token, place })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text<T: std::fmt::Debug>(result: AppResult<T>) -> String {
        result.unwrap_err().message
    }

    #[test]
    fn the_checks_run_in_the_order_of_typescript() {
        assert_eq!(text(parse_set_messaging_enabled_input(&json!({ "enabled": "x" }))), INVALID_REQUEST);
        assert_eq!(text(parse_set_messaging_enabled_input(&json!({ "enabled": true }))), "Workspace id is required.");
        assert_eq!(text(parse_messaging_workspace_input(&json!({ "workspaceId": " \u{feff} " }))), "Workspace id is required.");
        assert_eq!(text(parse_messaging_workspace_input(&json!({ "workspaceId": "x".repeat(129) }))), "Workspace id is too long.");
        assert_eq!(text(parse_host_messaging_connect_input(&json!({ "platform": "slack" }))), INVALID_REQUEST);
        assert_eq!(
            parse_host_messaging_connect_input(&json!({ "platform": "slack", "place": null })).unwrap(),
            HostConnectInput { platform: Platform::Slack, place: None }
        );
        assert_eq!(text(parse_host_messaging_workspace_input(&json!({ "platform": "whatsapp", "workspaceId": "w" }))), INVALID_REQUEST);
        assert_eq!(
            text(parse_add_messaging_orchestrator_input(&json!({ "provider": "nobody" }))),
            "Workspace id is required."
        );
        assert_eq!(
            text(parse_set_discord_access_input(&json!({ "allowedRoles": [{ "id": "1", "name": "a" }] }))),
            "Workspace id is required."
        );
        assert_eq!(text(parse_set_discord_access_input(&json!({ "workspaceId": "g" }))), INVALID_REQUEST);
        assert_eq!(text(agent_scope(&json!([]))), "Invalid agent request.");
        assert_eq!(text(agent_scope(&json!({ "serverId": "" }))), "serverId is required.");
        assert_eq!(text(agent_scope(&json!({ "serverId": "s".repeat(129) }))), "serverId is too long.");
        assert_eq!(agent_scope(&json!({ "serverId": "local" })).unwrap(), "local");
    }

    #[test]
    fn the_orchestrator_model_is_checked() {
        let input = json!({ "provider": "claude", "model": "claude-opus-4[1m]", "reasoningEffort": "xhigh" });
        let parsed = parse_add_telegram_orchestrator_input(&input).unwrap();
        assert_eq!(parsed.provider.as_deref(), Some("claude"));
        assert_eq!(parsed.model.as_deref(), Some("claude-opus-4[1m]"));
        assert_eq!(parsed.reasoning_effort.as_deref(), Some("xhigh"));
        for bad in [json!({ "provider": null }), json!({ "model": "-x" }), json!({ "model": "" }), json!({ "reasoningEffort": "huge" })] {
            assert_eq!(text(parse_add_telegram_orchestrator_input(&bad)), INVALID_REQUEST);
        }
        assert!(is_agent_model(&"a".repeat(160)));
        assert!(!is_agent_model(&"a".repeat(161)));
    }

    #[test]
    fn roles_are_unique_digits_with_short_names() {
        let roles = json!([{ "id": "12", "name": "Admins", "color": 1 }, { "id": "13", "name": "" }]);
        assert_eq!(parse_discord_allowed_roles(Some(&roles)).unwrap().len(), 2);
        assert!(parse_discord_allowed_roles(Some(&json!([{ "id": "1", "name": "a" }, { "id": "1", "name": "b" }]))).is_none());
        assert!(parse_discord_allowed_roles(Some(&json!([{ "id": "x", "name": "a" }]))).is_none());
        assert!(parse_discord_allowed_roles(Some(&json!([{ "id": "1".repeat(25), "name": "a" }]))).is_none());
        assert!(parse_discord_allowed_roles(Some(&json!([{ "id": "1", "name": "n".repeat(101) }]))).is_none());
        let many: Vec<Value> = (0..51).map(|i| json!({ "id": i.to_string(), "name": "r" })).collect();
        assert!(parse_discord_allowed_roles(Some(&Value::Array(many))).is_none());
    }

    #[test]
    fn direct_input_checks_tokens_and_place() {
        let parsed = parse_messaging_direct_input(&json!({ "platform": "slack", "botToken": "", "appToken": "xapp" })).unwrap();
        assert_eq!(parsed.bot_token, "");
        assert_eq!(parsed.app_token.as_deref(), Some("xapp"));
        assert_eq!(text(parse_messaging_direct_input(&json!({ "platform": "slack", "botToken": "t", "appToken": null }))), INVALID_REQUEST);
        assert_eq!(text(parse_messaging_direct_input(&json!({ "platform": "slack", "botToken": "t".repeat(513) }))), INVALID_REQUEST);
        assert_eq!(text(parse_messaging_direct_input(&json!({ "platform": "discord", "botToken": "t", "place": " " }))), "Place id is required.");
        assert_eq!(
            text(parse_messaging_direct_input(&json!({ "platform": "discord", "botToken": "t", "place": "1".repeat(65) }))),
            "Place id is too long."
        );
    }
}
