//! The extension files the Pi client gives `pi --extension`: the MCP servers (`createPiMcpExtension` of
//! `pi-mcp.ts`, with `pi-mcp-names.ts`), the key providers (`createPiKeyExtension` of `pi-key-providers.ts`) and the
//! custom endpoints (`createPiCustomEndpointExtension` of `pi-custom-endpoints.ts`). The sources are the bytes the TS
//! functions write (`sources/*.mjs.txt`, written by `tests/ts/gen-pi-sources.ts`). Each extension lives in its own
//! `codebot-pi-XXXXXX` folder; values that are secrets go in environment variables, not in the files.

use super::messages::node_fs_error;
use super::redaction::is_inherited_profile_value;
use super::{PiFailure, PiRelay, PiStdioRelay};
use regex::Regex;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const MCP_SOURCE: &str = include_str!("sources/mcp.mjs.txt");
const INCEPTION_SOURCE: &str = include_str!("sources/inception.mjs.txt");
const DEEPSEEK_SOURCE: &str = include_str!("sources/deepseek.mjs.txt");
const OPENROUTER_SOURCE: &str = include_str!("sources/openrouter.mjs.txt");
const CUSTOM_ENDPOINTS_SOURCE: &str = include_str!("sources/custom-endpoints.mjs.txt");

/// `CODEBOT_DYNAMIC_TOOLS.name`.
const CODEBOT_NAMESPACE: &str = "codebot";

/// `PI_SEARCH_ONLY_CODEBOT_TOOLS`.
const PI_SEARCH_ONLY_CODEBOT_TOOLS: [&str; 3] = ["request_api_key", "suggest_marketplace_app", "show_setting"];

const PI_MCP_ATTENTION: &str = "MCP servers need attention:";

/// `CODEBOT_PI_CUSTOM_ENDPOINTS`.
const CUSTOM_ENDPOINTS_VARIABLE: &str = "CODEBOT_PI_CUSTOM_ENDPOINTS";

/// `DEFAULT_CONTEXT_WINDOW` of `pi-custom-endpoints.ts`.
const DEFAULT_CONTEXT_WINDOW: f64 = 128_000.0;

/// `DEFAULT_OUTPUT_LIMIT` of `opencode-config.ts`.
const DEFAULT_OUTPUT_LIMIT: f64 = 16_384.0;

/// One extension file (`PiMcpExtension`): its path, the variables Pi needs to read it, and the secret values in them.
pub struct PiExtension {
    pub path: PathBuf,
    pub environment: Vec<(String, String)>,
    pub secrets: Vec<String>,
    folder: PathBuf,
    relays: Vec<PiRelay>,
}

impl PiExtension {
    /// `close()`: ends the stdio relays, then removes the folder.
    pub async fn close(&self) -> Result<(), PiFailure> {
        for relay in &self.relays {
            (relay.close)().await;
        }
        remove_folder(&self.folder).await
    }
}

async fn remove_folder(folder: &Path) -> Result<(), PiFailure> {
    match tokio::fs::remove_dir_all(folder).await {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(PiFailure::Other(node_fs_error(&error, "rm", &folder.to_string_lossy())))
        }
        _ => Ok(()),
    }
}

