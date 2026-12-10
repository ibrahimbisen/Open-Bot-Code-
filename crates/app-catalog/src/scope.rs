//! Scoped channels (`scopedHandler` and `scopedQueryHandler`, src/main/ipc/scoped-handler.ts): the argument is
//! `{ serverId, payload }`; `parseAgentRequest` checks it before the payload decoder runs.
use serde_json::Value;

use crate::error::ChannelError;
use crate::js::{IDENTIFIER_LIMIT, js_len, js_trim};

/// `requireString(value, field, maxLength)`.
pub fn require_string<'v>(value: Option<&'v Value>, field: &str, maximum: usize) -> Result<&'v str, ChannelError> {
    match value.and_then(Value::as_str) {
        Some(text) if !js_trim(text).is_empty() => {
            if js_len(text) > maximum {
                Err(ChannelError::plain(format!("{field} is too long.")))
            } else {
                Ok(text)
            }
        }
        _ => Err(ChannelError::plain(format!("{field} is required."))),
    }
}

/// `parseAgentRequest(value)`: the server id and the payload (`undefined` is `None`).
pub fn parse(value: &Value) -> Result<(&str, Option<&Value>), ChannelError> {
    let Some(object) = value.as_object() else { return Err(ChannelError::plain("Invalid agent request.")) };
    let server_id = require_string(object.get("serverId"), "serverId", IDENTIFIER_LIMIT)?;
    Ok((server_id, object.get("payload")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scope_errors_follow_parse_agent_request() {
        assert_eq!(parse(&json!(null)).unwrap_err().message, "Invalid agent request.");
        assert_eq!(parse(&json!([])).unwrap_err().message, "Invalid agent request.");
        assert_eq!(parse(&json!({"serverId": " "})).unwrap_err().message, "serverId is required.");
        assert_eq!(parse(&json!({"serverId": "x".repeat(129)})).unwrap_err().message, "serverId is too long.");
        let request = json!({"serverId": "local", "payload": {"a": 1}});
        assert_eq!(parse(&request).unwrap(), ("local", Some(&json!({"a": 1}))));
    }
}
