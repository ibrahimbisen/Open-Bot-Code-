//! Line-JSON host: request `{"id":1,"method":"idle.seconds","params":{}}`, reply
//! `{"id":1,"ok":true,"result":...}` or `{"id":1,"ok":false,"error":{"code":"...","message":"..."}}`.
//! Launcher events are pushed as `{"event":"launcher","payload":{"kind":"stdout",...}}`.
//! Secret values are never logged or echoed except in the reply that asked for them.

use crate::launcher::{Launcher, LauncherEvent, LauncherRequest};
use crate::{idle, notify, resource, secrets};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use tokio::sync::mpsc;

#[derive(Debug, Deserialize)]
pub struct Request {
    pub id: Value,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

pub struct HostError {
    pub code: &'static str,
    pub message: String,
}

fn bad(message: impl Into<String>) -> HostError {
    HostError { code: "INVALID_PARAMS", message: message.into() }
}

impl From<secrets::SecretError> for HostError {
    fn from(error: secrets::SecretError) -> Self {
        let code = match error {
            secrets::SecretError::NotFound => "NOT_FOUND",
            secrets::SecretError::Decrypt | secrets::SecretError::UnknownFormat => "DECRYPT_FAILED",
            _ => "SECRET_STORAGE",
        };
        HostError { code, message: error.to_string() }
    }
}

pub struct Host {
    launcher: Launcher,
}

fn str_param<'a>(params: &'a Value, key: &str) -> Result<&'a str, HostError> {
    params.get(key).and_then(Value::as_str).ok_or_else(|| bad(format!("missing string `{key}`")))
}

fn blob_param(params: &Value) -> Result<Vec<u8>, HostError> {
    B64.decode(str_param(params, "blob")?).map_err(|_| bad("`blob` is not base64"))
}

impl Host {
    pub fn new(events: mpsc::Sender<LauncherEvent>) -> Self {
        Self { launcher: Launcher::new(events) }
    }