/// `piMcpServerName(kind, name)`: `codebot_` and 8 hex digits of the SHA-256 of `kind:name`.
pub fn pi_mcp_server_name(kind: &str, name: &str) -> String {
    let digest = Sha256::digest(format!("{kind}:{name}").as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("codebot_{}", &hex[..8])
}

/// `piMcpServerKeys(servers)`: the Pi name of each server, to the app's name.
pub fn pi_mcp_server_keys(servers: &[(String, Value)]) -> HashMap<String, String> {
    servers.iter().map(|(name, _)| (pi_mcp_server_name("external", name), name.clone())).collect()
}

/// `piMcpStartFailures(message, keys)`: the servers that Pi says need attention, as `mcpServer/startupStatus/updated`
/// params.
pub fn pi_mcp_start_failures(message: &str, keys: &HashMap<String, String>) -> Vec<Value> {
    static LINE: OnceLock<Regex> = OnceLock::new();
    let line_pattern = LINE.get_or_init(|| {
        Regex::new(r"^\s+(\S+): (?:failed(?:: ([^\n\r\u{2028}\u{2029}]*))?|(needs sign-in))$").expect("attention line")
    });
    if !message.starts_with(PI_MCP_ATTENTION) {
        return Vec::new();
    }
    let mut failures = Vec::new();
    for line in message.split('\n') {
        let Some(caps) = line_pattern.captures(line) else { continue };
        let Some(name) = caps.get(1).and_then(|key| keys.get(key.as_str())) else { continue };
        if caps.get(3).is_some() {
            failures.push(
                json!({ "name": name, "status": "failed", "error": "", "failureReason": "reauthenticationRequired" }),
            );
        } else {
            failures.push(json!({ "name": name, "status": "failed", "error": caps.get(2).map_or("", |m| m.as_str()) }));
        }
    }
    failures
}

/// `mkdir(root, { recursive: true, mode: 0o700 })` then `mkdtemp(join(root, "codebot-pi-"))`.
async fn make_folder(directory: Option<&Path>) -> Result<PathBuf, PiFailure> {
    let root = directory.map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    let mut builder = tokio::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(&root).await.map_err(|error| PiFailure::Other(node_fs_error(&error, "mkdir", &root.to_string_lossy())))?;
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    loop {
        let random = uuid::Uuid::new_v4();
        let suffix: String = random.as_bytes()[..6].iter().map(|byte| LETTERS[*byte as usize % LETTERS.len()] as char).collect();
        let folder = root.join(format!("codebot-pi-{suffix}"));
        let mut builder = tokio::fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        match builder.create(&folder).await {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                let template = root.join("codebot-pi-XXXXXX");
                return Err(PiFailure::Other(node_fs_error(&error, "mkdtemp", &template.to_string_lossy())));
            }
        }
    }
}

/// `writeFile(path, text, { mode: 0o600 })`.
pub async fn write_private(path: &Path, text: &str) -> Result<(), PiFailure> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let failure = |error: std::io::Error| PiFailure::Other(node_fs_error(&error, "open", &path.to_string_lossy()));
    let mut file = options.open(path).await.map_err(failure)?;
    tokio::io::AsyncWriteExt::write_all(&mut file, text.as_bytes()).await.map_err(failure)?;
    tokio::io::AsyncWriteExt::flush(&mut file).await.map_err(failure)
}

struct Values {
    count: usize,
    environment: Vec<(String, String)>,
    secrets: Vec<String>,
}

impl Values {
    /// `values(pairs)`: each value that is not empty goes in `CODEBOT_PI_MCP_VALUE_<n>` and the config names it.
    fn take(&mut self, pairs: &Map<String, Value>) -> Value {
        let mut out = Map::new();
        for (key, value) in pairs {
            let Some(text) = value.as_str() else {
                out.insert(key.clone(), value.clone());
                continue;
            };
            if text.is_empty() {
                out.insert(key.clone(), json!(""));
                continue;
            }
            let variable = format!("CODEBOT_PI_MCP_VALUE_{}", self.count);
            self.count += 1;
            if !is_inherited_profile_value(key, text) {
                self.secrets.push(text.to_string());
            }
            self.environment.push((variable.clone(), text.to_string()));
            out.insert(key.clone(), Value::String(format!("${{{variable}}}")));
        }
        Value::Object(out)
    }
}

/// `{ ...server, <field>: values(server.<field>), exposure: "deferred", description: name }`.
fn deferred(server: &Value, field: &str, values: &mut Values, name: &str) -> Value {
    let mut config = server.as_object().cloned().unwrap_or_default();
    let pairs = config.get(field).and_then(Value::as_object).cloned().unwrap_or_default();
    config.insert(field.into(), values.take(&pairs));
    config.insert("exposure".into(), json!("deferred"));
    config.insert("description".into(), json!(name));
    Value::Object(config)
}

/// The stdio relay of `createPiMcpExtension` (`relay` with `startStdioMcpRelay`).
pub struct RelayOptions<'a> {
    pub relay: &'a dyn PiStdioRelay,
    pub environment: Vec<(String, String)>,
    pub cwd: String,
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).map_or_else(Vec::new, |items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
}

