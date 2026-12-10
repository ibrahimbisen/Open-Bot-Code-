//! Replays `tests/fixtures/servers_files.json` (recorded by `tests/ts/record-srv1-files.ts` from Electron's
//! `RemoteServerManager`) through the Rust [`RemoteServers`] impl: the attachment cache (uploads kept, downloads
//! cached, forgotten, stopped), the shared and workspace file downloads, the agent import and instance transfer
//! helpers, and `setAgentNotificationLevel` (remote, and local with the level store). Each step compares the result
//! or error (text and reference), the requests that reached the fake host (method, path, JSON body or byte count and
//! SHA-256, CodeBot and authorization headers), the manager's `changed` events, the last `attachmentDownload` progress
//! event, the local level file and the saved picture files (agent avatars, channel images; the server logo).
//!
//! To record again, from the repository root: `TZ=UTC $OBC/tools/heavy.sh bun --preload
//! ./crates/servers/tests/ts/srv1b-electron-stub.ts crates/servers/tests/ts/record-srv1-files.ts`.
use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use codebot_app_services::{AppServices, CentralAuth, HostService, RemoteServers, ServiceError};
use codebot_servers::error::{Failure, Outcome};
use codebot_servers::invite::{InviteOptions, InvitePayload, create_invite_url};
use codebot_servers::levels::AgentNotificationLevelStore;
use codebot_servers::manager::{ManagerConfig, RemoteServerManager};
use codebot_servers::rpc;
use codebot_servers::store::TokenCipher;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Map, Value, json};
use sha2::Digest;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// As in the recorder.
const EVENTS_DELAY_MS: u64 = 100;
const SETTLE_MS: u64 = 160;
const HOLD_MS: u64 = 1500;
const STOP_AFTER_MS: u64 = 150;

fn fixture() -> Value {
    let text =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/servers_files.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap()).collect()
}

fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The fake host: the recorded routes, the signing identity, and the requests it saw.
struct FakeHost {
    routes: Map<String, Value>,
    overrides: Mutex<Map<String, Value>>,
    requests: Mutex<Vec<Value>>,
    key: Ed25519KeyPair,
    public_key_pem: String,
    server_id: String,
    fingerprint: String,
    logo_version: Value,
}

/// As the recorder's `bodyRecord`: JSON bodies as JSON, other bodies as their size and SHA-256.
fn body_record(content_type: Option<&str>, body: &[u8]) -> Value {
    if body.is_empty() {
        return Value::Null;
    }
    if content_type.is_some_and(|value| value.contains("json")) {
        return serde_json::from_slice(body).unwrap_or(Value::Null);
    }
    let digest = sha2::Sha256::digest(body);
    let sha256: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    json!({ "size": body.len(), "sha256": sha256 })
}