    pub fn launcher(&self) -> &Launcher {
        &self.launcher
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, HostError> {
        match method {
            "host.ping" => Ok(json!({ "pong": true, "platform": std::env::consts::OS })),

            "secrets.keyFile.encrypt" => {
                let cipher = secrets::KeyFileCipher::in_dir(&PathBuf::from(str_param(&params, "userData")?));
                Ok(json!({ "blob": B64.encode(cipher.encrypt(str_param(&params, "value")?)?) }))
            }
            "secrets.keyFile.decrypt" => {
                let cipher = secrets::KeyFileCipher::in_dir(&PathBuf::from(str_param(&params, "userData")?));
                Ok(json!({ "value": cipher.decrypt(&blob_param(&params)?)? }))
            }
            "secrets.osCrypt.decrypt" => {
                let crypt = os_crypt(&params)?;
                Ok(json!({ "value": crypt.decrypt(&blob_param(&params)?)? }))
            }
            "secrets.osCrypt.encrypt" => {
                let crypt = os_crypt(&params)?;
                Ok(json!({ "blob": B64.encode(crypt.encrypt(str_param(&params, "value")?)) }))
            }
            "secrets.keyring.set" => {
                secrets::KeyringStore::new(str_param(&params, "service")?).set(str_param(&params, "account")?, str_param(&params, "value")?)?;
                Ok(Value::Null)
            }
            "secrets.keyring.get" => {
                let value = secrets::KeyringStore::new(str_param(&params, "service")?).get(str_param(&params, "account")?)?;
                Ok(json!({ "value": value }))
            }
            "secrets.keyring.delete" => {
                let deleted = secrets::KeyringStore::new(str_param(&params, "service")?).delete(str_param(&params, "account")?)?;
                Ok(json!({ "deleted": deleted }))
            }
            "secrets.claudeCredentials.read" => {
                let suffix = params.get("suffix").and_then(Value::as_str).unwrap_or("");
                let text = secrets::claude_credentials_text(suffix, str_param(&params, "account")?)?;
                Ok(json!({ "text": text }))
            }

            "notify.show" => {
                let request: notify::NotificationRequest = serde_json::from_value(params).map_err(|e| bad(e.to_string()))?;
                tokio::task::spawn_blocking(move || notify::show(&request))
                    .await
                    .map_err(|e| HostError { code: "INTERNAL", message: e.to_string() })?
                    .map_err(|e| HostError { code: "NOTIFY_FAILED", message: e.to_string() })?;
                Ok(Value::Null)
            }
            "notify.isSupported" => Ok(json!({ "supported": notify::is_supported() })),
            "notify.settingsUrl" => Ok(json!({ "url": notify::notification_settings_url(str_param(&params, "platform")?) })),

            "idle.seconds" => {
                let seconds = idle::idle_seconds().map_err(|e| HostError { code: "UNAVAILABLE", message: e.to_string() })?;
                Ok(json!({ "seconds": seconds }))
            }
            "idle.state" => {
                let threshold = params.get("thresholdSeconds").and_then(Value::as_u64).ok_or_else(|| bad("missing `thresholdSeconds`"))?;
                let seconds = idle::idle_seconds().map_err(|e| HostError { code: "UNAVAILABLE", message: e.to_string() })?;
                Ok(json!({ "state": idle::idle_state(threshold, seconds), "seconds": seconds }))
            }

            "launcher.request" => {
                let request: LauncherRequest = serde_json::from_value(params).map_err(|e| bad(e.to_string()))?;
                self.launcher.handle(request).await;
                Ok(Value::Null)
            }

            "resource.system" => Ok(serde_json::to_value(resource::system_memory()).expect("serialize")),
            "resource.processes" => {
                let processes = tokio::task::spawn_blocking(resource::list_processes)
                    .await
                    .map_err(|e| HostError { code: "INTERNAL", message: e.to_string() })?;
                Ok(json!({ "processes": processes }))
            }
            "resource.parsePs" => Ok(json!({ "processes": resource::parse_ps_output(str_param(&params, "text")?) })),
            "resource.providerTrees" => {
                let processes: Vec<resource::OsProcess> =
                    serde_json::from_value(params.get("processes").cloned().unwrap_or_default()).map_err(|e| bad(e.to_string()))?;
                let excluded: HashSet<u32> = serde_json::from_value(params.get("excludedPids").cloned().unwrap_or(json!([]))).map_err(|e| bad(e.to_string()))?;
                let registry: HashMap<u32, String> = params
                    .get("registry")
                    .and_then(Value::as_object)
                    .map(|map| map.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?.to_string()))).collect())
                    .unwrap_or_default();
                let previous: Option<HashMap<u32, f64>> = params
                    .get("previousCpuSeconds")
                    .and_then(Value::as_object)
                    .map(|map| map.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v.as_f64()?))).collect());
                let result = resource::provider_trees(&resource::ProviderTreeInput {
                    processes: &processes,
                    root_pid: params.get("rootPid").and_then(Value::as_u64).ok_or_else(|| bad("missing `rootPid`"))? as u32,
                    excluded_pids: &excluded,
                    registry: &registry,
                    previous_cpu_seconds: previous.as_ref(),
                    elapsed_seconds: params.get("elapsedSeconds").and_then(Value::as_f64).unwrap_or(0.0),
                });
                let cpu: serde_json::Map<String, Value> = result.cpu_seconds.iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
                Ok(json!({ "usage": result.usage, "cpuSeconds": cpu }))
            }
            "resource.deviceClass" => Ok(resource::device_class(
                params.get("totalMemoryBytes").and_then(Value::as_u64).ok_or_else(|| bad("missing `totalMemoryBytes`"))?,
                params.get("cpuCount").and_then(Value::as_u64).ok_or_else(|| bad("missing `cpuCount`"))? as usize,
                str_param(&params, "arch")?,
                params.get("server").and_then(Value::as_bool).unwrap_or(false),
            )),

            other => Err(HostError { code: "METHOD_NOT_FOUND", message: format!("unknown method {other}") }),
        }
    }

    pub async fn respond(&self, request: Request) -> Value {
        match self.call(&request.method, request.params).await {
            Ok(result) => json!({ "id": request.id, "ok": true, "result": result }),
            Err(error) => json!({ "id": request.id, "ok": false, "error": { "code": error.code, "message": error.message } }),
        }
    }
}

fn os_crypt(params: &Value) -> Result<secrets::OsCrypt, HostError> {
    match str_param(params, "scheme")? {
        "macos" => Ok(secrets::OsCrypt::macos_from_password(str_param(params, "password")?)),
        "linux" => Ok(secrets::OsCrypt::linux_from_password(str_param(params, "password")?)),
        "linux-v10" => Ok(secrets::OsCrypt::linux_v10()),
        "windows" => {
            let key = B64.decode(str_param(params, "masterKey")?).map_err(|_| bad("`masterKey` is not base64"))?;
            let key = <[u8; 32]>::try_from(key.as_slice()).map_err(|_| bad("`masterKey` must be 32 bytes"))?;
            Ok(secrets::OsCrypt::windows_from_master_key(key))
        }
        other => Err(bad(format!("unknown scheme {other}"))),
    }
}
