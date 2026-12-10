//! What the WhatsApp channels send to another server and how they read its answers: the routes and capabilities of
//! packages/contracts/src/team-protocol/whatsapp-*-v1.ts, and the decoders and merges of
//! packages/contracts/src/ipc-messaging.ts (`decodeHostWhatsAppOverview`, `decodeHostWhatsAppLinkState`,
//! `isWhatsAppGroupList`, `isAddMessagingOrchestratorResult`, the three settings lists and their `withWhatsApp*`
//! merges). A decoder gives the value the TypeScript decoder returns (the answer itself, extra fields included, as
//! JavaScript keeps them), or the decoder's text.
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

use super::inputs::{NAME_LIMIT, bounded_string, is_whatsapp_code, is_whatsapp_group, is_whatsapp_number, whatsapp_sender};
use crate::inputs::IDENTIFIER_LIMIT;

/// `WHATSAPP_CONNECTOR_CAPABILITY`.
pub(crate) const CONNECTOR_CAPABILITY: &str = "whatsapp-connector-v1";
/// `WHATSAPP_WORKING_MESSAGE_CAPABILITY`.
pub(crate) const WORKING_MESSAGE_CAPABILITY: &str = "whatsapp-working-message-v1";
/// `WHATSAPP_STATUS_REACTIONS_CAPABILITY`.
pub(crate) const STATUS_REACTIONS_CAPABILITY: &str = "whatsapp-status-reactions-v1";
/// `WHATSAPP_READ_ONLY_CAPABILITY`.
pub(crate) const READ_ONLY_CAPABILITY: &str = "whatsapp-read-only-v1";

/// `WHATSAPP_CONNECTOR_ROUTES`.
pub(crate) mod routes {
    pub(crate) const OVERVIEW: &str = "/v1/admin/connectors/whatsapp/overview";
    pub(crate) const LINK_START: &str = "/v1/admin/connectors/whatsapp/link/start";
    pub(crate) const LINK_STATE: &str = "/v1/admin/connectors/whatsapp/link/state";
    pub(crate) const LINK_CANCEL: &str = "/v1/admin/connectors/whatsapp/link/cancel";
    pub(crate) const DISCONNECT: &str = "/v1/admin/connectors/whatsapp/disconnect";
    pub(crate) const RECONNECT: &str = "/v1/admin/connectors/whatsapp/reconnect";
    pub(crate) const ENABLED: &str = "/v1/admin/connectors/whatsapp/enabled";
    pub(crate) const ORCHESTRATOR: &str = "/v1/admin/connectors/whatsapp/orchestrator";
    pub(crate) const GROUPS: &str = "/v1/admin/connectors/whatsapp/groups";
    pub(crate) const SENDER_ADD: &str = "/v1/admin/connectors/whatsapp/senders/add";
    pub(crate) const SENDER_REMOVE: &str = "/v1/admin/connectors/whatsapp/senders/remove";
    pub(crate) const REQUEST_ANSWER: &str = "/v1/admin/connectors/whatsapp/requests/answer";
    pub(crate) const OWN_NUMBER: &str = "/v1/admin/connectors/whatsapp/own-number";
    /// `WHATSAPP_WORKING_MESSAGE_ROUTES`.
    pub(crate) const WORKING_MESSAGE_LIST: &str = "/v1/admin/connectors/whatsapp/working-message";
    pub(crate) const WORKING_MESSAGE_UPDATE: &str = "/v1/admin/connectors/whatsapp/working-message/update";
    /// `WHATSAPP_STATUS_REACTIONS_ROUTES`.
    pub(crate) const STATUS_REACTIONS_LIST: &str = "/v1/admin/connectors/whatsapp/status-reactions";
    pub(crate) const STATUS_REACTIONS_UPDATE: &str = "/v1/admin/connectors/whatsapp/status-reactions/update";
    /// `WHATSAPP_READ_ONLY_ROUTES`.
    pub(crate) const READ_ONLY_LIST: &str = "/v1/admin/connectors/whatsapp/read-only";
    pub(crate) const READ_ONLY_UPDATE: &str = "/v1/admin/connectors/whatsapp/read-only/update";
}

