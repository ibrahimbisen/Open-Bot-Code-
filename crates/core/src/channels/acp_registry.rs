//! `acpRegistry` (`IPC_ENDPOINTS.acpRegistry`), owner CLIENT. Electron: `src/main/ipc/acp-registry-handlers.ts` over
//! `src/main/acp-registry.ts`.
//!
//! Ported: `installed` (the records of `<userData>/acp-registry/installed.json` that still match a custom agent) and
//! `status` (the install operations: none run here, since `install` is not ported yet), local and remote. Not ported
//! yet: `search` (the registry catalog download), `install`, `cancel`, `remove`.
//!
//! One difference: a records file that is not JSON fails with the `registryInvalid` text here; Electron shows the
//! `JSON.parse` error text.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::custom_agents::custom_agents;
use super::{Context, Group};
use crate::agent_groups::inputs::{self, LOCAL_SERVER_ID};
use crate::prefs::files::{self, Text};
use codebot_app_services::RemoteRequestInit;
use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::Registry;
use serde_json::{Value, json};

pub const GROUP: Group = Group {
    name: "acpRegistry",
    requests: &["acp-registry:installed", "acp-registry:status"],
    remote: &["acp-registry:installed", "acp-registry:status"],
    events: &[],
    register,
};

/// `ACP_REGISTRY_CAPABILITY` and `ACP_REGISTRY_ROUTES`.
pub const CAPABILITY: &str = "acp-registry-v1";
pub const ROUTE_INSTALLED: &str = "/v1/admin/acp-registry/installed";
pub const ROUTE_STATUS: &str = "/v1/admin/acp-registry/status";
const DISTRIBUTIONS: &[&str] = &["binary", "npx", "uvx"];

pub mod text {
    /// `error.provider.registryUnavailable`.
    pub const UNAVAILABLE: &str = "The ACP registry is not available. Try again.";
    /// `error.provider.registryInvalid`.
    pub const INVALID: &str = "The ACP registry returned invalid data.";
}

fn register(registry: &mut Registry, context: &Context) {
    for channel in GROUP.requests {
        let context = context.clone();
        registry.register(channel, move |call| {
            let context = context.clone();
            async move { handle(&context, channel, &call.params).await }
        });
    }
}

fn plain(message: impl Into<String>) -> RpcError {
    RpcError::from(crate::agent_groups::Failure::plain(message))
}

fn bounded(value: Option<&Value>, max: usize) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| text.encode_utf16().count() <= max)
}

fn string(value: Option<&Value>) -> bool {
    value.is_some_and(Value::is_string)
}

/// `/^[a-f0-9-]{36}$/u`.
fn is_generation(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|text| text.len() == 36 && text.bytes().all(|c| matches!(c, b'a'..=b'f' | b'0'..=b'9' | b'-')))
}

/// The `Installed` schema of `acp-registry.ts`.
fn is_record(value: &Value) -> bool {
    value.as_object().is_some_and(|record| {
        string(record.get("registryId"))
            && string(record.get("customAgentId"))
            && string(record.get("version"))
            && record.get("distribution").and_then(Value::as_str).is_some_and(|kind| DISTRIBUTIONS.contains(&kind))
            && record.get("removed").is_none_or(Value::is_boolean)
            && is_generation(record.get("generation"))
            && string(record.get("command"))
    })
}

/// `#records()` over the read file.
pub fn records(read: Text) -> Result<Vec<Value>, String> {
    match read {
        Text::Missing => Ok(Vec::new()),
        Text::Failed(failure) => Err(failure.to_string()),
        Text::Read(text) => match files::parse_json(&text) {
            Some(Value::Array(records)) if records.iter().all(is_record) => Ok(records),
            _ => Err(text::INVALID.to_owned()),
        },
    }
}

/// `listInstalled()`: the records not removed whose custom agent still runs the recorded command.
pub fn installed(records: &[Value], agents: &[Value]) -> Value {
    let list: Vec<Value> = records
        .iter()
        .filter(|record| {
            record.get("removed") != Some(&json!(true))
                && agents.iter().any(|agent| agent["id"] == record["customAgentId"] && agent["command"] == record["command"])
        })
        .map(|record| {
            json!({
                "registryId": record["registryId"],
                "customAgentId": record["customAgentId"],
                "version": record["version"],
                "distribution": record["distribution"],
            })
        })
        .collect();
    Value::Array(list)
}

/// `isAcpRegistryInstallation`.
fn is_installation(value: &Value) -> bool {
    value.as_object().is_some_and(|entry| {
        bounded(entry.get("registryId"), 128)
            && entry.get("customAgentId").and_then(Value::as_str).is_some_and(codebot_services::custom_agents::is_custom_agent_id)
            && bounded(entry.get("version"), 128)
            && entry.get("distribution").and_then(Value::as_str).is_some_and(|kind| DISTRIBUTIONS.contains(&kind))
    })
}

