//! `McpServerStore` of `src/backend/mcp-server-store.ts` on its Rust database route (`mcpGoToRust`: the `db:mcp.*`
//! calls of `codebot_db::mcp`), with `readServer` (a row that cannot be read is left out; a column that cannot be read
//! turns the server off), the checks of `save`, and `registerMcpSecretValues` for each row read.
//!
//! The database is behind [`McpRows`] (the agent host gives the app's `MainDb`), so this crate does not depend on
//! `codebot-db`.
use crate::Failure;
use crate::js::utf16_len;
use crate::redaction::register_mcp_secret_values;
use crate::texts::{Param, text, text_with};
use codebot_runtime::tools::net::mcp::{
    KeyValue, McpServerConfig, is_reserved_mcp_server_name, mcp_config_error, normalize_mcp_config,
};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

// INPUT_LIMITS (packages/contracts/src/input-limits.ts).
pub const IDENTIFIER: usize = 128;
pub const PATH: usize = 4_096;
pub const MCP_SERVERS: usize = 100;
pub const MCP_SERVER_NAME: usize = 80;
pub const MCP_COMMAND: usize = 4_096;
pub const MCP_ARGS: usize = 64;
pub const MCP_ARG_VALUE: usize = 4_096;
pub const MCP_ENV_VARIABLES: usize = 64;
pub const MCP_ENV_NAME: usize = 255;
pub const MCP_ENV_VALUE: usize = 8_192;
pub const MCP_HEADERS: usize = 32;
pub const MCP_HEADER_VALUE: usize = 8_192;
pub const MCP_URL: usize = 2_048;

/// The class of `McpServerError` (`class McpServerError extends Error {}`: its name stays `Error`).
pub const MCP_SERVER_ERROR: &str = "McpServerError";

/// `new McpServerError(message)`.
pub fn mcp_server_error(message: impl Into<String>) -> Failure {
    Failure::of(MCP_SERVER_ERROR, "Error", message)
}

/// The `db:mcp.*` calls (`rust.call(method, input)` of the TypeScript route): the result, or the thrown error.
pub trait McpRows: Send + Sync {
    fn call(&self, method: &str, input: &Value) -> Result<Value, Failure>;
}

/// `MCP_REMOTE_BRIDGES`.
const MCP_REMOTE_BRIDGES: [(&str, &str, &str); 6] = [
    ("canva", "https://mcp.canva.com/mcp", "https://mcp.canva.com/mcp"),
    ("linear", "https://mcp.linear.app/sse", "https://mcp.linear.app/mcp"),
    ("notion", "https://mcp.notion.com/mcp", "https://mcp.notion.com/mcp"),
    ("figma", "https://mcp.figma.com/mcp", "https://mcp.figma.com/mcp"),
    ("sentry", "https://mcp.sentry.dev/mcp", "https://mcp.sentry.dev/mcp"),
    ("stripe", "https://mcp.stripe.com", "https://mcp.stripe.com"),
];

/// `CATALOG_PIN_MOVES`: (name, earlier argument lists, current arguments).
type PinMove = (&'static str, &'static [&'static [&'static str]], &'static [&'static str]);
const CATALOG_PIN_MOVES: [PinMove; 1] =
    [("apple-apps", &[&["-y", "mcp-icloud@2.1.3"]], &["-y", "mcp-icloud@2.1.4"])];

fn bounded(value: &str, maximum: usize) -> bool {
    utf16_len(value) <= maximum
}

fn bounded_list(values: &[String], count: usize, each: usize) -> bool {
    values.len() <= count && values.iter().all(|value| bounded(value, each))
}

fn pair_list(pairs: &[KeyValue], count: usize, each: usize) -> bool {
    pairs.len() <= count && pairs.iter().all(|pair| bounded(&pair.key, MCP_ENV_NAME) && bounded(&pair.value, each))
}

/// `isMcpServerConfig(config)` (the limits; the types hold by construction).
pub fn is_mcp_server_config(config: &McpServerConfig) -> bool {
    bounded(&config.id, IDENTIFIER)
        && bounded(&config.name, MCP_SERVER_NAME)
        && (config.transport == "stdio" || config.transport == "http")
        && bounded(&config.command, MCP_COMMAND)
        && bounded_list(&config.args, MCP_ARGS, MCP_ARG_VALUE)
        && pair_list(&config.env, MCP_ENV_VARIABLES, MCP_ENV_VALUE)
        && bounded_list(&config.env_passthrough, MCP_ENV_VARIABLES, MCP_ENV_NAME)
        && bounded(&config.working_directory, PATH)
        && bounded(&config.url, MCP_URL)
        && pair_list(&config.headers, MCP_HEADERS, MCP_HEADER_VALUE)
}