/// `MESSAGING_PLATFORMS`.
const PLATFORMS: [&str; 4] = ["slack", "discord", "telegram", "whatsapp"];
/// `MESSAGING_CONNECTION_STATES`.
const CONNECTION_STATES: [&str; 12] = [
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
/// `MESSAGING_CREDENTIAL_STATES`.
const CREDENTIAL_STATES: [&str; 3] = ["missing", "saved", "unreadable"];
/// `MESSAGING_CONNECTION_MODES`.
const CONNECTION_MODES: [&str; 2] = ["relay", "direct"];
/// `WHATSAPP_LINK_ERRORS`.
const LINK_ERRORS: [&str; 4] = ["timeout", "refused", "busy", "unavailable"];
/// `MESSAGING_LIMITS`.
const CONNECTIONS_LIMIT: usize = 32;
const SCOPE_LIMIT: usize = 64;
const SCOPES_LIMIT: usize = 32;
const ALLOWED_SENDERS_LIMIT: usize = 200;
const PENDING_REQUESTS_LIMIT: usize = 3;
const GROUPS_LIMIT: usize = 500;
/// `TELEGRAM_ROUTE_CHATS_LIMIT`.
const ROUTE_CHATS_LIMIT: usize = 64;

/// `isOneOf(values, value)`.
fn one_of(values: &[&str], value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|value| values.contains(&value))
}

/// `isIdentifier`: 1 to 128 UTF-16 units.
fn identifier(value: Option<&Value>) -> bool {
    bounded_string(value, IDENTIFIER_LIMIT).is_some_and(|text| !text.is_empty())
}

/// `isNullableBoundedString`.
fn nullable_bounded(value: Option<&Value>, maximum: usize) -> bool {
    value.is_some_and(Value::is_null) || bounded_string(value, maximum).is_some()
}

/// `value === undefined || isBoolean(value)`.
fn optional_boolean(value: Option<&Value>) -> bool {
    value.is_none_or(Value::is_boolean)
}

/// `Array.isArray(value) && value.length <= limit && value.every(check)`.
fn list(value: Option<&Value>, limit: usize, check: impl Fn(&Value) -> bool) -> bool {
    value.and_then(Value::as_array).is_some_and(|items| items.len() <= limit && items.iter().all(check))
}

/// `isMessagingConnection`.
fn is_messaging_connection(value: &Value) -> bool {
    let Some(connection) = value.as_object() else { return false };
    identifier(connection.get("workspaceId"))
        && one_of(&PLATFORMS, connection.get("platform"))
        && connection.get("enabled").is_some_and(Value::is_boolean)
        && one_of(&CONNECTION_STATES, connection.get("state"))
        && bounded_string(connection.get("workspaceName"), NAME_LIMIT).is_some()
        && nullable_bounded(connection.get("botUserId"), NAME_LIMIT)
        && list(connection.get("missingScopes"), SCOPES_LIMIT, |scope| {
            bounded_string(Some(scope), SCOPE_LIMIT).is_some()
        })
        && nullable_bounded(connection.get("retryAt"), 64)
        && one_of(&CREDENTIAL_STATES, connection.get("credentials"))
        && (connection.get("orchestratorAgentId").is_some_and(Value::is_null)
            || identifier(connection.get("orchestratorAgentId")))
        && connection.get("mode").is_none_or(|mode| one_of(&CONNECTION_MODES, Some(mode)))
}

/// `isWhatsAppPairingRequest`.
fn is_pairing_request(value: &Value) -> bool {
    let Some(request) = value.as_object() else { return false };
    request.get("code").and_then(Value::as_str).is_some_and(is_whatsapp_code)
        && request.get("senderId").and_then(Value::as_str).is_some_and(is_whatsapp_number)
        && bounded_string(request.get("name"), NAME_LIMIT).is_some()
        && bounded_string(request.get("expiresAt"), 64).is_some()
}

