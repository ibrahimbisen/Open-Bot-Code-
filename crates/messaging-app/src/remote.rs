//! The remote branches of the `messaging:host-*` channels (src/main/ipc/messaging-handlers.ts): a joined server's
//! connections, over the team API's connectors routes (`connectors-v1`, `discord-access-v1`), with the decoders and
//! checks of packages/contracts/src/ipc-messaging.ts.
use codebot_app_services::{Decoder, RemoteRequestInit};
use codebot_messaging::js::utf16_len;
use codebot_messaging::types::Platform;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

use crate::app::MessagingApp;
use crate::bindings::service_error;
use crate::connect::RelayedPlatform;
use crate::error::{AppError, AppResult};
use crate::inputs::IDENTIFIER_LIMIT;
use crate::texts;

/// `CONNECTORS_CAPABILITY`.
pub const CONNECTORS_CAPABILITY: &str = "connectors-v1";
/// `DISCORD_ACCESS_CAPABILITY`.
pub const DISCORD_ACCESS_CAPABILITY: &str = "discord-access-v1";

/// `CONNECTORS_ROUTES` of the messaging connections.
pub mod routes {
    pub const OVERVIEW: &str = "/v1/admin/connectors/messaging/overview";
    pub const CONNECT: &str = "/v1/admin/connectors/messaging/connect";
    pub const DISCONNECT: &str = "/v1/admin/connectors/messaging/disconnect";
    pub const RECONNECT: &str = "/v1/admin/connectors/messaging/reconnect";
    pub const ENABLED: &str = "/v1/admin/connectors/messaging/enabled";
    pub const ORCHESTRATOR: &str = "/v1/admin/connectors/messaging/orchestrator";
    /// `DISCORD_ACCESS_ROUTES`.
    pub const DISCORD_ACCESS: &str = "/v1/admin/connectors/discord/access";
    pub const DISCORD_ROLES: &str = "/v1/admin/connectors/discord/roles";
    pub const DISCORD_ACCESS_UPDATE: &str = "/v1/admin/connectors/discord/access/update";
}

/// `MESSAGING_LIMITS` and the other bounds the checks use.
const NAME_LIMIT: usize = 256;
const SCOPE_LIMIT: usize = 64;
const SCOPES_LIMIT: usize = 32;
const ROLE_NAME_LIMIT: usize = 100;
const ALLOWED_ROLES_LIMIT: usize = 50;
const ROLES_LIMIT: usize = 250;
/// `TELEGRAM_ROUTE_CHATS_LIMIT`: the most connections of a host overview.
const HOST_CONNECTIONS_LIMIT: usize = 64;
const STATES: [&str; 12] = [
    "connecting",
    "connected",
    "reconnecting",
    "paused",
    "invalid_token",
    "missing_scope",
    "rate_limited",
    "secret_storage_unavailable",
    "error",
    "relay_unavailable",
    "removed",
    "not_linked",
];
const CREDENTIAL_STATES: [&str; 3] = ["missing", "saved", "unreadable"];
const PLATFORMS: [&str; 4] = ["slack", "discord", "telegram", "whatsapp"];
const MODES: [&str; 2] = ["relay", "direct"];

/// `isBoundedString`: a string of at most `max` UTF-16 units.
fn bounded(value: Option<&Value>, max: usize) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| utf16_len(text) <= max)
}

fn nullable_bounded(value: Option<&Value>, max: usize) -> bool {
    matches!(value, Some(Value::Null)) || bounded(value, max)
}

/// `isIdentifier`.
fn identifier(value: Option<&Value>) -> bool {
    bounded(value, IDENTIFIER_LIMIT) && value.and_then(Value::as_str).is_some_and(|text| !text.is_empty())
}

fn one_of(value: Option<&Value>, names: &[&str]) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| names.contains(&text))
}

/// `isScopeList`.
fn scope_list(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_array)
        .is_some_and(|list| list.len() <= SCOPES_LIMIT && list.iter().all(|scope| bounded(Some(scope), SCOPE_LIMIT)))
}

/// `isMessagingConnection`.
fn is_connection(value: &Value) -> bool {
    let Some(record) = value.as_object() else { return false };
    identifier(record.get("workspaceId"))
        && one_of(record.get("platform"), &PLATFORMS)
        && record.get("enabled").is_some_and(Value::is_boolean)
        && one_of(record.get("state"), &STATES)
        && bounded(record.get("workspaceName"), NAME_LIMIT)
        && nullable_bounded(record.get("botUserId"), NAME_LIMIT)
        && scope_list(record.get("missingScopes"))
        && nullable_bounded(record.get("retryAt"), 64)
        && one_of(record.get("credentials"), &CREDENTIAL_STATES)
        && (matches!(record.get("orchestratorAgentId"), Some(Value::Null))
            || identifier(record.get("orchestratorAgentId")))
        && (record.get("mode").is_none() || one_of(record.get("mode"), &MODES))
}

