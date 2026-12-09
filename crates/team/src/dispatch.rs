//! The `team:*` methods: pure functions of the codec and the auth layer, as JSON in and JSON out.
//! Served by `team-probe` (line JSON) until the methods move into `codebot-core`.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::auth::{AccessMember, AgentAccess, agent_access_level, bearer_token, hash_token};
use crate::capabilities::registry;
use crate::client_events::{self, Form};
use crate::framing::{self, FileChunk, FrameInput};
use crate::support::{self, HeaderValue, ProtocolRange};

#[derive(Debug)]
pub struct CallError {
    pub code: i32,
    pub message: String,
}

fn bad(message: impl Into<String>) -> CallError {
    CallError { code: -32602, message: message.into() }
}

fn range(value: &Value) -> Result<ProtocolRange, CallError> {
    let read = |key: &str| value.get(key).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
    match (read("minimum"), read("maximum")) {
        (Some(minimum), Some(maximum)) => Ok(ProtocolRange { minimum, maximum }),
        _ => Err(bad("a protocol range needs minimum and maximum")),
    }
}

fn text<'a>(params: &'a Value, key: &str) -> Result<&'a str, CallError> {
    params.get(key).and_then(Value::as_str).ok_or_else(|| bad(format!("{key} must be text")))
}

fn client_form(params: &Value) -> Result<Form, CallError> {
    match params.get("form").and_then(Value::as_str).unwrap_or("wire") {
        "wire" => Ok(Form::Wire),
        "current" => Ok(Form::Current),
        other => Err(bad(format!("unknown form {other}"))),
    }
}

fn failed<T, E: ToString>(result: Result<T, E>) -> Result<T, CallError> {
    result.map_err(|e| CallError { code: 1, message: e.to_string() })
}

/// Every method name `call` answers. `codebot-core` registers exactly these. The test `methods_match_the_router`
/// keeps the list and the `match` in `call` in step.
pub const METHODS: &[&str] = &[
    "team:support.decode",
    "team:protocol.negotiate",
    "team:capabilities.forProtocol",
    "team:capabilities.headers",
    "team:capabilities.fromHeaders",
    "team:frame.decode",
    "team:frame.encode",
    "team:chunk.encode",
    "team:chunk.decode",
    "team:auth.bearerToken",
    "team:auth.hashToken",
    "team:auth.accessLevel",
    "team:clientEvent.decode",
    "team:clientEvent.encode",
];