/// `isAcpRegistryOperation`.
fn is_operation(value: &Value) -> bool {
    value.as_object().is_some_and(|entry| {
        bounded(entry.get("registryId"), 128)
            && matches!(entry.get("state").and_then(Value::as_str), Some("installing" | "failed"))
            && (matches!(entry.get("message"), Some(Value::Null)) || bounded(entry.get("message"), 2048))
    })
}

fn list_of(value: &Value, label: &str, guard: fn(&Value) -> bool) -> Result<Value, String> {
    match value.as_array() {
        Some(list) if list.len() <= 4096 && list.iter().all(guard) => Ok(value.clone()),
        _ => Err(format!("Invalid registry {label}.")),
    }
}

/// `decodeRegistryInstallations`.
pub fn decode_installations(value: &Value) -> Result<Value, String> {
    list_of(value, "installations", is_installation)
}

/// `decodeRegistryOperations`.
pub fn decode_operations(value: &Value) -> Result<Value, String> {
    list_of(value, "operations", is_operation)
}

async fn remote(
    context: &Context,
    server: &str,
    route: &str,
    decode: codebot_app_services::servers::Decoder,
) -> Result<Value, RpcError> {
    let servers = context.services.servers();
    if !servers.supports_capability(server, CAPABILITY).await {
        return Err(plain(text::UNAVAILABLE));
    }
    servers.request_decoded(server, route, RemoteRequestInit::post(json!({})), decode).await.map_err(RpcError::from)
}

async fn handle(context: &Context, channel: &str, params: &Value) -> Result<Value, RpcError> {
    let server = inputs::agent_scope(params).map_err(plain)?;
    match channel {
        "acp-registry:installed" => {
            if server != LOCAL_SERVER_ID {
                return remote(context, &server, ROUTE_INSTALLED, decode_installations).await;
            }
            let agents = custom_agents(context).list().await;
            let path = context.user_data.join("acp-registry").join("installed.json");
            let read = tokio::task::spawn_blocking(move || files::read_text(&path))
                .await
                .map_err(|error| plain(error.to_string()))?;
            Ok(installed(&records(read).map_err(plain)?, &agents))
        }
        "acp-registry:status" => {
            if server != LOCAL_SERVER_ID {
                return remote(context, &server, ROUTE_STATUS, decode_operations).await;
            }
            Ok(json!([]))
        }
        _ => Err(plain(format!("No handler registered for '{channel}'"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GENERATION: &str = "0123abcd-0123-4567-89ab-0123456789ab";

    #[test]
    fn installed_lists_the_records_that_match_an_agent() {
        let record = |id: &str, agent: &str, command: &str, removed: Option<bool>| {
            let mut value = json!({ "registryId": id, "customAgentId": agent, "version": "1", "distribution": "npx",
                "generation": GENERATION, "command": command });
            if let Some(removed) = removed {
                value["removed"] = json!(removed);
            }
            value
        };
        let text = json!([record("a", "agent-a", "npx a", None), record("b", "agent-b", "old", None),
            record("c", "agent-c", "npx c", Some(true)), record("d", "agent-d", "npx d", Some(false))])
        .to_string();
        let records = records(Text::Read(text)).unwrap();
        let agents = [json!({ "id": "agent-a", "command": "npx a" }), json!({ "id": "agent-b", "command": "new" }),
            json!({ "id": "agent-c", "command": "npx c" }), json!({ "id": "agent-d", "command": "npx d" })];
        assert_eq!(
            installed(&records, &agents),
            json!([{ "registryId": "a", "customAgentId": "agent-a", "version": "1", "distribution": "npx" },
                { "registryId": "d", "customAgentId": "agent-d", "version": "1", "distribution": "npx" }])
        );
        assert_eq!(super::records(Text::Missing).unwrap(), Vec::<Value>::new());
        assert_eq!(super::records(Text::Read("{".into())).unwrap_err(), text::INVALID);
        let bad = json!([{ "registryId": "a", "customAgentId": "x", "version": "1", "distribution": "pip",
            "generation": GENERATION, "command": "c" }]);
        assert_eq!(super::records(Text::Read(bad.to_string())).unwrap_err(), text::INVALID);
    }

    #[test]
    fn remote_answers_are_checked() {
        let entry = json!({ "registryId": "a", "customAgentId": "agent-a", "version": "1", "distribution": "binary" });
        assert!(decode_installations(&json!([entry])).is_ok());
        assert_eq!(
            decode_installations(&json!([{ "registryId": "a", "customAgentId": "codex", "version": "1", "distribution": "npx" }]))
                .unwrap_err(),
            "Invalid registry installations."
        );
        assert!(decode_operations(&json!([{ "registryId": "a", "state": "failed", "message": null }])).is_ok());
        assert_eq!(decode_operations(&json!({})).unwrap_err(), "Invalid registry operations.");
    }
}
