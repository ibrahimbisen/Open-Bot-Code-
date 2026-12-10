//! Transfers with a joined server (`src/main/ipc/instance-transfer-handlers.ts`): the summary, the export, the
//! stage, the apply and the discard on another server, and `copy` of agents from one server to another. Every
//! server that is not this computer needs the `instance-transfer-v1` capability first. This port uses the one-request
//! routes (the files are at most 100 MB); the parts routes (`instance-transfer-chunks-v1`) need a hash crate that is
//! not in the shared lock yet, so a server is always used by the v1 routes (it accepts them as well).
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use codebot_app_catalog::agent_text::{source_text, text};
use codebot_app_catalog::error::{ChannelError, Outcome};
use codebot_app_services::servers::{LOCAL_SERVER_ID, RemoteRequestInit};
use serde_json::{Value, json};
use tokio::sync::OnceCell;

use crate::handlers::InstanceTransferChannels;
use crate::service::{LOCAL_OWNER, archive_limits, service_error};

pub const INSTANCE_TRANSFER_CAPABILITY: &str = "instance-transfer-v1";
pub const INSTANCE_TRANSFER_FULL_COPY_CAPABILITY: &str = "instance-transfer-full-copy-v1";
/// `INSTANCE_TRANSFER_REMOTE_BYTES`.
pub const REMOTE_BYTES: u64 = 100 * 1024 * 1024;
/// `AGENT_IMPORT_UPLOAD_TIMEOUT_MS`.
const UPLOAD_TIMEOUT_MS: u64 = 10 * 60_000 + 30_000;
/// `AGENT_IMPORT_LIMITS.warnings`.
const WARNINGS: usize = 200;

pub mod routes {
    pub const SUMMARY: &str = "/v1/instance-transfer/summary";
    pub const APPLY: &str = "/v1/instance-transfer/apply";
    pub const FULL_COPY_APPLY: &str = "/v1/instance-transfer-full-copy/apply";
    pub const DISCARD: &str = "/v1/instance-transfer/discard";
    pub const AGENTS: &str = "/v1/agents";
}

fn unsupported() -> ChannelError {
    ChannelError::plain(text("error.team.instanceTransferUnsupported"))
}

fn is_record_with(value: &Value, list: &str) -> Result<Value, String> {
    if value.is_object() && value[list].is_array() {
        Ok(value.clone())
    } else {
        Err("Invalid transfer answer.".to_owned())
    }
}

fn decode_summary(value: &Value) -> Result<Value, String> {
    is_record_with(value, "agents")
}

fn decode_preview(value: &Value) -> Result<Value, String> {
    if value["token"].is_string() { is_record_with(value, "agents") } else { Err("Invalid transfer preview.".to_owned()) }
}

fn decode_result(value: &Value) -> Result<Value, String> {
    let record = is_record_with(value, "agents")?;
    if record["agents"].as_array().into_iter().flatten().all(|agent| agent["agentId"].is_string() && agent["name"].is_string()) {
        Ok(record)
    } else {
        Err("Invalid transferred agent.".to_owned())
    }
}

fn decode_agents(value: &Value) -> Result<Value, String> {
    if value.is_array() { Ok(value.clone()) } else { Err("Invalid agents.".to_owned()) }
}

/// `resolveRemoteInstanceTransferResult(result, agents)`: the agents of the host that the transfer made.
pub fn resolve_remote_result(mut result: Value, host_agents: &Value) -> Value {
    let ids: Vec<&str> = result["agents"].as_array().into_iter().flatten().filter_map(|agent| agent["agentId"].as_str()).collect();
    let found: Vec<Value> =
        host_agents.as_array().into_iter().flatten().filter(|agent| agent["id"].as_str().is_some_and(|id| ids.contains(&id))).cloned().collect();
    result["agents"] = json!(found);
    result
}

fn remote_json(value: Value) -> Value {
    value
}

impl InstanceTransferChannels {
    /// `requireRemote(serverId)`.
    pub(crate) async fn require_remote(&self, server_id: &str) -> Outcome<()> {
        if self.services().servers().supports_capability(server_id, INSTANCE_TRANSFER_CAPABILITY).await {
            Ok(())
        } else {
            Err(unsupported())
        }
    }

    pub(crate) async fn summary_remote(&self, server_id: &str) -> Outcome<Value> {
        self.require_remote(server_id).await?;
        let init = RemoteRequestInit::post(json!({}));
        let answer = self.services().servers().request_decoded(server_id, routes::SUMMARY, init, decode_summary).await;
        answer.map_err(service_error)
    }