/// `isWhatsAppAccount`.
fn is_whatsapp_account(value: &Value) -> bool {
    let Some(account) = value.as_object() else { return false };
    identifier(account.get("workspaceId"))
        && account.get("ownNumber").is_some_and(Value::is_boolean)
        && optional_boolean(account.get("workingMessage"))
        && optional_boolean(account.get("statusReactions"))
        && list(account.get("allowedSenders"), ALLOWED_SENDERS_LIMIT, |sender| {
            sender.as_object().is_some_and(|sender| whatsapp_sender(sender).is_some())
        })
        && list(account.get("pendingRequests"), PENDING_REQUESTS_LIMIT, is_pairing_request)
}

/// `decodeHostMessagingOverview`: an unknown state reads `error`, an unknown credential state `unreadable`.
fn decode_host_messaging_overview(value: &Value) -> Result<Value, String> {
    let connections = value
        .as_object()
        .and_then(|overview| overview.get("connections"))
        .and_then(Value::as_array)
        .filter(|connections| connections.len() <= ROUTE_CHATS_LIMIT)
        .map(|connections| {
            connections
                .iter()
                .map(|connection| match connection.as_object() {
                    Some(fields) => {
                        let mut fields = fields.clone();
                        if !one_of(&CONNECTION_STATES, fields.get("state")) {
                            fields.insert("state".to_owned(), json!("error"));
                        }
                        if !one_of(&CREDENTIAL_STATES, fields.get("credentials")) {
                            fields.insert("credentials".to_owned(), json!("unreadable"));
                        }
                        Value::Object(fields)
                    }
                    None => connection.clone(),
                })
                .collect::<Vec<_>>()
        });
    // `isTelegramOverview`.
    match connections {
        Some(connections) if connections.iter().all(is_messaging_connection) => Ok(Value::Array(connections)),
        _ => Err("Invalid messaging response.".to_owned()),
    }
}

/// `decodeHostWhatsAppOverview`.
pub(crate) fn decode_host_whatsapp_overview(value: &Value) -> Result<Value, String> {
    let connections = decode_host_messaging_overview(value)?;
    let accounts = value.get("accounts").cloned();
    // `isWhatsAppOverview`: `isMessagingOverview` (at most 32 connections) and the accounts.
    let valid = connections.as_array().is_some_and(|connections| connections.len() <= CONNECTIONS_LIMIT)
        && list(accounts.as_ref(), CONNECTIONS_LIMIT, is_whatsapp_account);
    match accounts {
        Some(accounts) if valid => Ok(json!({ "connections": connections, "accounts": accounts })),
        _ => Err("Invalid WhatsApp response.".to_owned()),
    }
}

/// `isWhatsAppLinkState`.
fn is_whatsapp_link_state(state: &Map<String, Value>) -> bool {
    one_of(&["idle", "waiting", "linked", "failed"], state.get("status"))
        && nullable_bounded(state.get("qr"), 1_024)
        && match state.get("code") {
            Some(Value::Null) => true,
            Some(Value::String(code)) => {
                code.len() == 8 && code.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
            }
            _ => false,
        }
        && (state.get("workspaceId").is_some_and(Value::is_null) || identifier(state.get("workspaceId")))
        && (state.get("error").is_some_and(Value::is_null) || one_of(&LINK_ERRORS, state.get("error")))
}

/// `decodeHostWhatsAppLinkState`: an error this app does not know reads `unavailable`.
pub(crate) fn decode_host_whatsapp_link_state(value: &Value) -> Result<Value, String> {
    let Some(state) = value.as_object() else { return Err("Invalid WhatsApp response.".to_owned()) };
    let mut state = state.clone();
    if !state.get("error").is_some_and(Value::is_null) && !one_of(&LINK_ERRORS, state.get("error")) {
        state.insert("error".to_owned(), json!("unavailable"));
    }
    if is_whatsapp_link_state(&state) { Ok(Value::Object(state)) } else { Err("Invalid WhatsApp response.".to_owned()) }
}

