//! `providerDetection` (`IPC_ENDPOINTS.providerDetection`), owner CLIENT. Electron:
//! `src/main/ipc/provider-detection-handlers.ts`.
//!
//! Ported: `get-settings` and `set-settings` (the store `provider-detection-settings-store.ts` and the parser
//! `parseProviderDetectionSettings` of `provider-detection-inputs.ts`), local and remote. Not ported yet:
//! `scan-model-servers`, `scan-agents`, `discover-models` (they need the model server probe and `scanAcpAgents`).
//!
//! One difference: Electron stops at start when the settings file cannot be read (not missing, not bad JSON). Here
//! the settings are read on first use, and such a file makes them read-only, as a file with bad JSON does.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group};
use crate::agent_groups::inputs::{self, LOCAL_SERVER_ID};
use crate::prefs::files::{self, Text};
use codebot_app_services::RemoteRequestInit;
use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::Registry;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

pub const GROUP: Group = Group {
    name: "providerDetection",
    requests: &["provider-detection:get-settings", "provider-detection:set-settings"],
    remote: &["provider-detection:get-settings", "provider-detection:set-settings"],
    events: &[],
    register,
};

/// `PROVIDER_DETECTION_SETTINGS_FILE`.
pub const SETTINGS_FILE: &str = "codebot-provider-detection-v1.json";
/// `PROVIDER_DETECTION_CAPABILITY` and `PROVIDER_DETECTION_ROUTES`.
pub const CAPABILITY: &str = "provider-detection-v1";
pub const ROUTE_SETTINGS: &str = "/v1/admin/provider-detection/settings";
pub const ROUTE_UPDATE_SETTINGS: &str = "/v1/admin/provider-detection/settings/update";

/// `PROVIDER_DETECTION_LIMITS`.
const LIMIT_ENTRIES: usize = 16;
const LIMIT_ENTRY_LENGTH: usize = 2_048;
const LIMIT_HIDDEN: usize = 64;

pub mod text {
    pub const READ_ONLY: &str = "The detection settings were written by a newer version of OpenBot Code, or the file cannot be read. Update OpenBot Code to change them.";
    pub const ENTRY_INVALID: &str =
        "An address must be an http:// or https:// URL with no password, and a folder must be an absolute path.";
    pub const ENTRIES_TOO_MANY: &str = "There are too many addresses or folders.";
    pub const UNSUPPORTED: &str = "This connection cannot find the model servers and agents of the server.";
    pub const INVALID: &str = "Invalid detection settings.";
}

fn register(registry: &mut Registry, context: &Context) {
    for channel in GROUP.requests {
        let context = context.clone();
        registry.register(channel, move |call| {
            let context = context.clone();
            async move { handle(&context, channel, &call.params).await }
        });
    }
}