pub fn call(method: &str, params: &Value) -> Result<Value, CallError> {
    match method {
        "team:support.decode" => {
            let value = params.get("value").unwrap_or(&Value::Null);
            match params.get("version").and_then(Value::as_str).unwrap_or("expanded") {
                "v1" => failed(support::decode_support_v1(value)).map(|s| s.to_value()),
                "providerAware" => failed(support::decode_support_provider_aware(value)).map(|s| s.to_value()),
                "v9" => failed(support::decode_support_v9(value)).map(|s| s.to_value()),
                "v10" => failed(support::decode_support_v10(value)).map(|s| s.to_value()),
                "expanded" => failed(support::decode_support_expanded(value)).map(|s| s.to_value()),
                other => Err(bad(format!("unknown version {other}"))),
            }
        }
        "team:protocol.negotiate" => {
            let local = range(params.get("local").unwrap_or(&Value::Null))?;
            let remote = range(params.get("remote").unwrap_or(&Value::Null))?;
            Ok(json!({
                "protocol": support::highest_common_protocol(local, remote),
                "update": support::protocol_update_direction(local, remote).map(support::UpdateDirection::as_str),
            }))
        }
        "team:capabilities.forProtocol" => {
            Ok(json!(registry().for_protocol(params.get("protocol").and_then(Value::as_i64))))
        }
        "team:capabilities.headers" => {
            let capabilities: Vec<String> =
                serde_json::from_value(params.get("capabilities").cloned().unwrap_or_default())
                    .map_err(|_| bad("capabilities must be a list of text"))?;
            let headers = support::capability_headers(params.get("protocol").and_then(Value::as_i64), &capabilities);
            Ok(Value::Object(headers.into_iter().map(|(k, v)| (k, Value::from(v))).collect()))
        }
        "team:capabilities.fromHeaders" => {
            let headers =
                params.get("headers").and_then(Value::as_object).ok_or_else(|| bad("headers must be an object"))?;
            let lookup = |name: &str| {
                headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).and_then(|(_, value)| match value {
                    Value::String(text) => Some(HeaderValue::One(text.clone())),
                    Value::Array(items) => {
                        Some(HeaderValue::Many(items.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()))
                    }
                    _ => None,
                })
            };
            Ok(json!({
                "protocol": support::request_protocol(lookup),
                "capabilities": support::request_capabilities(lookup),
            }))
        }
        "team:frame.decode" => {
            let family = text(params, "family")?;
            let input = params.get("text").and_then(Value::as_str).ok_or_else(|| bad("text must be text"))?;
            let input = FrameInput::Text(input);
            match family {
                "rpc" => failed(framing::decode_rpc_frame(input)).map(|f| f.to_value()),
                "auth" => failed(framing::decode_auth_frame(input)).map(|f| f.to_value()),
                "event" => failed(framing::decode_event_frame(input)).map(|f| f.to_value()),
                "file" => failed(framing::decode_file_control_frame(input)).map(|f| f.to_value()),
                other => Err(bad(format!("unknown family {other}"))),
            }
        }
        "team:frame.encode" => {
            failed(framing::encode_frame_value(params.get("frame").unwrap_or(&Value::Null))).map(Value::from)
        }
        "team:chunk.encode" => {
            let bytes = STANDARD.decode(text(params, "bytesBase64")?).map_err(|e| bad(e.to_string()))?;
            let chunk = FileChunk {
                transfer_id: text(params, "transferId")?.to_string(),
                offset: params
                    .get("offset")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| bad("offset must be a whole number"))?,
                bytes,
            };
            let maximum = params.get("maximumMessageSize").and_then(Value::as_u64).map(|n| n as usize);
            failed(framing::encode_file_chunk(&chunk, maximum)).map(|out| Value::from(STANDARD.encode(out)))
        }
        "team:chunk.decode" => {
            let frame = STANDARD.decode(text(params, "frameBase64")?).map_err(|e| bad(e.to_string()))?;
            let chunk = failed(framing::decode_file_chunk(&frame))?;
            Ok(
                json!({"transferId": chunk.transfer_id, "offset": chunk.offset, "bytesBase64": STANDARD.encode(chunk.bytes)}),
            )
        }
        "team:clientEvent.decode" => {
            let form = client_form(params)?;
            let value = params.get("value").unwrap_or(&Value::Null);
            let event = failed(client_events::decode(value))?;
            serde_json::from_str(&client_events::to_json(&event, form)).map_err(|e| bad(e.to_string()))
        }
        "team:clientEvent.encode" => {
            let value = params.get("event").unwrap_or(&Value::Null);
            let event = match client_form(params)? {
                Form::Wire => failed(client_events::decode(value))?,
                Form::Current => failed(client_events::from_current(value))?,
            };
            // `encodeTeamProtocolV1CurrentClientEvent` writes the wire names: `botId` for the typing target.
            Ok(Value::from(client_events::to_json(&event, Form::Wire)))
        }
        "team:auth.bearerToken" => Ok(json!(bearer_token(params.get("header").and_then(Value::as_str)))),
        "team:auth.hashToken" => Ok(json!(hash_token(text(params, "token")?))),
        "team:auth.accessLevel" => {
            let state = match params.get("state") {
                Some(Value::String(s)) if s == "closed" => AgentAccess::Closed,
                Some(other) => {
                    AgentAccess::Open(serde_json::from_value(other.clone()).map_err(|e| bad(e.to_string()))?)
                }
                None => return Err(bad("state is required")),
            };
            let member: AccessMember = serde_json::from_value(params.get("member").cloned().unwrap_or_default())
                .map_err(|e| bad(e.to_string()))?;
            Ok(serde_json::to_value(agent_access_level(&state, &member, text(params, "agentId")?))
                .unwrap_or(Value::Null))
        }
        other => Err(CallError { code: -32601, message: format!("no such method: {other}") }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn methods_match_the_router() {
        // Every listed name is routed (an unknown name answers -32601).
        for name in METHODS {
            let routed = match call(name, &Value::Null) {
                Ok(_) => true,
                Err(error) => error.code != -32601,
            };
            assert!(routed, "{name} is listed but not routed");
        }
        // Every name the router matches on is listed: read the match arms of `call` from this file.
        let source = include_str!("dispatch.rs");
        let body = source.split("pub fn call(").nth(1).and_then(|rest| rest.split("#[cfg(test)]").next()).unwrap_or("");
        let mut routed: Vec<&str> = Vec::new();
        for line in body.lines() {
            let line = line.trim_start();
            if let Some(rest) = line.strip_prefix("\"team:")
                && let Some(end) = rest.find('"')
                && rest[end + 1..].trim_start().starts_with("=>")
            {
                routed.push(&line[1..end + 6]);
            }
        }
        let mut listed: Vec<&str> = METHODS.to_vec();
        routed.sort_unstable();
        listed.sort_unstable();
        assert_eq!(routed, listed);
        assert_eq!(listed.len(), 14);
    }
}
