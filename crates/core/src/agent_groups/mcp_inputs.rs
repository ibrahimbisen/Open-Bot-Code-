//! The payload checks of the `mcpServers` channels (`src/main/ipc/mcp-inputs.ts`), with the same texts. Each parser
//! gives the value that the handler passes on (the TS parsed object, keys in the same order).
use super::inputs::{Checked, IDENTIFIER, require_string};
use codebot_runtime::js_text::utf16_len;
use serde_json::{Map, Value, json};

const SERVER_REQUIRED: &str = "An MCP server is required.";
const ENABLED_NOT_BOOLEAN: &str = "The enabled state must be a boolean.";

// `INPUT_LIMITS`.
const PATH: usize = 4_096;
const MCP_SERVER_NAME: usize = 80;
const MCP_COMMAND: usize = 4_096;
const MCP_ARGS: usize = 64;
const MCP_ARG_VALUE: usize = 4_096;
const MCP_ENV_VARIABLES: usize = 64;
const MCP_ENV_NAME: usize = 255;
const MCP_ENV_VALUE: usize = 8_192;
const MCP_HEADERS: usize = 32;
const MCP_HEADER_VALUE: usize = 8_192;
const MCP_URL: usize = 2_048;
const MCP_CLIENT_ID: usize = 1_024;
const MCP_CLIENT_SECRET: usize = 4_096;
const MCP_SCOPE: usize = 2_048;
const SIGN_IN_RELAY_ADDRESS: usize = 8_192;

fn record(value: &Value) -> Checked<&Map<String, Value>> {
    value.as_object().ok_or_else(|| SERVER_REQUIRED.to_owned())
}

/// `boundedText(value, field, maximum)`.
fn bounded_text(value: Option<&Value>, field: &str, maximum: usize) -> Checked<String> {
    let Some(Value::String(text)) = value else { return Err(format!("{field} must be text.")) };
    if utf16_len(text) > maximum {
        return Err(format!("{field} is too long."));
    }
    Ok(text.clone())
}

/// `boundedList(value, field, count, each)`.
fn bounded_list(value: Option<&Value>, field: &str, count: usize, each: usize) -> Checked<Vec<String>> {
    match value {
        Some(Value::Array(items)) if items.len() <= count => {
            items.iter().map(|item| bounded_text(Some(item), field, each)).collect()
        }
        _ => Err(format!("{field} holds too many entries.")),
    }
}

/// `pairList(value, field, count, each)`.
fn pair_list(value: Option<&Value>, field: &str, count: usize, each: usize) -> Checked<Vec<Value>> {
    let Some(Value::Array(items)) = value.filter(|value| value.as_array().is_some_and(|items| items.len() <= count))
    else {
        return Err(format!("{field} holds too many entries."));
    };
    items
        .iter()
        .map(|item| {
            let key = item
                .as_object()
                .and_then(|pair| pair.get("key"))
                .and_then(Value::as_str)
                .filter(|key| utf16_len(key) <= MCP_ENV_NAME)
                .ok_or_else(|| format!("{field} holds an invalid name."))?;
            let value = bounded_text(item.get("value"), field, each)?;
            Ok(json!({ "key": key, "value": value }))
        })
        .collect()
}

/// `parseMcpServerConfig(value)`.
fn server_config(value: Option<&Value>) -> Checked<Value> {
    let config = value.and_then(Value::as_object).ok_or_else(|| SERVER_REQUIRED.to_owned())?;
    let transport = match config.get("transport").and_then(Value::as_str) {
        Some(transport @ ("stdio" | "http")) => transport,
        _ => return Err("Choose a stdio or HTTP transport.".to_owned()),
    };
    let Some(enabled) = config.get("enabled").and_then(Value::as_bool) else {
        return Err(ENABLED_NOT_BOOLEAN.to_owned());
    };
    Ok(json!({
        "id": bounded_text(config.get("id"), "MCP server", IDENTIFIER)?,
        "name": require_string(config.get("name"), "Name", MCP_SERVER_NAME)?,
        "transport": transport,
        "enabled": enabled,
        "command": bounded_text(config.get("command"), "Command", MCP_COMMAND)?,
        "args": bounded_list(config.get("args"), "Arguments", MCP_ARGS, MCP_ARG_VALUE)?,
        "env": pair_list(config.get("env"), "Environment", MCP_ENV_VARIABLES, MCP_ENV_VALUE)?,
        "envPassthrough": bounded_list(config.get("envPassthrough"), "Environment", MCP_ENV_VARIABLES, MCP_ENV_NAME)?,
        "workingDirectory": bounded_text(config.get("workingDirectory"), "Working directory", PATH)?,
        "url": bounded_text(config.get("url"), "Address", MCP_URL)?,
        "headers": pair_list(config.get("headers"), "Headers", MCP_HEADERS, MCP_HEADER_VALUE)?,
    }))
}

/// `parseSaveMcpServer` and `parseTestMcpServer`: `{ config }`.
pub fn server(value: &Value) -> Checked<Value> {
    Ok(json!({ "config": server_config(record(value)?.get("config"))? }))
}

/// `parseRemoveMcpServer`: `{ mcpServerId }`.
pub fn remove(value: &Value) -> Checked<Value> {
    Ok(json!({ "mcpServerId": require_string(record(value)?.get("mcpServerId"), "MCP server", IDENTIFIER)? }))
}

