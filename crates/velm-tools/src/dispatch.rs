//! The bridge methods the core registers (`crates/core`, like `codebot_messaging::dispatch`), so the TypeScript agents
//! reach the same tools through `src/main/rust-bridge/velm-tools.ts`:
//!
//! - `velm:tools.list` → `{ enabled, tools: [{name, description, inputSchema}] }` (no tools while the flag is off)
//! - `velm:tools.call` `{ tool, arguments }` → the tool's answer, `{ success, contentItems }`
//!
//! Blocking: call it from `spawn_blocking`.

use serde_json::{Value, json};

use crate::{flag, schema, tools};

pub const METHODS: &[&str] = &["velm:tools.list", "velm:tools.call"];

/// JSON-RPC error codes, as `codebot_bridge::protocol::code`.
pub const INVALID_PARAMS: i64 = -32602;
pub const METHOD_NOT_FOUND: i64 = -32601;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for DispatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub fn call(method: &str, params: &Value) -> Result<Value, DispatchError> {
    match method {
        "velm:tools.list" => {
            // While off, no tools, and the reason (for a log line or a settings page).
            Ok(match flag::off_reason() {
                None => json!({ "enabled": true, "tools": schema::definitions() }),
                Some(reason) => json!({ "enabled": false, "reason": reason, "tools": [] }),
            })
        }
        "velm:tools.call" => {
            let tool = params.get("tool").and_then(Value::as_str).ok_or_else(|| DispatchError {
                code: INVALID_PARAMS,
                message: "velm:tools.call needs { tool, arguments }.".into(),
            })?;
            let arguments = params.get("arguments").unwrap_or(&Value::Null);
            Ok(tools::run(tool, arguments))
        }
        other => Err(DispatchError { code: METHOD_NOT_FOUND, message: format!("{other} is not a Velm tools method.") }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_without_a_tool_is_refused_and_an_unknown_method_too() {
        assert_eq!(call("velm:tools.call", &json!({})).unwrap_err().code, INVALID_PARAMS);
        assert_eq!(call("velm:nope", &json!({})).unwrap_err().code, METHOD_NOT_FOUND);
    }
}