/// `createPiMcpExtension(servers, local, directory, relay)`. `servers` are the `ClaudeMcpServer` configs by name, in
/// order; `local` are the bridge servers of the thread (`[{ name, url, headers: [{ name, value }] }]`).
pub async fn create_mcp_extension(
    servers: &[(String, Value)],
    local: &[Value],
    directory: Option<&Path>,
    relay: Option<RelayOptions<'_>>,
) -> Result<PiExtension, PiFailure> {
    let folder = make_folder(directory).await?;
    let path = folder.join("mcp.mjs");
    let mut values = Values { count: 0, environment: Vec::new(), secrets: Vec::new() };
    let mut relays: Vec<PiRelay> = Vec::new();
    let mut entries = Vec::new();
    for (name, server) in servers {
        let server_name = pi_mcp_server_name("external", name);
        if server.get("type").and_then(Value::as_str) == Some("http") {
            entries.push(json!({ "name": server_name, "config": deferred(server, "headers", &mut values, name) }));
            continue;
        }
        let Some(relay) = relay.as_ref() else {
            entries.push(json!({ "name": server_name, "config": deferred(server, "env", &mut values, name) }));
            continue;
        };
        let mut environment = relay.environment.clone();
        if let Some(own) = server.get("env").and_then(Value::as_object) {
            for (key, value) in own {
                let text = value.as_str().unwrap_or_default().to_string();
                match environment.iter_mut().find(|(existing, _)| existing == key) {
                    Some(entry) => entry.1 = text,
                    None => environment.push((key.clone(), text)),
                }
            }
        }
        let cwd = server.get("cwd").and_then(Value::as_str).map_or_else(|| relay.cwd.clone(), str::to_string);
        let command = server.get("command").and_then(Value::as_str).unwrap_or_default().to_string();
        let started = match relay.relay.start(command, string_list(server.get("args")), environment, cwd).await {
            Ok(started) => started,
            Err(error) => {
                for started in &relays {
                    (started.close)().await;
                }
                return Err(PiFailure::Other(error));
            }
        };
        let mut headers = Map::new();
        headers.insert("Authorization".into(), Value::String(format!("Bearer {}", started.token)));
        entries.push(json!({
            "name": server_name,
            "config": {
                "type": "http",
                "url": started.url,
                "headers": values.take(&headers),
                "exposure": "deferred",
                "description": name,
            },
        }));
        relays.push(started);
    }
    for server in local {
        let bridge_name = server.get("name").and_then(Value::as_str).unwrap_or_default();
        let mut headers = Map::new();
        for header in server.get("headers").and_then(Value::as_array).map_or(&[][..], Vec::as_slice) {
            if let (Some(name), Some(value)) = (header.get("name").and_then(Value::as_str), header.get("value")) {
                headers.insert(name.to_string(), value.clone());
            }
        }
        let mut config = Map::new();
        config.insert("url".into(), server.get("url").cloned().unwrap_or(Value::Null));
        config.insert("headers".into(), values.take(&headers));
        config.insert("exposure".into(), json!("direct"));
        if bridge_name == CODEBOT_NAMESPACE {
            let hidden: Map<String, Value> =
                PI_SEARCH_ONLY_CODEBOT_TOOLS.iter().map(|tool| (tool.to_string(), json!("hidden"))).collect();
            config.insert("toolExposure".into(), Value::Object(hidden));
        }
        entries.push(json!({ "name": pi_mcp_server_name("local", bridge_name), "config": config }));
    }
    let mut environment = values.environment;
    environment.push(("CODEBOT_PI_MCP_SERVERS".into(), serde_json::to_string(&entries).unwrap_or_default()));
    if let Err(error) = write_private(&path, MCP_SOURCE).await {
        for started in &relays {
            (started.close)().await;
        }
        let _ = remove_folder(&folder).await;
        return Err(error);
    }
    Ok(PiExtension { path, environment, secrets: values.secrets, folder, relays })
}

/// `KEY_EXTENSIONS[provider]`: the variable and the source.
fn key_extension(provider: &str) -> Option<(&'static str, &'static str)> {
    match provider {
        "inception" => Some(("CODEBOT_PI_INCEPTION_API_KEY", INCEPTION_SOURCE)),
        "deepseek" => Some(("CODEBOT_PI_DEEPSEEK_API_KEY", DEEPSEEK_SOURCE)),
        "openrouter" => Some(("CODEBOT_PI_OPENROUTER_API_KEY", OPENROUTER_SOURCE)),
        _ => None,
    }
}

/// `createPiKeyExtension(provider, key, directory)`.
pub async fn create_key_extension(provider: &str, key: &str, directory: Option<&Path>) -> Result<PiExtension, PiFailure> {
    let (variable, source) =
        key_extension(provider).ok_or_else(|| PiFailure::Other(format!("Pi has no key extension for {provider}.")))?;
    let folder = make_folder(directory).await?;
    let path = folder.join(format!("{provider}.mjs"));
    if let Err(error) = write_private(&path, source).await {
        let _ = remove_folder(&folder).await;
        return Err(error);
    }
    Ok(PiExtension {
        path,
        environment: vec![(variable.to_string(), key.to_string())],
        secrets: vec![key.to_string()],
        folder,
        relays: Vec::new(),
    })
}

