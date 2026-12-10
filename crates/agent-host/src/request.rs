//! The request envelope and the small decoders of the agent channels (`src/main/ipc/agent-inputs.ts`,
//! `src/main/ipc/validation.ts`), with Electron's error texts.
//!
//! Every agent channel is scoped: the renderer sends `{ serverId, payload }`. The Tauri shell already refuses every
//! server but the local one (`require_local_server`), so a handler here always runs the `local` branch of
//! `scopedHandler` and decodes `payload` as Electron does.
use crate::error::{AgentError, AgentResult};
use codebot_runtime::js_text::{js_trim, utf16_len};
use serde_json::{Map, Value};

/// `INPUT_LIMITS.identifier`.
pub const IDENTIFIER_LIMIT: usize = 128;

/// `parseAgentRequest`: an object with a non-empty `serverId` string. Gives the payload (`undefined` becomes null).
pub fn scoped_payload(params: &Value) -> AgentResult<Value> {
    let Some(object) = params.as_object() else {
        return Err(AgentError::invalid("Invalid agent request."));
    };
    require_string(object.get("serverId"), "serverId", IDENTIFIER_LIMIT)?;
    Ok(object.get("payload").cloned().unwrap_or(Value::Null))
}

/// `requireString(value, field, maxLength)`: a string with a non-blank JavaScript `trim`, at most `max_length` UTF-16
/// units.
pub fn require_string(value: Option<&Value>, field: &str, max_length: usize) -> AgentResult<String> {
    let Some(text) = value.and_then(Value::as_str).filter(|text| !js_trim(text).is_empty()) else {
        return Err(AgentError::invalid(format!("{field} is required.")));
    };
    if utf16_len(text) > max_length {
        return Err(AgentError::invalid(format!("{field} is too long.")));
    }
    Ok(text.to_string())
}

/// `parseAgentId`: the payload itself is the agent id.
pub fn agent_id(payload: &Value) -> AgentResult<String> {
    require_string(Some(payload), "agentId", IDENTIFIER_LIMIT)
}

/// `isObject` (`isDynamicRecord`): a plain object, not an array, not null.
pub fn object(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

/// `optionalBoolean(value, field)`.
pub fn optional_boolean(value: Option<&Value>, field: &str) -> AgentResult<Option<bool>> {
    match value {
        None => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(AgentError::invalid(format!("{field} must be a boolean."))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn envelope_and_strings() {
        assert_eq!(scoped_payload(&json!({ "serverId": "local", "payload": "a1" })).unwrap(), json!("a1"));
        assert_eq!(scoped_payload(&json!({ "serverId": "local" })).unwrap(), Value::Null);
        assert_eq!(scoped_payload(&json!([])).unwrap_err().message, "Invalid agent request.");
        assert_eq!(scoped_payload(&json!({ "serverId": " " })).unwrap_err().message, "serverId is required.");
        assert_eq!(agent_id(&json!("x".repeat(129))).unwrap_err().message, "agentId is too long.");
        assert_eq!(agent_id(&json!("\u{feff}")).unwrap_err().message, "agentId is required.");
        assert_eq!(agent_id(&json!("a1")).unwrap(), "a1");
    }
}