/// `crypto.randomUUID()`.
pub fn random_uuid() -> String {
    let mut bytes: [u8; 16] = rand::random();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// `createMcpServerId()`.
pub fn create_mcp_server_id() -> String {
    format!("mcp-{}", random_uuid())
}

/// `new Date().toISOString()`.
pub fn now_iso() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    iso_time(now.as_millis() as i64)
}

/// `new Date(ms).toISOString()` for a time after 1970.
pub fn iso_time(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    // Civil date from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1_000 % 60,
        rest % 1_000
    )
}

/// A row as `readServer` gives it: the config and the columns that could not be read.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredServer {
    pub config: McpServerConfig,
    pub unreadable: Vec<String>,
}

/// What the store logs (`logger.warn(message, { mcpServerId, reason })`), once per row and reason.
pub type WarnSink = Arc<dyn Fn(&str, Option<&str>, &str) + Send + Sync>;

/// Where new server ids come from (`createMcpServerId`; tests give a counter).
pub type IdSource = Arc<dyn Fn() -> String + Send + Sync>;

/// `McpServerStore`.
pub struct McpServerStore {
    rows: Arc<dyn McpRows>,
    reported: Mutex<HashSet<String>>,
    warn: WarnSink,
    ids: IdSource,
}

impl McpServerStore {
    pub fn new(rows: Arc<dyn McpRows>) -> Self {
        let warn: WarnSink = Arc::new(|message, mcp_server_id, reason| {
            tracing::warn!(target: "mcp-server-store", mcp_server_id, reason, "{message}");
        });
        Self::with_warn(rows, warn)
    }

    pub fn with_warn(rows: Arc<dyn McpRows>, warn: WarnSink) -> Self {
        Self { rows, reported: Mutex::new(HashSet::new()), warn, ids: Arc::new(create_mcp_server_id) }
    }

    /// The same store with its ids from `ids`.
    pub fn with_ids(self, ids: IdSource) -> Self {
        Self { ids, ..self }
    }

    /// `list()`.
    pub fn list(&self) -> Result<Vec<McpServerConfig>, Failure> {
        let rows = database_rows(self.rows.call("db:mcp.rows", &json!({}))?)?;
        Ok(rows.iter().filter_map(|row| self.read_server(row)).map(|stored| stored.config).collect())
    }

    /// `listEnabled()`.
    pub fn list_enabled(&self) -> Result<Vec<McpServerConfig>, Failure> {
        Ok(self.list()?.into_iter().filter(|config| config.enabled).collect())
    }

    /// `get(mcpServerId)`.
    pub fn get(&self, mcp_server_id: &str) -> Result<Option<McpServerConfig>, Failure> {
        Ok(self.read(mcp_server_id)?.map(|stored| stored.config))
    }

    /// `save(config, now)`.
    pub fn save(&self, config: &McpServerConfig, now: &str) -> Result<McpServerConfig, Failure> {
        let normalized = normalize_mcp_config(config);
        if let Some(error) = mcp_config_error(&normalized) {
            return Err(mcp_server_error(error));
        }
        if !is_mcp_server_config(&normalized) {
            return Err(mcp_server_error(text("error.backend.mcpServerInvalid")));
        }
        let existing = if normalized.id.is_empty() { None } else { self.get(&normalized.id)? };
        if !normalized.id.is_empty() && existing.is_none() {
            return Err(mcp_server_error(text("error.backend.mcpServerGone")));
        }
        let id = match &existing {
            Some(existing) if !existing.id.is_empty() => existing.id.clone(),
            _ => (self.ids)(),
        };
        let stored = McpServerConfig { id, ..normalized.clone() };
        let json_text = |value: &Value| serde_json::to_string(value).unwrap_or_default();
        let config_json = stored.to_json();
        let answer = self.rows.call(
            "db:mcp.save",
            &json!({
                "id": stored.id,
                "existing": existing.is_some(),
                "limit": MCP_SERVERS,
                "reserved": is_reserved_mcp_server_name(&stored.name),
                "name": stored.name,
                "transport": stored.transport,
                "enabled": stored.enabled,
                "command": stored.command,
                "argsJson": json_text(&config_json["args"]),
                "envJson": json_text(&config_json["env"]),
                "envPassthroughJson": json_text(&config_json["envPassthrough"]),
                "workingDirectory": stored.working_directory,
                "url": stored.url,
                "headersJson": json_text(&config_json["headers"]),
                "now": now,
            }),
        )?;
        match answer.get("status").and_then(Value::as_str) {
            Some("limit") => Err(mcp_server_error(text_with(
                "error.backend.mcpServerLimit",
                &[("limit", Param::Number(MCP_SERVERS as f64))],
            ))),
            Some("nameTaken") => Err(mcp_server_error(text_with(
                "error.backend.mcpServerNameTaken",
                &[("name", Param::Text(&normalized.name))],
            ))),
            _ => Ok(stored),
        }
    }