    /// `exportRemote(input, serverId)`: the host's file as one answer, saved where the dialog says.
    pub(crate) async fn export_remote(&self, input: &Value, server_id: &str) -> Outcome<Value> {
        self.require_remote(server_id).await?;
        let Some(path) = self.choose_destination().await? else {
            return Ok(json!({ "saved": false, "fileName": null, "warnings": [] }));
        };
        let v1 = json!({ "agentIds": input["agentIds"], "includeFiles": input["includeFiles"], "includeSettings": input["includeSettings"] });
        let bytes = self.services().servers().download_instance_transfer(server_id, v1).await.map_err(service_error)?;
        write_atomically(&path, bytes).await?;
        self.remember_export(&path);
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(json!({ "saved": true, "fileName": name, "warnings": [] }))
    }

    /// `stageRemote(serverId)`.
    pub(crate) async fn stage_remote(&self, server_id: &str) -> Outcome<Value> {
        self.require_remote(server_id).await?;
        let Some(path) = self.choose_file().await? else { return Ok(Value::Null) };
        self.stage_remote_file(server_id, &path).await
    }

    /// `stageRemoteFile(serverId, path)`: a file of 0 bytes or over 100 MB never goes out.
    pub(crate) async fn stage_remote_file(&self, server_id: &str, path: &Path) -> Outcome<Value> {
        let info = std::fs::metadata(path).map_err(|error| ChannelError::plain(error.to_string()))?;
        if !info.is_file() || info.len() == 0 {
            return Err(ChannelError::plain(text("error.import.chooseZip")));
        }
        if info.len() > REMOTE_BYTES {
            return Err(ChannelError::plain(text("error.import.transferRemoteTooLarge")));
        }
        let read = path.to_owned();
        let bytes = tokio::task::spawn_blocking(move || std::fs::read(read))
            .await
            .map_err(|error| ChannelError::plain(error.to_string()))?
            .map_err(|error| ChannelError::plain(error.to_string()))?;
        let servers = self.services().servers();
        let preview = servers.stage_instance_transfer(server_id, bytes).await.map_err(service_error)?;
        decode_preview(&preview).map_err(ChannelError::plain)
    }

    /// `applyRemote(input, serverId)`: the full-copy route also carries the server preferences.
    pub(crate) async fn apply_remote(&self, input: &Value, server_id: &str, timezone: &str) -> Outcome<Value> {
        self.require_remote(server_id).await?;
        let servers = self.services().servers();
        let full = servers.supports_capability(server_id, INSTANCE_TRANSFER_FULL_COPY_CAPABILITY).await;
        let (token, keys, settings) = (&input["token"], &input["keys"], &input["includeSettings"]);
        let (route, body) = if full {
            (
                routes::FULL_COPY_APPLY,
                json!({ "token": token, "keys": keys, "includeSettings": settings,
                    "includeServerPreferences": input["includeServerPreferences"] == Value::Bool(true), "timezone": timezone }),
            )
        } else {
            (routes::APPLY, json!({ "token": token, "keys": keys, "includeSettings": settings, "timezone": timezone }))
        };
        let init = RemoteRequestInit { timeout_ms: Some(UPLOAD_TIMEOUT_MS), ..RemoteRequestInit::post(body) };
        let result = servers.request_decoded(server_id, route, init, decode_result).await.map_err(service_error)?;
        let agents = servers.request_decoded(server_id, routes::AGENTS, RemoteRequestInit::default(), decode_agents).await.map_err(service_error)?;
        Ok(remote_json(resolve_remote_result(result, &agents)))
    }

    pub(crate) async fn discard_remote(&self, server_id: &str, token: &str) -> Outcome<Value> {
        self.require_remote(server_id).await?;
        let init = RemoteRequestInit::post(json!({ "token": token }));
        self.services().servers().request_decoded(server_id, routes::DISCARD, init, |_| Ok(Value::Null)).await.map_err(service_error)?;
        Ok(Value::Null)
    }