/// `decodeWhatsAppGroups` (`isWhatsAppGroupList`).
pub(crate) fn decode_whatsapp_groups(value: &Value) -> Result<Value, String> {
    let valid = value.as_object().is_some_and(|groups| {
        list(groups.get("groups"), GROUPS_LIMIT, |group| {
            group.as_object().is_some_and(|group| {
                group.get("id").and_then(Value::as_str).is_some_and(is_whatsapp_group)
                    && bounded_string(group.get("name"), NAME_LIMIT).is_some()
            })
        })
    });
    if valid { Ok(value.clone()) } else { Err("Invalid WhatsApp groups response.".to_owned()) }
}

/// `decodeOrchestrator` (`isAddMessagingOrchestratorResult`).
pub(crate) fn decode_orchestrator(value: &Value) -> Result<Value, String> {
    let valid = value.as_object().is_some_and(|result| {
        identifier(result.get("agentId"))
            && (result.get("sectionId").is_some_and(Value::is_null) || identifier(result.get("sectionId")))
    });
    if valid { Ok(value.clone()) } else { Err("Invalid messaging orchestrator response.".to_owned()) }
}

/// `decodeEmpty`: the answer is not read.
pub(crate) fn decode_empty(_value: &Value) -> Result<Value, String> {
    Ok(Value::Null)
}

/// The `{ numbers: [{ workspaceId, <field> }] }` lists of the settings, `entry` checking the setting.
fn settings_list(value: &Value, entry: impl Fn(&Map<String, Value>) -> bool) -> bool {
    value.as_object().is_some_and(|list_value| {
        list(list_value.get("numbers"), CONNECTIONS_LIMIT, |number| {
            number.as_object().is_some_and(|number| identifier(number.get("workspaceId")) && entry(number))
        })
    })
}

/// `decodeWhatsAppWorkingMessages` (`isWhatsAppWorkingMessageList`).
pub(crate) fn decode_working_messages(value: &Value) -> Result<Value, String> {
    if settings_list(value, |number| number.get("workingMessage").is_some_and(Value::is_boolean)) {
        Ok(value.clone())
    } else {
        Err("Invalid WhatsApp working message response.".to_owned())
    }
}

/// `decodeWhatsAppStatusReactions` (`isWhatsAppStatusReactionsList`).
pub(crate) fn decode_status_reactions(value: &Value) -> Result<Value, String> {
    if settings_list(value, |number| number.get("statusReactions").is_some_and(Value::is_boolean)) {
        Ok(value.clone())
    } else {
        Err("Invalid WhatsApp status reactions response.".to_owned())
    }
}

/// `decodeWhatsAppReadOnly` (`isWhatsAppReadOnlyList`).
pub(crate) fn decode_read_only(value: &Value) -> Result<Value, String> {
    let valid = settings_list(value, |number| {
        list(number.get("readOnly"), ALLOWED_SENDERS_LIMIT, |id| bounded_string(Some(id), IDENTIFIER_LIMIT).is_some())
    });
    if valid { Ok(value.clone()) } else { Err("Invalid WhatsApp read-only response.".to_owned()) }
}

/// The `numbers` of a decoded settings list, by number (`new Map(...)`: the last entry of a number counts).
fn numbers(settings: &Value) -> impl Iterator<Item = (&str, &Value)> {
    settings["numbers"].as_array().into_iter().flatten().filter_map(|number| {
        Some((number.get("workspaceId")?.as_str()?, number))
    })
}

/// The accounts of an overview, each changed by `change` (`{ ...overview, accounts: accounts.map(...) }`).
fn each_account(overview: &mut Value, mut change: impl FnMut(&mut Map<String, Value>)) {
    if let Some(accounts) = overview.get_mut("accounts").and_then(Value::as_array_mut) {
        for account in accounts.iter_mut().filter_map(Value::as_object_mut) {
            change(account);
        }
    }
}

