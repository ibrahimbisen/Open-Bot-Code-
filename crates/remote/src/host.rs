//! Line-JSON host: request `{"id":1,"method":"cua.endpoint","params":{}}`, reply `{"id":1,"ok":true,"result":...}` or
//! `{"id":1,"ok":false,"error":{"code","message"}}`. Process output and exits are pushed as `{"event":"remote","payload":...}`.
//! Same framing as `codebot-os-host`. Secrets (passwords, tokens) are never echoed.

use crate::api::{self, ApiError, Diag, LocalDisplay, MoonlightApi, SunshineApi};
use crate::cua::{self, ArtifactInput};
use crate::daemon::{DaemonClient, DaemonError};
use crate::lock;
use crate::permissions::{self, ComputerUsePermission};
use crate::mcp::{McpPermissionReader, PermissionReader};
use crate::process::{ProcEvent, RealSpawner, Spawner};
use crate::supervisor::{self, Supervisor};
use crate::sunshine::{self, LaunchOptions, Launcher, ReadyFn};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, mpsc};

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

fn parse<T: serde::de::DeserializeOwned>(params: &Value) -> Result<T, HostError> {
    serde_json::from_value(params.clone()).map_err(|e| bad(e.to_string()))
}

impl From<DaemonError> for HostError {
    fn from(e: DaemonError) -> Self {
        let code = match e {
            DaemonError::NotRunning => "NOT_RUNNING",
            DaemonError::Timeout => "TIMEOUT",
            DaemonError::Refused(_) => "REFUSED",
            _ => "DRIVER",
        };
        HostError { code, message: e.to_string() }
    }
}

