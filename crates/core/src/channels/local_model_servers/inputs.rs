//! The input parsers of `src/main/ipc/local-model-servers-inputs.ts`.
use super::contract::{LIMIT_HOST, LIMIT_NAME, is_gpu_status_url, trimmed};
use codebot_provider_admin::custom::{is_provider_id, parse_api_key, parse_base_url, require_string, same_origin};
use codebot_provider_admin::texts::text;
use serde_json::{Map, Value, json};

/// The parsed `test` input (`LocalModelServerTestInput`).
#[derive(Debug, Clone, PartialEq)]
pub struct TestInput {
    pub name: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub gpu_status_url: Option<String>,
    pub gpu_status_uses_key: bool,
    pub saved_provider_id: Option<String>,
}

impl TestInput {
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "name": self.name,
            "baseUrl": self.base_url,
            "apiKey": self.api_key,
            "gpuStatusUrl": self.gpu_status_url,
            "gpuStatusUsesKey": self.gpu_status_uses_key,
        });
        if let Some(id) = &self.saved_provider_id {
            value["savedProviderId"] = json!(id);
        }
        value
    }
}

fn object<'a>(input: &'a Value, message: &str) -> Result<&'a Map<String, Value>, String> {
    input.as_object().ok_or_else(|| message.to_owned())
}

/// `parseGpuStatusUrl(value)`.
fn parse_gpu_status_url(value: Option<&Value>) -> Result<Option<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(url)) => {
            let url = trimmed(url);
            if url.is_empty() {
                return Ok(None);
            }
            if !is_gpu_status_url(url) {
                return Err(text("error.localServer.gpuUrlInvalid"));
            }
            Ok(Some(url.to_owned()))
        }
        Some(_) => Err(text("error.localServer.gpuUrlInvalid")),
    }
}

/// `parseSavedId(value)`.
fn parse_saved_id(value: Option<&Value>) -> Result<String, String> {
    match value {
        Some(value @ Value::String(id)) if is_provider_id(value) => Ok(id.clone()),
        _ => Err(text("error.provider.idInvalid")),
    }
}

/// `parseLocalModelServerSettings(input)`.
fn parse_settings(input: Option<&Value>) -> Result<Value, String> {
    const INVALID: &str = "Invalid local server settings.";
    let input = input.and_then(Value::as_object).ok_or_else(|| INVALID.to_owned())?;
    let gpu_status_url = parse_gpu_status_url(input.get("gpuStatusUrl"))?;
    if input.get("monitored").is_some_and(|value| !value.is_boolean()) {
        return Err(INVALID.to_owned());
    }
    if input.get("gpuStatusUsesKey").is_some_and(|value| !value.is_boolean()) {
        return Err(INVALID.to_owned());
    }
    let mut settings = Map::new();
    if let Some(monitored) = input.get("monitored") {
        settings.insert("monitored".to_owned(), monitored.clone());
    }
    if let Some(url) = &gpu_status_url {
        settings.insert("gpuStatusUrl".to_owned(), json!(url));
        if input.get("gpuStatusUsesKey") == Some(&Value::Bool(true)) {
            settings.insert("gpuStatusUsesKey".to_owned(), json!(true));
        }
    }
    Ok(Value::Object(settings))
}

/// `parseSaveLocalModelServerSettings(input)`: the id and the settings.
pub fn parse_save(input: &Value) -> Result<(String, Value), String> {
    let input = object(input, "Invalid local server settings.")?;
    let id = parse_saved_id(input.get("id"))?;
    Ok((id, parse_settings(input.get("settings"))?))
}

/// `parseLocalModelServerTest(input)`.
pub fn parse_test(input: &Value) -> Result<TestInput, String> {
    let input = object(input, "Invalid local server.")?;
    let base_url = parse_base_url(input.get("baseUrl")).map_err(|failure| failure.message)?;
    let gpu_status_url = parse_gpu_status_url(input.get("gpuStatusUrl"))?;
    let gpu_status_uses_key = input.get("gpuStatusUsesKey") == Some(&Value::Bool(true)) && gpu_status_url.is_some();
    if gpu_status_uses_key && gpu_status_url.as_deref().is_some_and(|gpu| !same_origin(gpu, &base_url)) {
        return Err(text("error.localServer.gpuKeyOtherOrigin"));
    }
    let saved_provider_id = match input.get("savedProviderId") {
        None => None,
        Some(value) if is_provider_id(value) => value.as_str().map(str::to_owned),
        Some(_) => return Err(text("error.provider.idInvalid")),
    };
    let name = match input.get("name") {
        None => String::new(),
        Some(name) => trimmed(&require_string(Some(name), "Name", LIMIT_NAME).map_err(|failure| failure.message)?).to_owned(),
    };
    Ok(TestInput {
        name,
        base_url,
        api_key: parse_api_key(input.get("apiKey")).map_err(|failure| failure.message)?,
        gpu_status_url,
        gpu_status_uses_key,
        saved_provider_id,
    })
}

/// `parseLocalModelServerScan(input)`: the host.
pub fn parse_scan(input: &Value) -> Result<String, String> {
    let input = object(input, "Invalid host.")?;
    let host = require_string(input.get("host"), "Host", LIMIT_HOST).map_err(|failure| failure.message)?;
    Ok(trimmed(&host).to_owned())
}

/// `parseLocalModelServerRefresh(input)`: the id, `None` for every server.
pub fn parse_refresh(input: &Value) -> Result<Option<String>, String> {
    let input = object(input, "Invalid refresh request.")?;
    if input.get("id") == Some(&Value::Null) {
        return Ok(None);
    }
    parse_saved_id(input.get("id")).map(Some)
}

/// The watch modes (`LOCAL_MODEL_SERVER_WATCH_MODES`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchMode {
    Visible,
    Hidden,
    Off,
}

/// `parseLocalModelServerWatch(input)`: the watch id and the mode.
pub fn parse_watch(input: &Value) -> Result<(String, WatchMode), String> {
    const INVALID: &str = "Invalid watch request.";
    let object = input.as_object().ok_or_else(|| INVALID.to_owned())?;
    let mode = match object.get("mode").and_then(Value::as_str) {
        Some("visible") => WatchMode::Visible,
        Some("hidden") => WatchMode::Hidden,
        Some("off") => WatchMode::Off,
        _ => return Err(INVALID.to_owned()),
    };
    let watch_id = require_string(object.get("watchId"), "Watch id", 80).map_err(|failure| failure.message)?;
    Ok((watch_id, mode))
}