/// `withWhatsAppWorkingMessages` and `withWhatsAppStatusReactions`: the setting `field` of the listed numbers.
fn with_setting(overview: &mut Value, settings: Option<&Value>, field: &str) {
    let Some(settings) = settings else { return };
    let values: HashMap<&str, Value> =
        numbers(settings).filter_map(|(workspace_id, number)| Some((workspace_id, number.get(field)?.clone()))).collect();
    each_account(overview, |account| {
        let value = account.get("workspaceId").and_then(Value::as_str).and_then(|id| values.get(id)).cloned();
        if let Some(value) = value {
            account.insert(field.to_owned(), value);
        }
    });
}

/// `withWhatsAppReadOnly`: every sender of a listed number says whether it is read-only.
fn with_read_only(overview: &mut Value, settings: Option<&Value>) {
    let Some(settings) = settings else { return };
    let values: HashMap<&str, HashSet<&str>> = numbers(settings)
        .map(|(workspace_id, number)| {
            let ids = number["readOnly"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            (workspace_id, ids)
        })
        .collect();
    each_account(overview, |account| {
        let Some(read_only) = account.get("workspaceId").and_then(Value::as_str).and_then(|id| values.get(id)) else {
            return;
        };
        let read_only = read_only.clone();
        if let Some(senders) = account.get_mut("allowedSenders").and_then(Value::as_array_mut) {
            for sender in senders.iter_mut().filter_map(Value::as_object_mut) {
                let on = sender.get("id").and_then(Value::as_str).is_some_and(|id| read_only.contains(id));
                sender.insert("readOnly".to_owned(), Value::Bool(on));
            }
        }
    });
}

/// `withWhatsAppReadOnly(withWhatsAppStatusReactions(withWhatsAppWorkingMessages(overview, working), reactions),
/// readOnly)`.
pub(crate) fn merge_overview(
    mut overview: Value,
    working_messages: Option<&Value>,
    status_reactions: Option<&Value>,
    read_only: Option<&Value>,
) -> Value {
    with_setting(&mut overview, working_messages, "workingMessage");
    with_setting(&mut overview, status_reactions, "statusReactions");
    with_read_only(&mut overview, read_only);
    overview
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_states() {
        let state = json!({ "status": "failed", "qr": null, "code": null, "workspaceId": null });
        assert_eq!(
            decode_host_whatsapp_link_state(&state),
            Ok(json!({ "status": "failed", "qr": null, "code": null, "workspaceId": null, "error": "unavailable" }))
        );
        let state = json!({ "status": "waiting", "qr": null, "code": "ABCD1234", "workspaceId": null, "error": null, "x": 1 });
        assert_eq!(decode_host_whatsapp_link_state(&state), Ok(state.clone()));
        assert!(decode_host_whatsapp_link_state(&json!({ "status": "idle", "code": null, "workspaceId": null, "error": null })).is_err());
    }

    #[test]
    fn later_entries_of_a_number_count() {
        let overview = json!({ "connections": [], "accounts": [{ "workspaceId": "1", "allowedSenders": [{ "id": "a" }, { "id": "b" }] }] });
        let working = json!({ "numbers": [{ "workspaceId": "1", "workingMessage": true }, { "workspaceId": "1", "workingMessage": false }] });
        let read_only = json!({ "numbers": [{ "workspaceId": "1", "readOnly": ["a"] }, { "workspaceId": "1", "readOnly": ["b"] }] });
        let merged = merge_overview(overview, Some(&working), None, Some(&read_only));
        assert_eq!(
            merged["accounts"][0],
            json!({ "workspaceId": "1", "allowedSenders": [{ "id": "a", "readOnly": false }, { "id": "b", "readOnly": true }], "workingMessage": false })
        );
    }
}
