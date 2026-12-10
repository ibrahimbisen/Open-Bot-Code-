//! Wire framing and the guard against control messages this crate does not know.
use serde_json::Value;

/// CLI versions whose control protocol was verified against golden traces.
pub const VERIFIED_CLI_VERSIONS: &[&str] = &["2.1.336"];

/// Control requests the CLI sends to the host. Anything else is a protocol violation.
pub const CLI_TO_HOST: &[&str] = &["can_use_tool", "hook_callback", "mcp_message", "elicitation", "request_user_dialog"];

/// Control requests the host may send to the CLI (SDKControlRequestInner of SDK 0.3.309, minus CLI-to-host ones).
pub const HOST_TO_CLI: &[&str] = &[
    "interrupt", "initialize", "set_permission_mode", "set_model", "set_max_thinking_tokens", "rename_session",
    "set_color", "mcp_status", "get_context_usage", "get_session_cost", "list_models", "get_usage",
    "get_binary_version", "mcp_call", "file_suggestions", "rewind_files", "cancel_async_message", "read_file",
    "seed_read_state", "mcp_set_servers", "register_repo_root", "reload_plugins", "reload_skills",
    "reload_output_styles", "mcp_reconnect", "mcp_toggle", "stop_task", "background_tasks", "get_task_output",
    "apply_flag_settings", "get_settings", "get_hooks_listing", "update_settings", "list_permission_rules",
    "mcp_read_resource",
];

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("unparseable line from the CLI: {0}")]
    BadJson(String),
    #[error("unknown control request subtype `{0}` from the CLI (protocol drift; CLI not verified)")]
    UnknownControlRequest(String),
    #[error("control message without request_id: {0}")]
    MissingRequestId(String),
}

#[derive(Debug, Clone)]
pub enum Inbound {
    ControlRequest { request_id: String, subtype: String, request: Value },
    ControlResponse { request_id: String, result: Result<Value, String> },
    ControlCancel { request_id: String },
    KeepAlive,
    /// Any conversation message (system, assistant, user, stream_event, result, rate_limit_event, ...).
    Message(Value),
}

pub fn parse_line(line: &str) -> Result<Inbound, ProtocolError> {
    // Read like `JSON.parse`: the CLI (Node) writes a lone surrogate escape for text cut inside an emoji.
    let v: Value = codebot_bridge::line_json::parse_value(line.as_bytes()).map_err(|_| ProtocolError::BadJson(line.chars().take(200).collect()))?;
    let ty = v.get("type").and_then(Value::as_str).unwrap_or("");
    match ty {
        "control_request" => {
            let request_id = v
                .get("request_id")
                .and_then(Value::as_str)
                .ok_or_else(|| ProtocolError::MissingRequestId(line.chars().take(200).collect()))?
                .to_string();
            let request = v.get("request").cloned().unwrap_or(Value::Null);
            let subtype = request.get("subtype").and_then(Value::as_str).unwrap_or("").to_string();
            if !CLI_TO_HOST.contains(&subtype.as_str()) {
                return Err(ProtocolError::UnknownControlRequest(subtype));
            }
            Ok(Inbound::ControlRequest { request_id, subtype, request })
        }
        "control_response" => {
            let r = v.get("response").cloned().unwrap_or(Value::Null);
            let request_id = r.get("request_id").and_then(Value::as_str).unwrap_or("").to_string();
            if request_id.is_empty() {
                return Err(ProtocolError::MissingRequestId(line.chars().take(200).collect()));
            }
            let result = match r.get("subtype").and_then(Value::as_str) {
                Some("success") => Ok(r.get("response").cloned().unwrap_or(Value::Null)),
                _ => Err(r.get("error").and_then(Value::as_str).unwrap_or("unknown error").to_string()),
            };
            Ok(Inbound::ControlResponse { request_id, result })
        }
        "control_cancel_request" => Ok(Inbound::ControlCancel {
            request_id: v.get("request_id").and_then(Value::as_str).unwrap_or("").to_string(),
        }),
        "keep_alive" => Ok(Inbound::KeepAlive),
        _ => Ok(Inbound::Message(v)),
    }
}

/// True when `version` (e.g. "2.1.336") is one the golden traces were recorded with.
pub fn is_verified_version(version: &str) -> bool {
    VERIFIED_CLI_VERSIONS.contains(&version)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The CLI (Node) writes text cut inside an emoji as a lone surrogate escape; the TS client reads the line with
    /// `JSON.parse`, so it is read here too (U+FFFD), not dropped as bad JSON. A control request keeps its id.
    #[test]
    fn lines_with_a_lone_surrogate_are_read() {
        let line = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Plan \ud83c"}]}}"#;
        let Ok(Inbound::Message(message)) = parse_line(line) else { panic!("{line}") };
        assert_eq!(message["message"]["content"][0]["text"], "Plan \u{FFFD}");
        let line = r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"echo \udc00"}}}"#;
        let Ok(Inbound::ControlRequest { request_id, request, .. }) = parse_line(line) else { panic!("{line}") };
        assert_eq!((request_id.as_str(), &request["input"]["command"]), ("r1", &Value::from("echo \u{FFFD}")));
        assert!(matches!(parse_line("{\"type\":"), Err(ProtocolError::BadJson(_))));
    }
}