/// `decodeHostMessagingOverview`: a state or credential state this app does not know becomes `error` or
/// `unreadable`; then every connection must pass `isMessagingConnection`.
pub fn decode_host_overview(value: &Value) -> Result<Value, String> {
    let invalid = || "Invalid messaging response.".to_owned();
    let list = value
        .as_object()
        .and_then(|record| record.get("connections"))
        .and_then(Value::as_array)
        .filter(|list| list.len() <= HOST_CONNECTIONS_LIMIT)
        .ok_or_else(invalid)?;
    let mut connections = Vec::with_capacity(list.len());
    for connection in list {
        let mut connection = connection.clone();
        if let Some(record) = connection.as_object_mut() {
            if !one_of(record.get("state"), &STATES) {
                record.insert("state".into(), json!("error"));
            }
            if !one_of(record.get("credentials"), &CREDENTIAL_STATES) {
                record.insert("credentials".into(), json!("unreadable"));
            }
        }
        if !is_connection(&connection) {
            return Err(invalid());
        }
        connections.push(connection);
    }
    Ok(json!({ "connections": connections }))
}

fn role_id(value: Option<&Value>) -> bool {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| Regex::new(r"^[0-9]{1,24}$").expect("a valid pattern"));
    value.and_then(Value::as_str).is_some_and(|id| pattern.is_match(id))
}

/// `isMessagingRole`.
fn is_role(value: &Value) -> bool {
    value.as_object().is_some_and(|record| role_id(record.get("id")) && bounded(record.get("name"), ROLE_NAME_LIMIT))
}

fn role_list(value: Option<&Value>, limit: usize) -> bool {
    value.and_then(Value::as_array).is_some_and(|list| list.len() <= limit && list.iter().all(is_role))
}

/// `decodeDiscordAccess` (`isDiscordAccess`).
pub fn decode_discord_access(value: &Value) -> Result<Value, String> {
    if value.as_object().is_some_and(|record| role_list(record.get("allowedRoles"), ALLOWED_ROLES_LIMIT)) {
        Ok(value.clone())
    } else {
        Err("Invalid Discord access response.".to_owned())
    }
}

/// `decodeDiscordRoles` (`isDiscordRoleList`).
pub fn decode_discord_roles(value: &Value) -> Result<Value, String> {
    if value.as_object().is_some_and(|record| role_list(record.get("roles"), ROLES_LIMIT)) {
        Ok(value.clone())
    } else {
        Err("Invalid Discord roles response.".to_owned())
    }
}

/// `decodeOrchestrator` (`isAddMessagingOrchestratorResult`).
pub fn decode_orchestrator(value: &Value) -> Result<Value, String> {
    let valid = value.as_object().is_some_and(|record| {
        identifier(record.get("agentId"))
            && (matches!(record.get("sectionId"), Some(Value::Null)) || identifier(record.get("sectionId")))
    });
    if valid { Ok(value.clone()) } else { Err("Invalid messaging orchestrator response.".to_owned()) }
}

/// `decodePage`: `{ url, nonce }`, each a string or null.
pub fn decode_page(value: &Value) -> Result<Value, String> {
    let Some(record) = value.as_object() else {
        return Err("Invalid messaging page.".to_owned());
    };
    let mut page = Map::new();
    for field in ["url", "nonce"] {
        match record.get(field) {
            Some(text @ (Value::Null | Value::String(_))) => {
                page.insert(field.into(), text.clone());
            }
            _ => return Err(format!("Invalid {field}.")),
        }
    }
    Ok(Value::Object(page))
}

/// `decodeEmpty`.
pub fn decode_empty(_value: &Value) -> Result<Value, String> {
    Ok(Value::Null)
}

/// `MESSAGING_PAGE_HOSTS`.
fn page_host(platform: Platform) -> &'static str {
    match platform {
        Platform::Slack => "slack.com",
        Platform::Discord => "discord.com",
        Platform::Telegram => "t.me",
        Platform::Whatsapp => "",
    }
}

/// `messagingPage`: an `https` page on the platform's host, without a port; the address as the URL parser writes
/// it.
pub fn messaging_page(platform: Platform, address: &str) -> Option<String> {
    let url = url::Url::parse(address).ok()?;
    let host = page_host(platform);
    (url.scheme() == "https" && !host.is_empty() && url.host_str() == Some(host) && url.port().is_none())
        .then(|| url.to_string())
}

impl MessagingApp {
    /// `post`: a connectors call on a joined server.
    pub(crate) async fn remote_post(
        &self,
        server_id: &str,
        path: &str,
        decoder: Decoder,
        body: Value,
    ) -> AppResult<Value> {
        self.remote_call(server_id, CONNECTORS_CAPABILITY, texts::CONNECTORS_UNSUPPORTED, path, decoder, body).await
    }