    /// `exportTo(serverId, agentIds, path)`: the warnings of the export.
    async fn export_to(&self, server_id: &str, agent_ids: &Value, path: &Path) -> Outcome<Vec<String>> {
        let input = json!({ "agentIds": agent_ids, "includeFiles": true, "includeSettings": true });
        if server_id == LOCAL_SERVER_ID {
            let prepared = self.service.prepare_export(&input, &archive_limits()).await?;
            let written = prepared.write(path).await?;
            return Ok(written["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect());
        }
        self.require_remote(server_id).await?;
        let bytes = self.services().servers().download_instance_transfer(server_id, input).await.map_err(service_error)?;
        std::fs::write(path, bytes).map_err(|error| ChannelError::plain(error.to_string()))?;
        Ok(Vec::new())
    }

    /// `copy({ fromServerId, agentIds }, serverId)`: export from one server, keep only what a copy needs of the
    /// settings, stage and apply on the other. The files are in a folder of their own that is always removed.
    async fn copy_once(&self, from_server_id: &str, agent_ids: &Value, server_id: &str) -> Outcome<Value> {
        if from_server_id == server_id {
            return Err(ChannelError::plain("Invalid copy request: the servers are the same."));
        }
        let directory = std::env::temp_dir().join(format!("codebot-copy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).map_err(|error| ChannelError::plain(error.to_string()))?;
        let result = self.copy_in(from_server_id, agent_ids, server_id, &directory.join("agents.zip")).await;
        let _ = std::fs::remove_dir_all(&directory);
        result
    }

    async fn copy_in(&self, from_server_id: &str, agent_ids: &Value, server_id: &str, path: &PathBuf) -> Outcome<Value> {
        let shared_skills = source_text("error.import.transferSharedSkillsSkipped", &[]);
        let export_warnings: Vec<String> =
            self.export_to(from_server_id, agent_ids, path).await?.into_iter().filter(|warning| *warning != shared_skills).collect();
        self.service.keep_copied_settings(path).await?;
        let preview = if server_id == LOCAL_SERVER_ID {
            self.service.stage(path, LOCAL_OWNER, false, archive_limits()).await?
        } else {
            self.require_remote(server_id).await?;
            self.stage_remote_file(server_id, path).await?
        };
        let keys: Vec<Value> = preview["agents"].as_array().into_iter().flatten().map(|agent| agent["key"].clone()).collect();
        let input = json!({ "token": preview["token"], "keys": keys, "includeSettings": true });
        let mut result = if server_id == LOCAL_SERVER_ID {
            self.service.apply(&input, LOCAL_OWNER, None).await?
        } else {
            let zone = codebot_app_catalog::import::service::system_timezone();
            self.apply_remote(&input, server_id, &zone).await?
        };
        let mut warnings: Vec<String> = Vec::new();
        let preview_warnings = preview["warnings"].as_array().cloned().unwrap_or_default();
        let result_warnings = result["warnings"].as_array().cloned().unwrap_or_default();
        for warning in export_warnings.into_iter().chain(preview_warnings.iter().chain(&result_warnings).filter_map(Value::as_str).map(str::to_owned)) {
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
        warnings.truncate(WARNINGS);
        result["warnings"] = json!(warnings);
        Ok(result)
    }

    /// `copyOnce`: a second copy of the same agents to the same server while one runs gets the answer of the
    /// first, so the agents are not made twice.
    pub(crate) async fn copy_agents(&self, from_server_id: &str, agent_ids: &Value, server_id: &str) -> Outcome<Value> {
        let mut ids: Vec<String> = agent_ids.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        ids.sort();
        let key = json!([server_id, from_server_id, ids]).to_string();
        let cell = {
            let mut running = self.running_copies.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(running.entry(key.clone()).or_insert_with(|| Arc::new(OnceCell::new())))
        };
        let result = cell.get_or_init(|| self.copy_once(from_server_id, agent_ids, server_id)).await.clone();
        let mut running = self.running_copies.lock().unwrap_or_else(PoisonError::into_inner);
        if running.get(&key).is_some_and(|current| Arc::ptr_eq(current, &cell)) {
            running.remove(&key);
        }
        result
    }
}

pub(crate) type RunningCopies = Mutex<std::collections::HashMap<String, Arc<OnceCell<Outcome<Value>>>>>;

/// `writeFile(path.part)` then `rename`: a failed write leaves no half file.
async fn write_atomically(path: &Path, bytes: Vec<u8>) -> Outcome<()> {
    let target = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let part = PathBuf::from(format!("{}.part", target.display()));
        let result = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, &target));
        if result.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        result
    })
    .await
    .map_err(|error| ChannelError::plain(error.to_string()))?
    .map_err(|error| ChannelError::plain(error.to_string()))
}
