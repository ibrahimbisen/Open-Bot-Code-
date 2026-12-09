//! WebSocket client events: `decodeTeamProtocolV1ClientEvent` / `encodeTeamProtocolV1ClientEvent` of `v1.ts`, the same
//! functions of `provider-aware-codec.ts` (v4..v8 use them; the code is identical), and the "current" form of
//! `v1-adapter.ts` that names the typing target `agentId` instead of `botId`.
//!
//! Results are JSON text with the key order `JSON.stringify` gives, so a test can compare bytes.

use serde_json::Value;

use crate::capabilities::is_capability_name;
use crate::error::ProtocolError;

const MSG_INVALID: &str = "Invalid Team protocol v1 client event.";

/// Which key names the typing target: `botId` on the wire, `agentId` in the current form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Wire,
    Current,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientEvent {
    RuntimeSnapshotRequest,
    AgentEventScope { include_conversations: bool, capabilities: Option<Vec<String>> },
    TeamTyping { target: Option<String>, typing: bool },
    TeamDirectTyping { recipient_member_id: String, typing: bool },
}

fn invalid() -> ProtocolError {
    ProtocolError::new(MSG_INVALID)
}

/// `decodeTeamProtocolV1ClientEvent` (wire names in, the same event out; the target is `botId` or `agentId` by form
/// only when the event is written again, so `Form` matters for `to_json` and `decode_current`).
pub fn decode(value: &Value) -> Result<ClientEvent, ProtocolError> {
    let record = value.as_object().ok_or_else(invalid)?;
    let kind = record.get("type").and_then(Value::as_str).ok_or_else(invalid)?;
    let flag = |key: &str| record.get(key).and_then(Value::as_bool);
    match kind {
        "runtime-snapshot-request" => Ok(ClientEvent::RuntimeSnapshotRequest),
        "agent-event-scope" => {
            let include_conversations = flag("includeConversations").ok_or_else(invalid)?;
            let capabilities = match record.get("capabilities") {
                None => None,
                Some(Value::Array(items)) => Some(
                    items
                        .iter()
                        .map(|item| item.as_str().filter(|name| is_capability_name(name)).map(str::to_owned))
                        .collect::<Option<Vec<String>>>()
                        .ok_or_else(invalid)?,
                ),
                Some(_) => return Err(invalid()),
            };
            Ok(ClientEvent::AgentEventScope { include_conversations, capabilities })
        }
        "team-typing" => {
            let typing = flag("typing").ok_or_else(invalid)?;
            let target = match record.get("botId") {
                Some(Value::Null) => None,
                Some(Value::String(text)) => Some(text.clone()),
                _ => return Err(invalid()),
            };
            Ok(ClientEvent::TeamTyping { target, typing })
        }
        "team-direct-typing" => {
            let recipient = record.get("recipientMemberId").and_then(Value::as_str);
            match (recipient, flag("typing")) {
                (Some(recipient), Some(typing)) => {
                    Ok(ClientEvent::TeamDirectTyping { recipient_member_id: recipient.to_owned(), typing })
                }
                _ => Err(invalid()),
            }
        }
        _ => Err(invalid()),
    }
}

/// `decodeTeamProtocolV1CurrentClientEvent` reads the wire names and returns the current ones: use `to_json` with
/// `Form::Current`.
pub fn decode_current(value: &Value) -> Result<ClientEvent, ProtocolError> {
    decode(value)
}

fn text(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// `JSON.stringify(event)` in the given form.
pub fn to_json(event: &ClientEvent, form: Form) -> String {
    match event {
        ClientEvent::RuntimeSnapshotRequest => "{\"type\":\"runtime-snapshot-request\"}".to_owned(),
        ClientEvent::AgentEventScope { include_conversations, capabilities } => {
            let mut out = format!("{{\"type\":\"agent-event-scope\",\"includeConversations\":{include_conversations}");
            if let Some(list) = capabilities {
                let items: Vec<String> = list.iter().map(|name| text(name)).collect();
                out.push_str(&format!(",\"capabilities\":[{}]", items.join(",")));
            }
            out.push('}');
            out
        }
        ClientEvent::TeamTyping { target, typing } => {
            let key = if form == Form::Wire { "botId" } else { "agentId" };
            let target = target.as_deref().map_or_else(|| "null".to_owned(), text);
            format!("{{\"type\":\"team-typing\",\"{key}\":{target},\"typing\":{typing}}}")
        }
        ClientEvent::TeamDirectTyping { recipient_member_id, typing } => {
            format!(
                "{{\"type\":\"team-direct-typing\",\"recipientMemberId\":{},\"typing\":{typing}}}",
                text(recipient_member_id)
            )
        }
    }
}

/// A current-form event (`agentId` for the typing target) read as the event it is. The input is what a caller passes
/// to `encodeTeamProtocolV1CurrentClientEvent`; it is not checked again (TS types it), so a missing field is an error.
pub fn from_current(value: &Value) -> Result<ClientEvent, ProtocolError> {
    let record = value.as_object().ok_or_else(invalid)?;
    if record.get("type").and_then(Value::as_str) == Some("team-typing") {
        let typing = record.get("typing").and_then(Value::as_bool).ok_or_else(invalid)?;
        let target = match record.get("agentId") {
            Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            _ => return Err(invalid()),
        };
        return Ok(ClientEvent::TeamTyping { target, typing });
    }
    decode(value)
}