async fn serve(State(host): State<Arc<FakeHost>>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let path = uri.path().to_string();
    let search = uri.query().map(|query| format!("?{query}")).unwrap_or_default();
    let mut recorded = Map::new();
    let mut names: Vec<String> = headers
        .keys()
        .map(|name| name.as_str().to_ascii_lowercase())
        .filter(|name| name == "authorization" || name == "content-type" || name.starts_with("codebot-"))
        .collect();
    names.sort();
    names.dedup();
    for name in names {
        let value =
            headers.get_all(name.as_str()).iter().filter_map(|value| value.to_str().ok()).collect::<Vec<_>>().join(", ");
        recorded.insert(name, json!(value));
    }
    let query = if path == "/v1/identity" { "?challenge={challenge}".to_string() } else { search.clone() };
    let content_type = headers.get("content-type").and_then(|value| value.to_str().ok());
    host.requests.lock().unwrap().push(json!({
        "method": method.as_str(),
        "path": format!("{path}{query}"),
        "body": body_record(content_type, &body),
        "headers": Value::Object(recorded),
    }));
    if path == "/v1/identity" {
        let challenge = uri
            .query()
            .and_then(|query| url::form_urlencoded::parse(query.as_bytes()).find(|(key, _)| key == "challenge"))
            .map(|(_, value)| value.into_owned())
            .unwrap_or_default();
        let signature = host.key.sign(challenge.as_bytes());
        return axum::Json(json!({
            "serverId": host.server_id,
            "publicKey": host.public_key_pem,
            "serverName": "Fake Host",
            "fingerprint": host.fingerprint,
            "enabledOnLaunch": true,
            "challenge": challenge,
            "signature": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signature.as_ref()),
            "logoVersion": host.logo_version,
        }))
        .into_response();
    }
    if path == "/v1/events" {
        tokio::time::sleep(std::time::Duration::from_millis(EVENTS_DELAY_MS)).await;
    }
    let key = format!("{} {path}{search}", method.as_str());
    let route = host.overrides.lock().unwrap().get(&key).cloned().or_else(|| host.routes.get(&key).cloned());
    let Some(route) = route else {
        return (StatusCode::NOT_FOUND, axum::Json(json!({ "error": "Not found." }))).into_response();
    };
    let status = StatusCode::from_u16(route["status"].as_u64().unwrap() as u16).unwrap();
    if status == StatusCode::NO_CONTENT {
        return status.into_response();
    }
    let raw = match (route["raw"].as_str(), route["rawBase64"].as_str()) {
        (Some(raw), _) => Bytes::from(raw.as_bytes().to_vec()),
        (None, Some(encoded)) => Bytes::from(base64::engine::general_purpose::STANDARD.decode(encoded).unwrap()),
        (None, None) => return (status, axum::Json(route["body"].clone())).into_response(),
    };
    let body = if route["hold"] == true {
        let first = futures_util::stream::once(async move { Ok::<_, std::io::Error>(raw) });
        let end = futures_util::stream::once(async {
            tokio::time::sleep(std::time::Duration::from_millis(HOLD_MS)).await;
            Ok::<_, std::io::Error>(Bytes::new())
        });
        Body::from_stream(futures_util::StreamExt::chain(first, end))
    } else {
        Body::from(raw)
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    for (name, value) in route["headers"].as_object().into_iter().flatten() {
        response.headers_mut().insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value.as_str().unwrap()).unwrap(),
        );
    }
    response
}

struct SealedCipher;

impl TokenCipher for SealedCipher {
    fn encrypt(&self, value: &str) -> Outcome<Vec<u8>> {
        Ok(format!("sealed:{value}").into_bytes())
    }

    fn decrypt(&self, value: &[u8]) -> Outcome<String> {
        let text = String::from_utf8(value.to_vec()).map_err(|error| Failure::plain(error.to_string()))?;
        Ok(text.strip_prefix("sealed:").unwrap_or(&text).to_string())
    }
}

struct FakeAccount;

#[async_trait]
impl CentralAuth for FakeAccount {
    async fn get_signed_in_user(&self) -> Result<Value, ServiceError> {
        Ok(json!({ "id": "u-1", "email": " Olive@Example.COM " }))
    }

    async fn create_team_auth_ticket(&self, server_id: &str) -> Result<String, ServiceError> {
        Ok(format!("ticket-{server_id}"))
    }
}

struct FakeHostService {
    status: Value,
}

#[async_trait]
impl HostService for FakeHostService {
    async fn get_status(&self) -> Result<Value, ServiceError> {
        Ok(self.status.clone())
    }
}

fn replace_all(value: &Value, api: &str, scratch: &str) -> Value {
    let text = serde_json::to_string(value).unwrap().replace(api, "{api}").replace(scratch, "{scratch}");
    serde_json::from_str(&text).unwrap()
}

fn service_outcome(result: Result<Value, ServiceError>) -> Value {
    match result {
        Ok(value) => json!({ "result": value }),
        Err(error) => json!({ "error": { "message": error.message, "reference": error.reference } }),
    }
}

fn file_value(result: Result<(Vec<u8>, String), ServiceError>) -> Result<Value, ServiceError> {
    result.map(|(bytes, name)| json!({ "bytes": base64(&bytes), "name": name }))
}