fn host_of(base_url: &str) -> Option<(String, String)> {
    let url = url::Url::parse(base_url).ok()?;
    Some((url.scheme().to_string(), url.host_str().unwrap_or_default().to_string()))
}

/// `isMistralApi(baseUrl)` of `opencode-config.ts`.
pub fn is_mistral_api(base_url: &str) -> bool {
    host_of(base_url).is_some_and(|(scheme, host)| scheme == "https" && (host == "mistral.ai" || host.ends_with(".mistral.ai")))
}

/// `keepsPiCompat(baseUrl)`.
fn keeps_pi_compat(base_url: &str) -> bool {
    let host = host_of(base_url).map(|(_, host)| host).unwrap_or_default();
    host == "api.openai.com"
        || host.ends_with(".openai.azure.com")
        || host.ends_with(".cognitiveservices.azure.com")
        || host.ends_with(".services.ai.azure.com")
        || host == "openrouter.ai"
}

/// A JS number as JSON: an integral value has no fraction.
pub fn js_number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        return json!(value as i64);
    }
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

fn efforts(model: &Value) -> Vec<String> {
    string_list(model.get("reasoningEfforts"))
}

/// `payload(endpoint)` of `pi-custom-endpoints.ts`.
fn endpoint_payload(endpoint: &Value) -> Value {
    let base_url = endpoint.get("baseUrl").and_then(Value::as_str).unwrap_or_default();
    let mut payload = Map::new();
    payload.insert("id".into(), endpoint.get("id").cloned().unwrap_or(Value::Null));
    payload.insert("name".into(), endpoint.get("name").cloned().unwrap_or(Value::Null));
    if is_mistral_api(base_url) {
        static V1: OnceLock<Regex> = OnceLock::new();
        let v1 = V1.get_or_init(|| Regex::new(r"/v1/*$").expect("v1 suffix"));
        payload.insert("api".into(), json!("mistral-conversations"));
        payload.insert("baseUrl".into(), json!(v1.replace(base_url, "")));
    } else {
        payload.insert("api".into(), json!("openai-completions"));
        payload.insert("baseUrl".into(), json!(base_url));
        if !keeps_pi_compat(base_url) {
            payload.insert(
                "compat".into(),
                json!({ "supportsStore": false, "supportsDeveloperRole": false, "supportsLongCacheRetention": false }),
            );
        }
    }
    payload.insert("apiKey".into(), endpoint.get("apiKey").cloned().unwrap_or(Value::Null));
    let mut headers = Map::new();
    for header in endpoint.get("headers").and_then(Value::as_array).map_or(&[][..], Vec::as_slice) {
        if let Some(name) = header.get("name").and_then(Value::as_str) {
            headers.insert(name.to_string(), header.get("value").cloned().unwrap_or(Value::Null));
        }
    }
    payload.insert("headers".into(), Value::Object(headers));
    let models: Vec<Value> = endpoint
        .get("models")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|model| {
            let window = model.get("contextWindow").filter(|value| value.is_number());
            let window_value = window.and_then(Value::as_f64).unwrap_or(DEFAULT_CONTEXT_WINDOW);
            let max_tokens = match model.get("maxOutput").filter(|value| !value.is_null()) {
                Some(limit) => limit.clone(),
                None => js_number(DEFAULT_OUTPUT_LIMIT.min((window_value / 2.0).floor())),
            };
            let mut entry = Map::new();
            entry.insert("id".into(), model.get("id").cloned().unwrap_or(Value::Null));
            entry.insert("name".into(), model.get("name").cloned().unwrap_or(Value::Null));
            entry.insert("contextWindow".into(), window.cloned().unwrap_or_else(|| js_number(DEFAULT_CONTEXT_WINDOW)));
            entry.insert("maxTokens".into(), max_tokens);
            let accepted = efforts(model);
            if !accepted.is_empty() {
                let level = |effort: &str| if accepted.iter().any(|known| known == effort) { json!(effort) } else { Value::Null };
                entry.insert(
                    "thinkingLevelMap".into(),
                    json!({
                        "off": level("none"),
                        "minimal": level("minimal"),
                        "low": level("low"),
                        "medium": level("medium"),
                        "high": level("high"),
                        "xhigh": level("xhigh"),
                        "max": level("max"),
                    }),
                );
            }
            let image = string_list(model.get("inputs")).iter().any(|input| input == "image");
            entry.insert("input".into(), if image { json!(["text", "image"]) } else { json!(["text"]) });
            Value::Object(entry)
        })
        .collect();
    payload.insert("models".into(), Value::Array(models));
    Value::Object(payload)
}

