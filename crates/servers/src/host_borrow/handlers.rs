//! The `hostBorrow` app channels (`src/main/ipc/host-borrow-handlers.ts`). Each is scoped (`{ serverId, payload }`):
//! the local server answers from [`HostBorrowService`] for the owner of this computer; another server answers through
//! the joined server's Team API (`context.services.servers()`, read at each call), when it has `host-borrow-v1`.
use super::contract::{self, routes};
use super::service::{HostBorrowService, Member};
use crate::LOCAL_SERVER_ID;
use crate::error::{Failure, Outcome};
use crate::texts::text;
use codebot_app_services::{AppServices, RemoteRequestInit, ServiceError};
use codebot_bridge::protocol::RpcError;
use serde_json::{Value, json};

/// The request channels of the group, in the order of the contract.
pub const REQUESTS: [&str; 6] = [
    "host-borrow:get-status",
    "host-borrow:set-pool",
    "host-borrow:remove-account",
    "host-borrow:get-overview",
    "host-borrow:set-settings",
    "host-borrow:stop-all",
];

fn refuse<T>(message: impl Into<String>) -> Outcome<T> {
    Err(Failure::plain(message))
}

/// `requireString(value, field, maxLength)`: a string that is not blank (JavaScript `trim`) and not longer than
/// `maximum` UTF-16 code units.
pub(crate) fn require_string(value: Option<&Value>, field: &str, maximum: usize) -> Outcome<String> {
    let text = match value {
        Some(Value::String(text)) if !codebot_team::js::js_trim(text).is_empty() => text,
        _ => return refuse(format!("{field} is required.")),
    };
    if crate::js::utf16_len(text) > maximum {
        return refuse(format!("{field} is too long."));
    }
    Ok(text.clone())
}

/// `parseAgentRequest`: the server id and the payload (`undefined` is `null`).
pub(crate) fn agent_request(value: &Value) -> Outcome<(String, &Value)> {
    let Some(record) = value.as_object() else { return refuse("Invalid agent request.") };
    let server_id = require_string(record.get("serverId"), "serverId", contract::IDENTIFIER_LIMIT)?;
    Ok((server_id, record.get("payload").unwrap_or(&Value::Null)))
}

/// A refused value of a contract decoder (`Invalid sharing setting.`): a plain error.
fn decoded<T>(result: Result<T, String>) -> Outcome<T> {
    result.map_err(Failure::plain)
}

/// The error of a shared service call, with its reference.
pub(crate) fn service_failure(error: ServiceError) -> Failure {
    Failure::Referenced { message: error.message, reference: error.reference }
}

/// `remote(serverId, path, decoder, body)`: `POST` to the joined server's route.
async fn remote(
    services: &AppServices,
    server_id: &str,
    path: &str,
    decode: codebot_app_services::Decoder,
    body: Value,
) -> Outcome<Value> {
    let servers = services.servers();
    if !servers.supports_capability(server_id, contract::HOST_BORROW_CAPABILITY).await {
        return Err(Failure::plain(text("error.host.borrowUnsupported")));
    }
    servers.request_decoded(server_id, path, RemoteRequestInit::post(body), decode).await.map_err(service_failure)
}

/// `owner()`: `{ id: ownerId(), role: "owner" }`, where `ownerId` is the team's owner (`teamStore.getOwnerMemberId()`
/// while the team is configured), else `"owner"`.
async fn owner(services: &AppServices) -> Member {
    let members = services.host().team_members().await;
    let id = members
        .iter()
        .find(|member| member.get("role").and_then(Value::as_str) == Some("owner"))
        .and_then(|member| member.get("id").and_then(Value::as_str))
        .unwrap_or("owner");
    Member::new(id, "owner")
}

/// Answers a request channel of the group (`params`: the renderer's argument).
pub async fn handle(services: &AppServices, borrow: &HostBorrowService, channel: &str, params: &Value) -> Outcome<Value> {
    let (server_id, payload) = agent_request(params)?;
    let local = server_id == LOCAL_SERVER_ID;
    match channel {
        "host-borrow:get-status" => {
            if local {
                borrow.status(&owner(services).await).await
            } else {
                remote(services, &server_id, routes::STATUS, contract::decode_status, json!({})).await
            }
        }
        "host-borrow:set-pool" => {
            let input = decoded(contract::parse_pool_input(payload))?;
            if local {
                borrow.set_pool(&owner(services).await, &input).await
            } else {
                remote(services, &server_id, routes::POOL, contract::decode_status, input.to_value()).await
            }
        }
        "host-borrow:remove-account" => {
            let input = decoded(contract::parse_account_input(payload))?;
            if local {
                if !contract::is_agent_provider(&input.provider) {
                    return refuse("Unknown provider.");
                }
                borrow.remove_account(&owner(services).await, &input.provider, &input.account_id).await
            } else {
                remote(services, &server_id, routes::REMOVE, contract::decode_status, input.to_value()).await
            }
        }
        "host-borrow:get-overview" => {
            if local {
                borrow.overview().await
            } else {
                remote(services, &server_id, routes::OVERVIEW, contract::decode_overview, json!({})).await
            }
        }
        "host-borrow:set-settings" => {
            let settings = decoded(contract::decode_settings(payload))?;
            if local {
                borrow.set_settings(settings).await
            } else {
                remote(services, &server_id, routes::UPDATE, contract::decode_overview, settings.to_value()).await
            }
        }
        "host-borrow:stop-all" => {
            if local {
                borrow.stop_all().await
            } else {
                remote(services, &server_id, routes::STOP_ALL, contract::decode_stop_result, json!({})).await
            }
        }
        other => Err(Failure::plain(format!("No handler for {other}."))),
    }
}

/// [`handle`] with the channel error (`Error[ref:<reference>]: <text>` in the renderer).
pub async fn answer(
    services: &AppServices,
    borrow: &HostBorrowService,
    channel: &str,
    params: &Value,
) -> Result<Value, RpcError> {
    handle(services, borrow, channel, params).await.map_err(Failure::into_rpc)
}