impl From<sunshine::RemoteError> for HostError {
    fn from(e: sunshine::RemoteError) -> Self {
        let code = match e {
            sunshine::RemoteError::ScreenCaptureDenied => "SCREEN_CAPTURE_DENIED",
            sunshine::RemoteError::WindowsCaptureDenied => "WINDOWS_CAPTURE_DENIED",
            sunshine::RemoteError::SunshinePortsUnavailable | sunshine::RemoteError::MoonlightPortsUnavailable => "PORTS_UNAVAILABLE",
            sunshine::RemoteError::Start { stage: "moonlight", .. } => "MOONLIGHT_START_FAILED",
            sunshine::RemoteError::Start { stage: "sunshine", .. } => "SUNSHINE_START_FAILED",
            _ => "START_FAILED",
        };
        HostError { code, message: e.to_string() }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArtifactParams {
    #[serde(default)]
    is_packaged: bool,
    #[serde(default)]
    resources_path: PathBuf,
    #[serde(default)]
    source_root: PathBuf,
    platform: String,
    architecture: String,
    #[serde(default)]
    home_directory: PathBuf,
    path_variable: Option<String>,
    #[serde(default)]
    overrides: Vec<String>,
    install_directory: Option<PathBuf>,
    local_app_data_directory: Option<PathBuf>,
    applications_directory: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartParams {
    paths: lock::RuntimePaths,
    state_dir: PathBuf,
    platform: String,
    username: String,
    password: String,
    header: String,
    pairing_name: String,
    #[serde(default)]
    ice_token: String,
    #[serde(default)]
    ice_endpoint: String,
    selected_display_id: Option<String>,
    #[serde(default)]
    env: HashMap<String, String>,
    #[serde(default)]
    software_encoder: bool,
}

fn not_running() -> HostError {
    HostError { code: "NOT_RUNNING", message: "the remote desktop runtime is not running".into() }
}

pub struct Host {
    spawner: Arc<dyn Spawner>,
    /// Test override; `None` means the real checks (pinned HTTPS for Sunshine, HTTP for Moonlight Web).
    ready: Option<ReadyFn>,
    events: mpsc::Sender<Value>,
    daemon: Mutex<Option<Arc<DaemonClient>>>,
    launcher: Mutex<Option<Launcher>>,
    session: Mutex<Option<Session>>,
    supervisor: Mutex<Option<Supervisor>>,
    reader: Arc<dyn PermissionReader>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SuperviseParams {
    executable: Option<PathBuf>,
    command_alias: Option<PathBuf>,
    endpoint: cua::Endpoint,
    #[serde(default = "yes")]
    supported: bool,
    #[serde(default)]
    host_bundle_id: String,
    platform: String,
    #[serde(default)]
    env: HashMap<String, String>,
    #[serde(default)]
    foreground_input: bool,
}

fn yes() -> bool {
    true
}

/// What the REST calls need after `remote.start`.
#[derive(Clone)]
struct Session {
    sunshine: SunshineApi,
    moonlight: MoonlightApi,
    pairing_name: String,
    state_dir: PathBuf,
    sunshine_http_port: u32,
    selected_display_id: Option<String>,
    events: mpsc::Sender<ProcEvent>,
}

impl From<ApiError> for HostError {
    fn from(e: ApiError) -> Self {
        HostError { code: e.code(), message: e.to_string() }
    }
}

impl Host {
    pub fn new(events: mpsc::Sender<Value>) -> Self {
        Self::build(events, Arc::new(RealSpawner), None)
    }

    /// Fakes for tests: a spawner that starts stand-in programs and a readiness check that never touches a real service.
    pub fn with_parts(events: mpsc::Sender<Value>, spawner: Arc<dyn Spawner>, ready: ReadyFn) -> Self {
        Self::build(events, spawner, Some(ready))
    }

    fn build(events: mpsc::Sender<Value>, spawner: Arc<dyn Spawner>, ready: Option<ReadyFn>) -> Self {
        Self { spawner, ready, events, daemon: Mutex::new(None), launcher: Mutex::new(None), session: Mutex::new(None), supervisor: Mutex::new(None), reader: Arc::new(McpPermissionReader) }
    }

    pub async fn shutdown(&self) {
        if let Some(client) = self.daemon.lock().await.take() {
            client.close().await;
        }
        self.session.lock().await.take();
        if let Some(sup) = self.supervisor.lock().await.take() {
            sup.shutdown().await;
        }
        if let Some(mut launcher) = self.launcher.lock().await.take() {
            launcher.stop(Duration::from_secs(5)).await;
        }
    }

    /// Tests: answer permission reads without a real driver.
    pub fn with_permission_reader(mut self, reader: Arc<dyn PermissionReader>) -> Self {
        self.reader = reader;
        self
    }

    async fn supervisor(&self) -> Result<Supervisor, HostError> {
        self.supervisor.lock().await.clone().ok_or(HostError { code: "NOT_SUPERVISING", message: "call cua.supervise first".into() })
    }

    async fn client(&self, socket_path: Option<String>) -> Arc<DaemonClient> {
        let mut slot = self.daemon.lock().await;
        if let Some(path) = socket_path {
            let fresh = Arc::new(DaemonClient::new(move || Some(path.clone())));
            if let Some(old) = slot.replace(fresh.clone()) {
                old.close().await;
            }
            return fresh;
        }
        slot.get_or_insert_with(|| Arc::new(DaemonClient::new(|| None))).clone()
    }

    async fn session(&self) -> Result<Session, HostError> {
        let guard = self.session.lock().await;
        let s = guard.as_ref().ok_or_else(not_running)?;
        Ok(s.clone())
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, HostError> {
        let text = |key: &str| params.get(key).and_then(Value::as_str);
        match method {
            "host.ping" => Ok(json!({ "pong": true, "platform": std::env::consts::OS })),

            "cua.resolveDriver" => {
                let p: ArtifactParams = parse(&params)?;
                let input = ArtifactInput {
                    is_packaged: p.is_packaged,
                    resources_path: p.resources_path,
                    source_root: p.source_root,
                    platform: p.platform,
                    architecture: p.architecture,
                    home_directory: p.home_directory,
                    path_variable: p.path_variable,
                    overrides: p.overrides,
                    install_directory: p.install_directory,
                    local_app_data_directory: p.local_app_data_directory,
                    applications_directory: p.applications_directory,
                };
                Ok(json!({ "path": cua::resolve_driver(&input) }))
            }
            "cua.endpoint" => {
                let endpoint = cua::resolve_endpoint(
                    text("platform").ok_or_else(|| bad("platform"))?,
                    text("userDataPath").ok_or_else(|| bad("userDataPath"))?,
                    text("temporaryDirectory").ok_or_else(|| bad("temporaryDirectory"))?,
                    text("runtimeDirectory"),
                )
                .map_err(|e| HostError { code: "IO", message: e.to_string() })?;
                Ok(json!({ "endpoint": endpoint, "socketPath": endpoint.socket_path(), "tapPath": endpoint.tap_path() }))
            }
            "cua.commandAlias" => Ok(json!({
                "path": cua::command_alias(
                    text("platform").ok_or_else(|| bad("platform"))?,
                    params.get("isPackaged").and_then(Value::as_bool).unwrap_or(false),
                    text("appImagePath"),
                    text("userDataPath").ok_or_else(|| bad("userDataPath"))?,
                )
            })),
            "cua.serveSpec" => {
                let platform = text("platform").ok_or_else(|| bad("platform"))?;
                let socket = text("socketPath").ok_or_else(|| bad("socketPath"))?;
                let env = cua::daemon_env(
                    platform,
                    text("hostBundleId").unwrap_or(""),
                    params.get("tapListening").and_then(Value::as_bool).unwrap_or(false),
                    params.get("waylandSession").and_then(Value::as_bool).unwrap_or(false),
                    params.get("waylandEnvSet").and_then(Value::as_bool).unwrap_or(false),
                );
                Ok(json!({ "args": cua::serve_args(socket), "env": env.into_iter().collect::<HashMap<_, _>>(), "maxSocketPathLength": cua::max_socket_path_length(platform) }))
            }
            "cua.permissionState" => {
                let platform = text("platform").ok_or_else(|| bad("platform"))?;
                let state = match params.get("permissions") {
                    None | Some(Value::Null) => permissions::initial_state(
                        platform,
                        params.get("supported").and_then(Value::as_bool).unwrap_or(true),
                        params.get("driverFound").and_then(Value::as_bool).unwrap_or(false),
                    ),
                    Some(list) => {
                        let list: Vec<ComputerUsePermission> = serde_json::from_value(list.clone()).map_err(|e| bad(e.to_string()))?;
                        permissions::state_from_read(
                            platform,
                            list,
                            params.get("waylandInputRefused").and_then(Value::as_bool).unwrap_or(false),
                            params.get("restartRequired").and_then(Value::as_bool).unwrap_or(false),
                        )
                    }
                };
                Ok(json!({ "state": state, "missing": permissions::missing(&state) }))
            }
            "cua.connect" => {
                self.client(Some(text("socketPath").ok_or_else(|| bad("socketPath"))?.to_string())).await;
                Ok(Value::Null)
            }
            "cua.listWindows" => Ok(self.client(None).await.list_windows().await?),
            "cua.sessions" => Ok(self.client(None).await.sessions().await?),
            "cua.close" => {
                if let Some(client) = self.daemon.lock().await.take() {
                    client.close().await;
                }
                Ok(Value::Null)
            }

            "cua.supervise" => {
                let p: SuperviseParams = parse(&params)?;
                let mut slot = self.supervisor.lock().await;
                if let Some(old) = slot.take() {
                    old.shutdown().await;
                }
                let mut options = supervisor::Options::new(p.executable, p.endpoint, &p.platform, p.supported, &p.host_bundle_id);
                options.command_alias = p.command_alias;
                options.extra_env = p.env;
                options.foreground_input = p.foreground_input;
                let (tx, mut rx) = mpsc::channel::<supervisor::Event>(256);
                let out = self.events.clone();
                tokio::spawn(async move {
                    while let Some(event) = rx.recv().await {
                        let payload = match event {
                            supervisor::Event::State(state) => json!({ "kind": "cuaState", "state": state }),
                            supervisor::Event::McpServer(server) => json!({ "kind": "cuaMcpServer", "server": server }),
                            supervisor::Event::Diagnostic(line) => json!({ "kind": "cuaDiagnostic", "line": line }),
                            supervisor::Event::ToolCall => json!({ "kind": "cuaToolCall" }),
                            supervisor::Event::Action(action) => json!({ "kind": "cuaAction", "action": action.map(|a| a.to_json()) }),
                            supervisor::Event::Pointer(pointer) => json!({ "kind": "cuaPointer", "pointer": pointer.map(|p| p.to_json()) }),
                            supervisor::Event::Running { running, config } => json!({ "kind": "cuaRunning", "running": running, "mcpConfig": config }),
                        };
                        if out.send(json!({ "event": "remote", "payload": payload })).await.is_err() {
                            break;
                        }
                    }
                });
                let sup = Supervisor::new(options, self.spawner.clone(), self.reader.clone(), tx, Arc::new(std::sync::atomic::AtomicBool::new(false)));
                let snapshot = sup.snapshot();
                *slot = Some(sup);
                Ok(snapshot)
            }
            "cua.state" => Ok(json!({ "state": self.supervisor().await?.state().await })),
            "cua.warmUp" => {
                let sup = self.supervisor().await?;
                sup.warm_up().await;
                Ok(sup.snapshot())
            }
            "cua.start" => {
                let sup = self.supervisor().await?;
                sup.start().await.map_err(|message| HostError { code: "START_FAILED", message })?;
                Ok(sup.snapshot())
            }
            "cua.stopDriver" => {
                self.supervisor().await?.stop().await;
                Ok(Value::Null)
            }
            "cua.requireRestart" => {
                self.supervisor().await?.require_restart().await;
                Ok(Value::Null)
            }
            "cua.snapshot" => Ok(self.supervisor().await?.snapshot()),
            "cua.lastAction" => {
                let max = params.get("maxAgeMs").and_then(Value::as_f64).ok_or_else(|| bad("maxAgeMs"))?;
                Ok(self.supervisor().await?.last_action(max).map_or(Value::Null, |a| a.to_json()))
            }
            "cua.lastPointer" => {
                let max = params.get("maxAgeMs").and_then(Value::as_f64).ok_or_else(|| bad("maxAgeMs"))?;
                Ok(self.supervisor().await?.last_pointer(max).map_or(Value::Null, |p| p.to_json()))
            }

            "remote.passwordHash" => Ok(json!({ "hash": sunshine::password_hash(text("password").ok_or_else(|| bad("password"))?, text("salt").ok_or_else(|| bad("salt"))?) })),
            "remote.resolveRuntime" => {
                let base = PathBuf::from(text("rootBase").ok_or_else(|| bad("rootBase"))?);
                let over = text("overrideRoot").map(PathBuf::from);
                let paths = lock::resolve_runtime(&base, over.as_deref(), text("platform").ok_or_else(|| bad("platform"))?, text("architecture").ok_or_else(|| bad("architecture"))?);
                Ok(json!({ "paths": paths }))
            }
            "remote.checkLock" => {
                let lock = lock::parse_lock(text("lockJson").ok_or_else(|| bad("lockJson"))?).map_err(|e| bad(e.to_string()))?;
                let target = text("target").ok_or_else(|| bad("target"))?;
                let mut problems = lock.check_present(target, &PathBuf::from(text("root").ok_or_else(|| bad("root"))?));
                if let Some(archive) = text("archive") {
                    problems.extend(lock.check_archive(target, &PathBuf::from(archive)));
                }
                Ok(json!({ "recipeVersion": lock.recipe_version, "problems": problems }))
            }
            "remote.start" => {
                let p: StartParams = parse(&params)?;
                let mut slot = self.launcher.lock().await;
                if slot.is_some() {
                    return Err(HostError { code: "ALREADY_RUNNING", message: "the remote desktop runtime is already running".into() });
                }
                let (tx, mut rx) = mpsc::channel::<ProcEvent>(256);
                let out = self.events.clone();
                tokio::spawn(async move {
                    while let Some(event) = rx.recv().await {
                        let payload = match event {
                            ProcEvent::Output { name, line } => json!({ "kind": "output", "name": name, "line": line }),
                            ProcEvent::Exited { name, code } => json!({ "kind": "exited", "name": name, "code": code }),
                        };
                        if out.send(json!({ "event": "remote", "payload": payload })).await.is_err() {
                            break;
                        }
                    }
                });
                let state_dir = p.state_dir.clone();
                let (username, password, header, pairing_name, selected) = (p.username.clone(), p.password.clone(), p.header.clone(), p.pairing_name.clone(), p.selected_display_id.clone());
                let sunshine_ready = self.ready.clone().unwrap_or_else(|| api::sunshine_ready(state_dir.clone()));
                let moonlight_ready = self.ready.clone().unwrap_or_else(|| api::moonlight_ready(header.clone()));
                let launcher = Launcher::new(
                    LaunchOptions {
                        paths: p.paths,
                        state_dir: p.state_dir,
                        platform: p.platform,
                        username: p.username,
                        password: p.password,
                        header: p.header,
                        pairing_name: p.pairing_name,
                        ice_token: p.ice_token,
                        ice_endpoint: p.ice_endpoint,
                        selected_display_id: p.selected_display_id,
                        extra_env: p.env,
                        software_encoder: p.software_encoder,
                        ready_timeout: Duration::from_secs(20),
                        poll: Duration::from_millis(200),
                    },
                    self.spawner.clone(),
                    sunshine_ready,
                    tx.clone(),
                )
                .with_moonlight_ready(moonlight_ready);
                let mut launcher = launcher;
                let running = launcher.start().await?;
                *slot = Some(launcher);
                *self.session.lock().await = Some(Session {
                    sunshine: SunshineApi { https_port: sunshine::https_port(running.sunshine_base_port), username, password, cert_path: state_dir.join("sunshine-cert.pem") },
                    moonlight: MoonlightApi { port: running.moonlight_port, header },
                    pairing_name,
                    state_dir,
                    sunshine_http_port: sunshine::http_port(running.sunshine_base_port),
                    selected_display_id: selected,
                    events: tx,
                });
                Ok(serde_json::to_value(running).unwrap_or(Value::Null))
            }
            "remote.setup" => Ok(serde_json::to_value(self.session().await?.sunshine.setup().await?).unwrap_or(Value::Null)),
            "remote.test" => {
                let action = text("action").filter(|a| ["start", "status", "stop"].contains(a)).ok_or_else(|| bad("action"))?;
                let session = self.session().await?;
                let status = session.sunshine.test(action, session.selected_display_id.as_deref()).await?;
                Ok(serde_json::to_value(status).unwrap_or(Value::Null))
            }
            "remote.displays" => {
                let local: Vec<LocalDisplay> = match params.get("local") {
                    Some(list) => serde_json::from_value(list.clone()).map_err(|e| bad(e.to_string()))?,
                    None => vec![],
                };
                let native = self.session().await?.sunshine.native_displays().await?;
                Ok(json!({ "displays": api::merge_displays(&native, &local) }))
            }
            "remote.switchDisplay" => {
                let id = text("displayId").ok_or_else(|| bad("displayId"))?;
                let mut guard = self.session.lock().await;
                let session = guard.as_mut().ok_or_else(not_running)?;
                session.sunshine.switch_display(id).await?;
                session.selected_display_id = Some(id.to_string());
                Ok(Value::Null)
            }
            "remote.restartSunshine" => {
                let id = text("displayId").ok_or_else(|| bad("displayId"))?.to_string();
                let mut guard = self.launcher.lock().await;
                let launcher = guard.as_mut().ok_or_else(not_running)?;
                launcher.restart_sunshine(Some(id.clone())).await?;
                if let Some(session) = self.session.lock().await.as_mut() {
                    session.selected_display_id = Some(id);
                }
                Ok(Value::Null)
            }
            "remote.flags" => {
                let guard = self.launcher.lock().await;
                let launcher = guard.as_ref().ok_or_else(not_running)?;
                Ok(json!({ "screenCaptureDenied": launcher.screen_capture_denied(), "windowsCaptureDenied": launcher.windows_capture_denied() }))
            }
            "remote.bootstrap" => {
                let session = self.session().await?;
                let diag = Diag(Some(session.events.clone()));
                let done = session.moonlight.bootstrap(&session.sunshine, &session.pairing_name, &session.state_dir, session.sunshine_http_port, &diag).await?;
                Ok(json!({ "hostId": done.host_id, "hostIds": done.host_ids, "desktopAppId": done.desktop_app_id }))
            }
            "remote.stop" => {
                self.session.lock().await.take();
                if let Some(mut launcher) = self.launcher.lock().await.take() {
                    launcher.stop(Duration::from_secs(5)).await;
                }
                Ok(Value::Null)
            }
            other => Err(HostError { code: "UNKNOWN_METHOD", message: format!("unknown method {other}") }),
        }
    }

    pub async fn respond(&self, request: Request) -> Value {
        match self.call(&request.method, request.params).await {
            Ok(result) => json!({ "id": request.id, "ok": true, "result": result }),
            Err(error) => json!({ "id": request.id, "ok": false, "error": { "code": error.code, "message": error.message } }),
        }
    }
}
