//! The servers on this computer (`src/main/local-servers/`) and the `localServers` channels
//! (`src/main/ipc/local-server-handlers.ts`): [`service::LocalServers`] over ports, its list file ([`registry`]) and
//! the pure line and request checks ([`lines`]).
pub mod lines;
pub mod process;
pub mod registry;
pub mod service;

use serde_json::Value;

/// `local-servers:create`, `local-servers:restart`, `local-servers:delete`.
pub const CHANNELS: [&str; 3] = ["local-servers:create", "local-servers:restart", "local-servers:delete"];

/// The handlers' text when this process has no `LocalServers` (a local server child).
pub const TEXT_NO_SERVERS: &str = "This process has no servers of its own.";

/// `INPUT_LIMITS.serverName`, `INPUT_LIMITS.identifier`.
const SERVER_NAME_LIMIT: usize = 32;
const IDENTIFIER_LIMIT: usize = 128;

/// `requireString(value, field, maxLength)`.
pub fn require_string(value: &Value, field: &str, max_length: usize) -> Result<String, String> {
    let Some(text) = value.as_str().filter(|text| !codebot_team::js::js_trim(text).is_empty()) else {
        return Err(format!("{field} is required."));
    };
    if codebot_team::js::utf16_len(text) > max_length {
        return Err(format!("{field} is too long."));
    }
    Ok(text.to_owned())
}

/// The input of a `localServers` channel: the name (`create`) or the server id (`restart`, `delete`).
pub fn parse_input(channel: &str, payload: &Value) -> Result<String, String> {
    match channel {
        "local-servers:create" => require_string(payload, "name", SERVER_NAME_LIMIT),
        _ => require_string(payload, "serverId", IDENTIFIER_LIMIT),
    }
}

/// Answers a `localServers` channel (`None`: this process has no servers of its own).
pub async fn call(
    servers: Option<&std::sync::Arc<service::LocalServers>>,
    channel: &str,
    payload: &Value,
) -> Result<Value, String> {
    let input = parse_input(channel, payload)?;
    let servers = servers.ok_or_else(|| TEXT_NO_SERVERS.to_owned())?;
    match channel {
        "local-servers:create" => servers.create(&input, false).await,
        "local-servers:restart" => servers.restart(&input).await.map(|()| Value::Null),
        "local-servers:delete" => servers.delete(&input, false).await.map(|()| Value::Null),
        _ => Err(format!("Unknown channel {channel}.")),
    }
}
