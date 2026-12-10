//! The event channels (`IPC_ENDPOINTS.events`, `src/main/ipc/events-handlers.ts`): scoped calls
//! (`{ serverId, payload }`), answered by this host's events (`"local"`) or by the admin event routes of another
//! host ([`RemoteEvents`]).
use std::sync::Arc;

use codebot_app_services::AppServices;
use codebot_workflows::events as inputs;
use serde_json::Value;

use super::remote::RemoteEvents;
use super::service::HostEventsService;
use crate::error::{HostError, invalid_input};
use crate::rpc::require_string;

/// The requests of the group, in the order of `IPC_ENDPOINTS.events`.
pub const REQUESTS: [&str; 11] = [
    "events:get-status",
    "events:list-routines",
    "events:save-routine",
    "events:delete-routine",
    "events:test-routine",
    "events:rotate-secret",
    "events:set-secret",
    "events:give-secret-to-agent",
    "events:send-test-event",
    "events:list-activity",
    "events:list-routine-runs",
];

/// `LOCAL_SERVER_ID`.
const LOCAL_SERVER_ID: &str = "local";
/// `INPUT_LIMITS.identifier`.
const IDENTIFIER: usize = 128;

/// `parseAgentRequest(value)`: the server and the payload.
fn scope(value: &Value) -> Result<(String, Value), HostError> {
    let Some(record) = value.as_object() else { return Err(invalid_input("Invalid agent request.")) };
    let server_id = require_string(record.get("serverId"), "serverId", IDENTIFIER)?;
    Ok((server_id, record.get("payload").cloned().unwrap_or(Value::Null)))
}

/// The payload check of a channel (`parseListEventRoutines`, ...); `events:get-status` has none.
fn decode(channel: &str, payload: &Value) -> Result<Value, HostError> {
    let decoded = match channel {
        "events:get-status" => return Ok(Value::Null),
        "events:list-routines" => inputs::parse_list_event_routines(payload),
        "events:save-routine" => inputs::parse_save_event_routine(payload),
        "events:set-secret" => inputs::parse_set_webhook_secret(payload),
        "events:list-activity" => inputs::parse_list_event_activity(payload),
        "events:list-routine-runs" => inputs::parse_list_event_routine_runs(payload),
        _ => inputs::parse_event_routine_ref(payload),
    };
    decoded.map_err(invalid_input)
}

fn void(result: Result<(), HostError>) -> Result<Value, HostError> {
    result.map(|()| Value::Null)
}

/// Answers one event channel (`payload`: the renderer's first argument).
pub async fn handle(
    events: &Arc<HostEventsService>,
    services: &AppServices,
    channel: &str,
    payload: &Value,
) -> Result<Value, HostError> {
    let (server_id, payload) = scope(payload)?;
    let input = decode(channel, &payload)?;
    if server_id == LOCAL_SERVER_ID {
        return match channel {
            "events:get-status" => Ok(events.get_status()),
            "events:list-routines" => events.list_routines(&input).await,
            "events:save-routine" => events.save_routine(&input).await,
            "events:delete-routine" => void(events.delete_routine(&input).await),
            "events:test-routine" => void(events.test_routine(&input).await),
            "events:rotate-secret" => events.rotate_secret(&input).await,
            "events:set-secret" => void(events.set_secret(&input).await),
            "events:give-secret-to-agent" => events.give_secret_to_agent(&input).await,
            "events:send-test-event" => events.send_test_event(&input).await,
            "events:list-activity" => events.list_activity(&input).await,
            "events:list-routine-runs" => events.list_routine_runs(&input).await,
            other => Err(HostError::plain(format!("No handler for {other}."))),
        };
    }
    let remote = RemoteEvents::new(services.servers(), &server_id);
    match channel {
        "events:get-status" => remote.get_status().await,
        "events:list-routines" => remote.list_routines(&input).await,
        "events:save-routine" => remote.save_routine(&input).await,
        "events:delete-routine" => remote.delete_routine(&input).await,
        "events:test-routine" => remote.test_routine(&input).await,
        "events:rotate-secret" => remote.rotate_secret(&input).await,
        "events:set-secret" => remote.set_secret(&input).await,
        "events:give-secret-to-agent" => remote.give_secret_to_agent(&input).await,
        "events:send-test-event" => remote.send_test_event(&input).await,
        "events:list-activity" => remote.list_activity(&input).await,
        "events:list-routine-runs" => remote.list_routine_runs(&input).await,
        other => Err(HostError::plain(format!("No handler for {other}."))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_scope_and_the_payload_are_checked_as_in_electron() {
        assert_eq!(scope(&json!(null)).unwrap_err().message, "Invalid agent request.");
        assert_eq!(scope(&json!({ "payload": {} })).unwrap_err().message, "serverId is required.");
        let long = "s".repeat(129);
        assert_eq!(scope(&json!({ "serverId": long })).unwrap_err().message, "serverId is too long.");
        assert_eq!(scope(&json!({ "serverId": "local" })).unwrap(), ("local".to_string(), Value::Null));
        let invalid = "Check the webhook settings and try again.";
        assert_eq!(decode("events:list-routines", &json!({})).unwrap_err().message, invalid);
        assert_eq!(decode("events:delete-routine", &json!({ "id": "r", "owner": { "kind": "x", "id": "a" } })).unwrap_err().message, invalid);
        assert_eq!(decode("events:get-status", &json!("anything")).unwrap(), Value::Null);
        assert_eq!(
            decode("events:list-activity", &json!({ "owner": { "kind": "agent", "id": "a" }, "routineId": "r", "limit": 5 }))
                .unwrap(),
            json!({ "owner": { "kind": "agent", "id": "a" }, "routineId": "r", "limit": 5 })
        );
    }
}