fn usable(endpoints: &[Value]) -> Vec<&Value> {
    endpoints
        .iter()
        .filter(|endpoint| endpoint.get("models").and_then(Value::as_array).is_some_and(|models| !models.is_empty()))
        .collect()
}

/// `piCustomEndpointSecrets(endpoints)`: keys and header values that are not the endpoint's id or name.
pub fn custom_endpoint_secrets(endpoints: &[Value]) -> Vec<String> {
    let mut secrets = Vec::new();
    for endpoint in usable(endpoints) {
        let id = endpoint.get("id").and_then(Value::as_str).unwrap_or_default().to_lowercase();
        let name = endpoint.get("name").and_then(Value::as_str).unwrap_or_default().to_lowercase();
        let mut candidates = vec![endpoint.get("apiKey").and_then(Value::as_str).unwrap_or_default().to_string()];
        for header in endpoint.get("headers").and_then(Value::as_array).map_or(&[][..], Vec::as_slice) {
            candidates.push(header.get("value").and_then(Value::as_str).unwrap_or_default().to_string());
        }
        secrets.extend(candidates.into_iter().filter(|value| {
            let lower = value.to_lowercase();
            !value.is_empty() && lower != id && lower != name
        }));
    }
    secrets
}

/// `createPiCustomEndpointExtension(endpoints, directory)`: `None` when no endpoint has a model.
pub async fn create_custom_endpoint_extension(
    endpoints: &[Value],
    directory: Option<&Path>,
) -> Result<Option<PiExtension>, PiFailure> {
    let usable = usable(endpoints);
    if usable.is_empty() {
        return Ok(None);
    }
    let folder = make_folder(directory).await?;
    let path = folder.join("custom-endpoints.mjs");
    if let Err(error) = write_private(&path, CUSTOM_ENDPOINTS_SOURCE).await {
        let _ = remove_folder(&folder).await;
        return Err(error);
    }
    let payload: Vec<Value> = usable.iter().map(|endpoint| endpoint_payload(endpoint)).collect();
    let owned: Vec<Value> = usable.into_iter().cloned().collect();
    Ok(Some(PiExtension {
        path,
        environment: vec![(CUSTOM_ENDPOINTS_VARIABLE.into(), serde_json::to_string(&payload).unwrap_or_default())],
        secrets: custom_endpoint_secrets(&owned),
        folder,
        relays: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_names_hash_the_kind_and_name() {
        assert_eq!(pi_mcp_server_name("local", "codebot").len(), 16);
        assert_ne!(pi_mcp_server_name("local", "a"), pi_mcp_server_name("external", "a"));
    }

    #[test]
    fn attention_lines_name_known_servers() {
        let keys: HashMap<String, String> = [(pi_mcp_server_name("external", "docs"), "docs".to_string())].into();
        let key = pi_mcp_server_name("external", "docs");
        let message = format!("MCP servers need attention:\n  {key}: failed: boom\n  other: failed\n  {key}: needs sign-in");
        assert_eq!(
            pi_mcp_start_failures(&message, &keys),
            vec![
                json!({ "name": "docs", "status": "failed", "error": "boom" }),
                json!({ "name": "docs", "status": "failed", "error": "", "failureReason": "reauthenticationRequired" }),
            ]
        );
        assert!(pi_mcp_start_failures("other", &keys).is_empty());
    }

    #[test]
    fn endpoint_payloads_follow_the_service() {
        let endpoint = json!({
            "id": "local", "name": "Local", "baseUrl": "https://api.mistral.ai/v1/", "apiKey": "k-123456",
            "headers": [{ "name": "X-Key", "value": "local" }, { "name": "X-Other", "value": "h-998877" }],
            "models": [{ "id": "m", "name": "M", "contextWindow": 10000, "reasoningEfforts": ["none", "high"], "inputs": ["image"] }],
        });
        let payload = endpoint_payload(&endpoint);
        assert_eq!(payload["api"], json!("mistral-conversations"));
        assert_eq!(payload["baseUrl"], json!("https://api.mistral.ai"));
        assert_eq!(payload["models"][0]["maxTokens"], json!(5000));
        assert_eq!(payload["models"][0]["thinkingLevelMap"]["off"], json!("none"));
        assert_eq!(payload["models"][0]["thinkingLevelMap"]["low"], Value::Null);
        assert_eq!(custom_endpoint_secrets(&[endpoint]), vec!["k-123456".to_string(), "h-998877".to_string()]);
        let open = endpoint_payload(&json!({ "baseUrl": "http://127.0.0.1:1/v1", "models": [] }));
        assert_eq!(open["compat"]["supportsStore"], json!(false));
    }
}