fn bytes_value(result: Result<Vec<u8>, ServiceError>) -> Result<Value, ServiceError> {
    result.map(|bytes| Value::String(base64(&bytes)))
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn max_bytes(value: &Value) -> Option<u64> {
    value.as_u64()
}

/// The recorder's `call`, through the shared service as the other groups call it.
async fn call(manager: &RemoteServerManager, scratch: &Path, op: &str, args: &[Value]) -> Result<Value, ServiceError> {
    let service: &dyn RemoteServers = manager;
    let arg = |index: usize| args.get(index).cloned().unwrap_or(Value::Null);
    match op {
        "uploadAttachment" => {
            let bytes = text(&args[2]).as_bytes().to_vec();
            service.upload_attachment(text(&args[0]), text(&args[1]), bytes, text(&args[3]), None).await
        }
        "downloadAttachment" => service.download_attachment(text(&args[0]), text(&args[1]), arg(2)).await,
        "downloadThenStop" => {
            let options = json!({ "size": args[2] });
            let download = service.download_attachment(text(&args[0]), text(&args[1]), options);
            let stop = async {
                tokio::time::sleep(std::time::Duration::from_millis(STOP_AFTER_MS)).await;
                service.stop_attachment_download(text(&args[0]), text(&args[1])).await;
            };
            let (result, ()) = tokio::join!(download, stop);
            result
        }
        "downloadAttachmentPreview" => service.download_attachment_preview(text(&args[0]), text(&args[1])).await,
        "downloadAgentAvatar" => {
            service.download_agent_avatar(text(&args[0]), text(&args[1]), arg(2).as_str()).await
        }
        "downloadChannelImage" => {
            service.download_channel_image(text(&args[0]), text(&args[1]), args[2].as_str()).await
        }
        "downloadServerLogo" => service.download_server_logo(text(&args[0]), text(&args[1])).await,
        "forgetSavedPictures" => {
            service.forget_saved_pictures().await;
            Ok(Value::Null)
        }
        "forgetCachedAttachments" => {
            service.forget_cached_attachments(text(&args[0])).await;
            Ok(Value::Null)
        }
        "downloadSharedFile" => {
            file_value(service.download_shared_file(text(&args[0]), text(&args[1]), max_bytes(&arg(2))).await)
        }
        "downloadWorkspaceFile" => file_value(
            service
                .download_workspace_file(
                    text(&args[0]),
                    text(&args[1]),
                    text(&args[2]),
                    max_bytes(&arg(3)),
                    arg(4).as_bool().unwrap_or(false),
                )
                .await,
        ),
        "stageAgentImport" => service.stage_agent_import(text(&args[0]), text(&args[1]).as_bytes().to_vec()).await,
        "stageAgentImportInParts" => {
            let path = scratch.join("export.zip");
            std::fs::write(&path, text(&args[1])).unwrap();
            service.stage_agent_import_in_parts(text(&args[0]), path.to_str().unwrap(), args[2].as_u64().unwrap()).await
        }
        "stageInstanceTransfer" => {
            service.stage_instance_transfer(text(&args[0]), text(&args[1]).as_bytes().to_vec()).await
        }
        "downloadInstanceTransfer" => bytes_value(service.download_instance_transfer(text(&args[0]), arg(1)).await),
        "sendInstanceTransferPart" => service
            .send_instance_transfer_part(text(&args[0]), arg(1), text(&args[2]).as_bytes().to_vec(), None)
            .await
            .map(|()| Value::Null),
        "readInstanceTransferPart" => {
            let part = &args[1];
            let index = u32::try_from(part["index"].as_u64().unwrap()).unwrap();
            bytes_value(service.read_instance_transfer_part(text(&args[0]), text(&part["exportId"]), index).await)
        }
        "setAgentNotificationLevel" => {
            let input = &args[1];
            service.set_agent_notification_level(text(&args[0]), text(&input["agentId"]), input["level"].as_str()).await
        }
        "notificationLevels" => service.notification_levels(text(&args[0])).await,
        other => panic!("unknown op {other}"),
    }
}

/// The recorder's `pictureFiles`: the saved picture files, relative and sorted, or null without the folder.
fn picture_files(root: &Path) -> Value {
    fn walk(folder: &Path, prefix: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.path().is_dir() {
                walk(&entry.path(), &format!("{prefix}{name}/"), out);
            } else {
                out.push(format!("{prefix}{name}"));
            }
        }
    }
    if !root.exists() {
        return Value::Null;
    }
    let mut out = Vec::new();
    walk(root, "", &mut out);
    out.sort();
    json!(out)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_file_helpers_and_levels_answer_as_electron() {
    let fixture = fixture();
    let seed = hex(fixture["seedHex"].as_str().unwrap());
    let key = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
    let public_key_pem = fixture["publicKeyPem"].as_str().unwrap().to_string();
    let server_id = fixture["serverId"].as_str().unwrap().to_string();
    let fingerprint = codebot_servers::client::fingerprint(&public_key_pem);
    assert!(!key.public_key().as_ref().is_empty());
    let host = Arc::new(FakeHost {
        routes: fixture["routes"].as_object().unwrap().clone(),
        overrides: Mutex::new(Map::new()),
        requests: Mutex::new(Vec::new()),
        key,
        public_key_pem,
        server_id: server_id.clone(),
        fingerprint: fingerprint.clone(),
        logo_version: fixture["logoVersion"].clone(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://localhost:{}", listener.local_addr().unwrap().port());
    let app = axum::Router::new().fallback(serve).with_state(Arc::clone(&host));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let invite_options = InviteOptions { allow_local_development_api_url: true, self_hosted_api_origin: None };
    let invite = create_invite_url(
        &InvitePayload {
            api_url: format!("{api}/"),
            server_id: server_id.clone(),
            fingerprint,
            token: fixture["inviteToken"].as_str().unwrap().to_string(),
        },
        &invite_options,
    )
    .unwrap();

    let mut failures = Vec::new();
    let mut steps = 0;
    for scenario in fixture["scenarios"].as_array().unwrap() {
        let name = scenario["name"].as_str().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let scratch = folder.path().to_path_buf();
        let scratch_text = scratch.to_str().unwrap().to_string();
        let file = scratch.join("codebot-remote-servers-v1.json");
        let levels_file = scratch.join("levels.json");
        let services = AppServices::default();
        services.install_account(Arc::new(FakeAccount));
        services.install_host(Arc::new(FakeHostService { status: fixture["hostStatus"].clone() }));
        let mut config = ManagerConfig::new(file.clone(), Arc::new(SealedCipher), services.clone());
        config.app_version = Some("1.2.3".into());
        config.invites = invite_options.clone();
        if name == "local-levels" {
            let levels = AgentNotificationLevelStore::new(levels_file.clone());
            levels.load().unwrap();
            config.local_levels = Some(levels);
        }
        let manager = RemoteServerManager::new(config);
        let events = Arc::new(Mutex::new(Vec::new()));
        let progress = Arc::new(Mutex::new(Vec::new()));
        let (recorded, reported) = (Arc::clone(&events), Arc::clone(&progress));
        manager
            .hub()
            .subscribe(move |event, args| match event {
                "changed" => recorded.lock().unwrap().push(args[0].clone()),
                "attachmentDownload" => reported.lock().unwrap().push(args[0].clone()),
                _ => {}
            })
            .keep();
        manager.initialize().await.unwrap();
        for (index, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
            steps += 1;
            host.requests.lock().unwrap().clear();
            events.lock().unwrap().clear();
            progress.lock().unwrap().clear();
            *host.overrides.lock().unwrap() = step.get("host").and_then(Value::as_object).cloned().unwrap_or_default();
            let (label, got) = if let Some(channel) = step["channel"].as_str() {
                let payload: Value =
                    serde_json::from_str(&serde_json::to_string(&step["payload"]).unwrap().replace("{invite}", &invite))
                        .unwrap();
                let got = match rpc::handle(&manager, channel, &payload).await {
                    Ok(value) => json!({ "result": value }),
                    Err(error) => {
                        let reference =
                            error.data.as_ref().and_then(|data| data.get("reference")).cloned().unwrap_or(Value::Null);
                        json!({ "error": { "message": error.message, "reference": reference } })
                    }
                };
                (channel.to_string(), got)
            } else {
                let op = step["op"].as_str().unwrap();
                let args = step["args"].as_array().unwrap();
                (op.to_string(), service_outcome(call(&manager, &scratch, op, args).await))
            };
            tokio::time::sleep(std::time::Duration::from_millis(SETTLE_MS)).await;
            let got = replace_all(&got, &api, &scratch_text);
            let requests = replace_all(&Value::Array(host.requests.lock().unwrap().clone()), &api, &scratch_text);
            let changed = replace_all(&Value::Array(events.lock().unwrap().clone()), &api, &scratch_text);
            let last_progress = progress.lock().unwrap().last().cloned().unwrap_or(Value::Null);
            let pictures = picture_files(&scratch.join("remote-pictures"));
            let levels = std::fs::read_to_string(&levels_file)
                .ok()
                .map(|text| serde_json::from_str::<Value>(&text).unwrap())
                .unwrap_or(Value::Null);
            for (part, actual) in [
                ("outcome", got),
                ("requests", requests),
                ("events", changed),
                ("progress", last_progress),
                ("levels", levels),
                ("pictures", pictures),
            ] {
                if step[part] != actual {
                    failures.push(format!("{name} #{index} {label} {part}\n  expected {}\n  actual   {}", step[part], actual));
                }
            }
        }
        manager.stop().await;
    }
    assert!(steps >= 50, "only {steps} steps replayed");
    assert!(failures.is_empty(), "{} differences:\n{}", failures.len(), failures.join("\n"));
}