    /// `postAccess`: a Discord access call on a joined server.
    pub(crate) async fn remote_access(
        &self,
        server_id: &str,
        path: &str,
        decoder: Decoder,
        body: Value,
    ) -> AppResult<Value> {
        self.remote_call(server_id, DISCORD_ACCESS_CAPABILITY, texts::DISCORD_ACCESS_UNSUPPORTED, path, decoder, body)
            .await
    }

    async fn remote_call(
        &self,
        server_id: &str,
        capability: &str,
        unsupported: &str,
        path: &str,
        decoder: Decoder,
        body: Value,
    ) -> AppResult<Value> {
        let servers = self.services().servers();
        if !servers.supports_capability(server_id, capability).await {
            return Err(AppError::new(unsupported));
        }
        servers.request_decoded(server_id, path, RemoteRequestInit::post(body), decoder).await.map_err(service_error)
    }

    /// `open`: the install page a joined server sent, when it is one of the platform's pages. A Slack or Discord
    /// install is remembered for that server, so that its deep link goes back there.
    pub(crate) async fn open_remote_page(&self, server_id: &str, platform: Platform, page: &Value) -> AppResult<()> {
        let Some(url) = page.get("url").and_then(Value::as_str) else {
            return Ok(());
        };
        let Some(address) = messaging_page(platform, url) else {
            return Err(AppError::new(texts::CONNECTOR_PAGE_REFUSED));
        };
        let relayed = match platform {
            Platform::Slack => Some(RelayedPlatform::Slack),
            Platform::Discord => Some(RelayedPlatform::Discord),
            _ => None,
        };
        if let (Some(relayed), Some(nonce)) = (relayed, page.get("nonce").and_then(Value::as_str)) {
            self.relayed.remember(relayed, nonce, server_id);
            #[cfg(test)]
            self.bindings.test.note(
                json!({ "call": "remember", "platform": relayed.as_str(), "nonce": nonce, "serverId": server_id }),
            );
        }
        self.bindings.open_link(&address).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection() -> Value {
        json!({
            "workspaceId": "T1",
            "platform": "slack",
            "enabled": true,
            "state": "connected",
            "workspaceName": "Team",
            "botUserId": null,
            "missingScopes": [],
            "retryAt": null,
            "credentials": "saved",
            "orchestratorAgentId": null,
        })
    }

    #[test]
    fn host_overview_normalizes_unknown_states() {
        let mut odd = connection();
        odd["state"] = json!("sleeping");
        odd["credentials"] = json!(7);
        let decoded = decode_host_overview(&json!({ "connections": [odd] })).unwrap();
        assert_eq!(decoded["connections"][0]["state"], "error");
        assert_eq!(decoded["connections"][0]["credentials"], "unreadable");
        let keys: Vec<&str> = decoded["connections"][0].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys[3], "state");
        let mut bad = connection();
        bad["mode"] = Value::Null;
        assert_eq!(decode_host_overview(&json!({ "connections": [bad] })), Err("Invalid messaging response.".into()));
        assert!(decode_host_overview(&json!({ "connections": vec![connection(); 65] })).is_err());
        assert!(decode_host_overview(&json!({ "connections": vec![connection(); 64] })).is_ok());
    }

    #[test]
    fn roles_and_results() {
        assert!(decode_discord_access(&json!({ "allowedRoles": [{ "id": "123", "name": "Admins" }] })).is_ok());
        assert!(decode_discord_access(&json!({ "allowedRoles": [{ "id": "x1", "name": "Admins" }] })).is_err());
        assert!(decode_discord_roles(&json!({ "roles": [] })).is_ok());
        assert!(decode_orchestrator(&json!({ "agentId": "a1", "sectionId": null })).is_ok());
        assert!(decode_orchestrator(&json!({ "agentId": "", "sectionId": null })).is_err());
        assert_eq!(decode_page(&json!({ "url": null, "nonce": "n" })).unwrap(), json!({ "url": null, "nonce": "n" }));
        assert_eq!(decode_page(&json!({ "url": "x" })), Err("Invalid nonce.".into()));
        assert_eq!(decode_page(&json!([])), Err("Invalid messaging page.".into()));
    }

    #[test]
    fn pages_only_on_the_platform_host() {
        assert_eq!(
            messaging_page(Platform::Slack, "https://slack.com:443/oauth?x=1").as_deref(),
            Some("https://slack.com/oauth?x=1")
        );
        assert_eq!(messaging_page(Platform::Slack, "https://evil.com/oauth"), None);
        assert_eq!(messaging_page(Platform::Slack, "http://slack.com/oauth"), None);
        assert_eq!(messaging_page(Platform::Discord, "https://discord.com:8443/x"), None);
        assert_eq!(messaging_page(Platform::Telegram, "https://t.me/bot?start=1").as_deref(), Some("https://t.me/bot?start=1"));
    }
}