    /// `remove(mcpServerId)`.
    pub fn remove(&self, mcp_server_id: &str) -> Result<(), Failure> {
        self.rows.call("db:mcp.remove", &json!({ "id": mcp_server_id }))?;
        Ok(())
    }

    /// `setEnabled(mcpServerId, enabled, now)`.
    pub fn set_enabled(&self, mcp_server_id: &str, enabled: bool, now: &str) -> Result<McpServerConfig, Failure> {
        let Some(stored) = self.read(mcp_server_id)? else {
            return Err(mcp_server_error(text("error.backend.mcpServerGone")));
        };
        let current = stored.config;
        if enabled && !stored.unreadable.is_empty() {
            return self.save(&McpServerConfig { enabled, ..current }, now);
        }
        self.rows.call("db:mcp.setEnabled", &json!({ "id": mcp_server_id, "enabled": enabled, "now": now }))?;
        Ok(McpServerConfig { enabled, ..current })
    }

    /// `migrateCatalogRows(now)`: the number of rows changed.
    pub fn migrate_catalog_rows(&self, now: &str) -> Result<i64, Failure> {
        let pins: Vec<Value> = CATALOG_PIN_MOVES
            .iter()
            .map(|(name, earlier, current)| json!({ "name": name, "earlier": earlier, "current": current }))
            .collect();
        let bridges: Vec<Value> = MCP_REMOTE_BRIDGES
            .iter()
            .map(|(name, remote_url, url)| json!({ "name": name, "remoteUrl": remote_url, "url": url }))
            .collect();
        let answer =
            self.rows.call("db:mcp.migrateCatalog", &json!({ "now": now, "pins": pins, "bridges": bridges }))?;
        Ok(answer.as_i64().unwrap_or_default())
    }

    fn read(&self, mcp_server_id: &str) -> Result<Option<StoredServer>, Failure> {
        let row = self.rows.call("db:mcp.row", &json!({ "id": mcp_server_id }))?;
        Ok(match row {
            Value::Object(row) => self.read_server(&row),
            _ => None,
        })
    }

    fn report(&self, row: &Map<String, Value>, message: &str, reason: &str) {
        let mcp_server_id = row.get("mcp_server_id").and_then(Value::as_str);
        let key = format!("{}\u{0}{reason}", mcp_server_id.unwrap_or("null"));
        if !self.reported.lock().unwrap_or_else(PoisonError::into_inner).insert(key) {
            return;
        }
        (self.warn)(message, mcp_server_id, reason);
    }