/// `parseMcpSignInApp`: `{ mcpServerId }`.
pub fn sign_in_app(value: &Value) -> Checked<Value> {
    remove(value)
}

/// `parseCancelMcpSignIn`: `{ url }`.
pub fn cancel_sign_in(value: &Value) -> Checked<Value> {
    Ok(json!({ "url": require_string(record(value)?.get("url"), "Address", MCP_URL)? }))
}

/// `parseCompleteMcpSignInRelay`: `{ url, address }`.
pub fn complete_sign_in_relay(value: &Value) -> Checked<Value> {
    let input = record(value)?;
    Ok(json!({
        "url": require_string(input.get("url"), "Address", MCP_URL)?,
        "address": require_string(input.get("address"), "Address", SIGN_IN_RELAY_ADDRESS)?,
    }))
}

/// `parseSaveMcpSignInApp`: `{ mcpServerId, clientId, clientSecret, scope }`.
pub fn save_sign_in_app(value: &Value) -> Checked<Value> {
    let input = record(value)?;
    let mcp_server_id = require_string(input.get("mcpServerId"), "MCP server", IDENTIFIER)?;
    let client_id = bounded_text(input.get("clientId"), "Client ID", MCP_CLIENT_ID)?;
    let client_secret = match input.get("clientSecret") {
        Some(Value::Null) => Value::Null,
        other => Value::String(bounded_text(other, "Client secret", MCP_CLIENT_SECRET)?),
    };
    Ok(json!({
        "mcpServerId": mcp_server_id,
        "clientId": client_id,
        "clientSecret": client_secret,
        "scope": bounded_text(input.get("scope"), "Scope", MCP_SCOPE)?,
    }))
}

/// `parseSetMcpServerEnabled`: `{ mcpServerId, enabled }` (the enabled state is checked first).
pub fn set_enabled(value: &Value) -> Checked<Value> {
    let input = record(value)?;
    let Some(enabled) = input.get("enabled").and_then(Value::as_bool) else {
        return Err(ENABLED_NOT_BOOLEAN.to_owned());
    };
    Ok(json!({ "mcpServerId": require_string(input.get("mcpServerId"), "MCP server", IDENTIFIER)?, "enabled": enabled }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Value {
        json!({
            "id": "m1", "name": "Files", "transport": "stdio", "enabled": true, "command": "npx",
            "args": ["-y", "x"], "env": [{ "key": "A", "value": "1", "extra": true }], "envPassthrough": ["HOME"],
            "workingDirectory": "", "url": "", "headers": [], "unknown": 1,
        })
    }

    #[test]
    fn a_server_keeps_the_known_fields_in_order() {
        let parsed = server(&json!({ "config": config() })).unwrap();
        let keys: Vec<&String> = parsed["config"].as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            ["id", "name", "transport", "enabled", "command", "args", "env", "envPassthrough", "workingDirectory", "url", "headers"]
        );
        assert_eq!(parsed["config"]["env"], json!([{ "key": "A", "value": "1" }]));
    }

    #[test]
    fn the_texts_are_those_of_mcp_inputs() {
        let with = |key: &str, value: Value| {
            let mut config = config();
            config[key] = value;
            server(&json!({ "config": config })).unwrap_err()
        };
        assert_eq!(server(&json!([])).unwrap_err(), SERVER_REQUIRED);
        assert_eq!(server(&json!({})).unwrap_err(), SERVER_REQUIRED);
        assert_eq!(with("transport", json!("sse")), "Choose a stdio or HTTP transport.");
        assert_eq!(with("enabled", json!(1)), ENABLED_NOT_BOOLEAN);
        assert_eq!(with("id", json!(1)), "MCP server must be text.");
        assert_eq!(with("name", json!("  ")), "Name is required.");
        assert_eq!(with("name", json!("n".repeat(81))), "Name is too long.");
        assert_eq!(with("args", json!(vec!["a"; 65])), "Arguments holds too many entries.");
        assert_eq!(with("args", json!([1])), "Arguments must be text.");
        assert_eq!(with("env", json!([{ "key": 1, "value": "" }])), "Environment holds an invalid name.");
        assert_eq!(with("headers", json!({})), "Headers holds too many entries.");
        assert_eq!(with("url", json!("u".repeat(2049))), "Address is too long.");
        assert_eq!(remove(&json!({ "mcpServerId": "" })).unwrap_err(), "MCP server is required.");
        assert_eq!(cancel_sign_in(&json!({ "url": 1 })).unwrap_err(), "Address is required.");
        assert_eq!(set_enabled(&json!({ "mcpServerId": 1 })).unwrap_err(), ENABLED_NOT_BOOLEAN);
        assert_eq!(
            save_sign_in_app(&json!({ "mcpServerId": "m1", "clientId": "c", "clientSecret": null, "scope": "s" })).unwrap(),
            json!({ "mcpServerId": "m1", "clientId": "c", "clientSecret": null, "scope": "s" })
        );
        assert_eq!(
            save_sign_in_app(&json!({ "mcpServerId": "m1", "clientId": "c", "scope": "s" })).unwrap_err(),
            "Client secret must be text."
        );
    }
}