fn plain(message: impl Into<String>) -> RpcError {
    RpcError::from(crate::agent_groups::Failure::plain(message))
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `String.prototype.trim`.
fn js_trim(text: &str) -> &str {
    codebot_providers::opencode_server::js_trim(text)
}

fn entry_list(value: Option<&Value>, limit: usize) -> bool {
    value.and_then(Value::as_array).is_some_and(|entries| {
        entries.len() <= limit
            && entries.iter().all(|entry| entry.as_str().is_some_and(|text| utf16_len(text) <= LIMIT_ENTRY_LENGTH))
    })
}

/// `isProviderDetectionSettings`.
pub fn is_settings(value: &Value) -> bool {
    value.as_object().is_some_and(|settings| {
        settings.get("enabled").is_some_and(Value::is_boolean)
            && entry_list(settings.get("addresses"), LIMIT_ENTRIES)
            && entry_list(settings.get("folders"), LIMIT_ENTRIES)
            && entry_list(settings.get("hiddenIds"), LIMIT_HIDDEN)
    })
}

/// `copy(settings)`: only the four fields.
fn copy(settings: &Value) -> Value {
    json!({
        "enabled": settings["enabled"],
        "addresses": settings["addresses"],
        "folders": settings["folders"],
        "hiddenIds": settings["hiddenIds"],
    })
}

/// `DEFAULT_PROVIDER_DETECTION_SETTINGS`.
pub fn default_settings() -> Value {
    json!({ "enabled": true, "addresses": [], "folders": [], "hiddenIds": [] })
}

/// `isDetectionFolder`.
pub fn is_detection_folder(value: &str) -> bool {
    if value.contains('\0') {
        return false;
    }
    let bytes = value.as_bytes();
    value.starts_with('/')
        || value.starts_with("~/")
        || value == "~"
        || (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/'))
}

/// `isScanAddress`: `customProviderEndpointKey(value)` (an http or https URL after trimming) with no user or password.
fn is_scan_address(value: &str) -> bool {
    match url::Url::parse(js_trim(value)) {
        Ok(url) => matches!(url.scheme(), "http" | "https") && url.username().is_empty() && url.password().is_none(),
        Err(_) => false,
    }
}

/// `/^(models|agent):/`.
fn is_hidden_id(value: &str) -> bool {
    value.starts_with("models:") || value.starts_with("agent:")
}

fn parse_list(value: Option<&Value>, limit: usize, check: fn(&str) -> bool) -> Result<Vec<String>, String> {
    let Some(list) = value.and_then(Value::as_array) else { return Err("The list is not a list.".to_owned()) };
    let mut entries: Vec<String> = Vec::new();
    for entry in list {
        let Some(entry) = entry.as_str().filter(|text| utf16_len(text) <= LIMIT_ENTRY_LENGTH) else {
            return Err("A list entry is not valid text.".to_owned());
        };
        let trimmed = js_trim(entry);
        if trimmed.is_empty() {
            continue;
        }
        if !check(trimmed) {
            return Err(text::ENTRY_INVALID.to_owned());
        }
        if !entries.iter().any(|known| known == trimmed) {
            entries.push(trimmed.to_owned());
        }
    }
    if entries.len() > limit {
        return Err(text::ENTRIES_TOO_MANY.to_owned());
    }
    Ok(entries)
}

/// `parseProviderDetectionSettings`.
pub fn parse_settings(value: &Value) -> Result<Value, String> {
    let Some(input) = value.as_object() else { return Err(text::INVALID.to_owned()) };
    let Some(enabled) = input.get("enabled").and_then(Value::as_bool) else { return Err(text::INVALID.to_owned()) };
    Ok(json!({
        "enabled": enabled,
        "addresses": parse_list(input.get("addresses"), LIMIT_ENTRIES, is_scan_address)?,
        "folders": parse_list(input.get("folders"), LIMIT_ENTRIES, is_detection_folder)?,
        "hiddenIds": parse_list(input.get("hiddenIds"), LIMIT_HIDDEN, is_hidden_id)?,
    }))
}

/// `decodeDetectionSettings`.
fn decode_settings(value: &Value) -> Result<Value, String> {
    if is_settings(value) { Ok(value.clone()) } else { Err(text::INVALID.to_owned()) }
}

/// The loaded store: the settings, and whether the file may be written.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub settings: Value,
    pub read_only: bool,
}

/// `ProviderDetectionSettingsStore.load()` over the read file.
pub fn load(read: Text) -> Loaded {
    let read_only = || Loaded { settings: default_settings(), read_only: true };
    match read {
        Text::Missing => Loaded { settings: default_settings(), read_only: false },
        Text::Failed(_) => read_only(),
        Text::Read(text) => match files::parse_json(&text) {
            Some(parsed) if parsed.get("version") == Some(&json!(1)) && parsed.get("settings").is_some_and(is_settings) => {
                Loaded { settings: copy(&parsed["settings"]), read_only: false }
            }
            _ => read_only(),
        },
    }
}

struct Store {
    path: PathBuf,
    loaded: Mutex<Loaded>,
    writes: tokio::sync::Mutex<()>,
}

fn store(context: &Context) -> Arc<Store> {
    context.shared(|context| {
        let path = context.user_data.join(SETTINGS_FILE);
        let loaded = load(files::read_text(&path));
        Store { path, loaded: Mutex::new(loaded), writes: tokio::sync::Mutex::new(()) }
    })
}

impl Store {
    fn get(&self) -> Value {
        copy(&self.loaded.lock().unwrap_or_else(PoisonError::into_inner).settings)
    }

    async fn set(&self, settings: Value) -> Result<Value, RpcError> {
        if self.loaded.lock().unwrap_or_else(PoisonError::into_inner).read_only {
            return Err(plain(text::READ_ONLY));
        }
        let _permit = self.writes.lock().await;
        let next = copy(&settings);
        let path = self.path.clone();
        let file = json!({ "version": 1, "settings": next });
        tokio::task::spawn_blocking(move || {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
            }
            files::write_json_atomically(&path, &file).map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| plain(error.to_string()))?
        .map_err(plain)?;
        self.loaded.lock().unwrap_or_else(PoisonError::into_inner).settings = next;
        Ok(self.get())
    }
}

async fn remote(context: &Context, server: &str, route: &str, body: Value) -> Result<Value, RpcError> {
    let servers = context.services.servers();
    if !servers.supports_capability(server, CAPABILITY).await {
        return Err(plain(text::UNSUPPORTED));
    }
    servers.request_decoded(server, route, RemoteRequestInit::post(body), decode_settings).await.map_err(RpcError::from)
}

async fn handle(context: &Context, channel: &str, params: &Value) -> Result<Value, RpcError> {
    match channel {
        "provider-detection:get-settings" => {
            let server = inputs::agent_scope(params).map_err(plain)?;
            if server == LOCAL_SERVER_ID {
                return Ok(store(context).get());
            }
            remote(context, &server, ROUTE_SETTINGS, json!({})).await
        }
        "provider-detection:set-settings" => {
            let (server, next) = inputs::agent_request(params, parse_settings).map_err(plain)?;
            if server == LOCAL_SERVER_ID {
                return store(context).set(next).await;
            }
            remote(context, &server, ROUTE_UPDATE_SETTINGS, next).await
        }
        _ => Err(plain(format!("No handler registered for '{channel}'"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recorded by `crates/providers/tests/ts/record-client-channels.ts`.
    fn cases() -> Value {
        serde_json::from_str(include_str!("../../tests/fixtures/client-channels.cases.json")).unwrap()
    }

    fn outcome(result: Result<Value, String>) -> Value {
        match result {
            Ok(value) => json!({ "ok": value }),
            Err(error) => json!({ "error": error }),
        }
    }

    #[test]
    fn settings_parse_like_ts() {
        let cases = cases();
        let all = cases["detection"].as_array().unwrap();
        assert!(all.len() > 20);
        for case in all {
            let mut expected = case.clone();
            let input = expected.as_object_mut().unwrap().remove("input").unwrap();
            assert_eq!(outcome(parse_settings(&input)), expected, "input {input}");
        }
    }

    #[test]
    fn store_loads_like_ts() {
        for case in cases()["loads"].as_array().unwrap() {
            let read = match case["text"].as_str() {
                None => Text::Missing,
                Some(text) => Text::Read(text.to_owned()),
            };
            let loaded = load(read);
            assert_eq!(loaded.settings, case["settings"], "text {}", case["text"]);
            assert_eq!(loaded.read_only, case["readOnly"] == json!(true), "text {}", case["text"]);
            if let Some(error) = case["setError"].as_str() {
                assert_eq!(error, text::READ_ONLY);
            }
        }
    }

    #[tokio::test]
    async fn store_writes_the_versioned_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(SETTINGS_FILE);
        let store = Store { path: path.clone(), loaded: Mutex::new(load(Text::Missing)), writes: Default::default() };
        let next = json!({ "enabled": false, "addresses": [], "folders": ["/a"], "hiddenIds": [] });
        assert_eq!(store.set(next.clone()).await.unwrap(), next);
        let written: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written, json!({ "version": 1, "settings": next }));
        let read_only = Store { path, loaded: Mutex::new(load(Text::Read("{".into()))), writes: Default::default() };
        assert_eq!(read_only.set(next).await.unwrap_err().message, text::READ_ONLY);
    }
}