    /// `readServer(row, report)`.
    pub fn read_server(&self, row: &Map<String, Value>) -> Option<StoredServer> {
        match read_columns(row) {
            Err(reason) => {
                self.report(row, "An MCP server row cannot be read, so it is left out.", &reason);
                None
            }
            Ok((mut config, mut unreadable)) => {
                let bare = McpServerConfig {
                    command: String::new(),
                    args: Vec::new(),
                    env: Vec::new(),
                    env_passthrough: Vec::new(),
                    working_directory: String::new(),
                    url: String::new(),
                    headers: Vec::new(),
                    ..config.clone()
                };
                if !is_mcp_server_config(&bare) {
                    self.report(
                        row,
                        "An MCP server row cannot be read, so it is left out.",
                        "The id or the name is past its limit.",
                    );
                    return None;
                }
                if !bounded(&config.command, MCP_COMMAND) {
                    unreadable.push("command".to_owned());
                    config.command.clear();
                }
                if !bounded(&config.working_directory, PATH) {
                    unreadable.push("working_directory".to_owned());
                    config.working_directory.clear();
                }
                if !bounded(&config.url, MCP_URL) {
                    unreadable.push("url".to_owned());
                    config.url.clear();
                }
                if !bounded_list(&config.args, MCP_ARGS, MCP_ARG_VALUE) {
                    unreadable.push("args_json".to_owned());
                    config.args.clear();
                }
                if !pair_list(&config.env, MCP_ENV_VARIABLES, MCP_ENV_VALUE) {
                    unreadable.push("env_json".to_owned());
                    config.env.clear();
                }
                if !bounded_list(&config.env_passthrough, MCP_ENV_VARIABLES, MCP_ENV_NAME) {
                    unreadable.push("env_passthrough_json".to_owned());
                    config.env_passthrough.clear();
                }
                if !pair_list(&config.headers, MCP_HEADERS, MCP_HEADER_VALUE) {
                    unreadable.push("headers_json".to_owned());
                    config.headers.clear();
                }
                if !unreadable.is_empty() {
                    config.enabled = false;
                    self.report(
                        row,
                        "An MCP server row has columns that cannot be read, so it is turned off.",
                        &unreadable.join(", "),
                    );
                }
                register_mcp_secret_values(&config);
                Some(StoredServer { config, unreadable })
            }
        }
    }
}

/// `databaseRows(value)`.
fn database_rows(value: Value) -> Result<Vec<Map<String, Value>>, Failure> {
    let Value::Array(rows) = value else {
        return Err(Failure::error("Invalid SQLite result set."));
    };
    rows.into_iter()
        .enumerate()
        .map(|(index, row)| match row {
            Value::Object(row) => Ok(row),
            _ => Err(Failure::error(format!("Invalid SQLite row at index {index}."))),
        })
        .collect()
}

fn required_string(row: &Map<String, Value>, key: &str) -> Result<String, String> {
    row.get(key).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| format!("Invalid SQLite column {key}."))
}

fn decode_strings(value: &Value) -> Option<Vec<String>> {
    value.as_array()?.iter().map(|item| item.as_str().map(str::to_owned)).collect()
}

fn decode_pairs(value: &Value) -> Option<Vec<KeyValue>> {
    value
        .as_array()?
        .iter()
        .map(|item| {
            let item = item.as_object()?;
            let key = item.get("key")?.as_str()?;
            let value = item.get("value")?.as_str()?;
            (bounded(key, MCP_ENV_NAME) && bounded(value, MCP_ENV_VALUE))
                .then(|| KeyValue { key: key.to_owned(), value: value.to_owned() })
        })
        .collect()
}

/// The first part of `readServer`: the columns, or the reason the row is left out. A JSON column that cannot be read
/// is empty and named in the list, in the order of the columns.
fn read_columns(row: &Map<String, Value>) -> Result<(McpServerConfig, Vec<String>), String> {
    let mut unreadable = Vec::new();
    let transport = required_string(row, "transport")?;
    if transport != "stdio" && transport != "http" {
        return Err("Invalid SQLite column transport.".to_owned());
    }
    let id = required_string(row, "mcp_server_id")?;
    let name = required_string(row, "name")?;
    let enabled = row.get("enabled").and_then(Value::as_f64) == Some(1.0);
    let command = required_string(row, "command")?;
    let args = list(row, "args_json", decode_strings, &mut unreadable);
    let env = list(row, "env_json", decode_pairs, &mut unreadable);
    let env_passthrough = list(row, "env_passthrough_json", decode_strings, &mut unreadable);
    let working_directory = required_string(row, "working_directory")?;
    let url = required_string(row, "url")?;
    let headers = list(row, "headers_json", decode_pairs, &mut unreadable);
    let config = McpServerConfig {
        id,
        name,
        transport,
        enabled,
        command,
        args,
        env,
        env_passthrough,
        working_directory,
        url,
        headers,
    };
    Ok((config, unreadable))
}

/// `list(key, decode)`: `decode(JSON.parse(column))`, or empty with the key marked unreadable.
fn list<T>(
    row: &Map<String, Value>,
    key: &str,
    decode: impl Fn(&Value) -> Option<Vec<T>>,
    unreadable: &mut Vec<String>,
) -> Vec<T> {
    let decoded = row
        .get(key)
        .and_then(Value::as_str)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|value| decode(&value));
    decoded.unwrap_or_else(|| {
        unreadable.push(key.to_owned());
        Vec::new()
    })
}
