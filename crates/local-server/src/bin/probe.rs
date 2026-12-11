//! The local server child of this crate with fake services, for the parity tests (`tools/parity.test.ts` with the
//! desktop app's `LocalServers`, `tests/parent.rs` with the core's process layer). `tools/ts-child.ts` is the same
//! probe around the Electron child's code (`src/main/local-server-child.ts`), so both give the same transcript.
//!
//! The probe starts like the app: `take_child` (the variables, `--user-data-dir=`, `CODEBOT_USER_DATA`, the time
//! zone), the data folder lock, then the real child ([`Child::serve_with`]) on the real stdin and stdout. Its folder is
//! `CODEBOT_LOCAL_SERVER_PROBE`:
//! - `config.json` (read at the start, optional): `configured`, `identity` (null: none), `ownerMemberId`, `apiUrl`,
//!   `configureError`, `startError`, `publishError`, `unpublishError`, `applyError`, `startDelayMs`, `publishDelayMs`,
//!   `membersTimeoutMs`, `marketplaceTimeoutMs`;
//! - `log.jsonl` (appended): every call of the fake services, warnings and errors, the answers of the triggers, the
//!   exit;
//! - `triggers/*.json` (read in name order, then removed): `{"members": tag}`, `{"marketplace": {tag, path, method?,
//!   body?, download?}}`, `{"working": [AgentSummary]}`, `{"event": name}`, `{"exit": code}`.
use async_trait::async_trait;
use codebot_app_services::{AgentService, AppServices, AuthRequest, CentralAuth, HostService, ServiceError};
use codebot_local_server::child::Relays;
use codebot_local_server::control::{Output, open_control};
use codebot_local_server::headless::{Io, take_child};
use serde_json::{Map, Value, json};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// The probe's folder.
const PROBE_ENV: &str = "CODEBOT_LOCAL_SERVER_PROBE";

#[derive(Clone)]
struct Log(Arc<Mutex<PathBuf>>);

impl Log {
    fn write(&self, entry: Value) {
        let path = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&*path) {
            // One write of the whole line: `writeln!` on a file can split it, and a reader could see half a line.
            let _ = file.write_all(format!("{entry}\n").as_bytes());
        }
    }
}

/// `config.json`.
struct Config(Map<String, Value>);

impl Config {
    fn read(folder: &Path) -> Self {
        let parsed = std::fs::read(folder.join("config.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Self(match parsed {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        })
    }

    fn text(&self, name: &str, default: &str) -> Option<String> {
        match self.0.get(name) {
            None => Some(default.to_owned()),
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => None,
        }
    }

    fn error(&self, name: &str) -> Result<(), ServiceError> {
        match self.0.get(name).and_then(Value::as_str) {
            Some(text) => Err(ServiceError::new(text)),
            None => Ok(()),
        }
    }

    fn millis(&self, name: &str, default: u64) -> Duration {
        Duration::from_millis(self.0.get(name).and_then(Value::as_u64).unwrap_or(default))
    }

    fn identity(&self) -> Option<Value> {
        match self.0.get("identity") {
            None => Some(json!({
                "serverId": "server-on-this-computer",
                "serverName": "Design studio",
                "fingerprint": "fingerprint-1",
                "publicKey": "public-key-1",
            })),
            Some(Value::Null) => None,
            Some(identity) => Some(identity.clone()),
        }
    }
}

struct Host {
    log: Log,
    config: Config,
    configured: Mutex<bool>,
}

#[async_trait]
impl HostService for Host {
    async fn team_configured(&self) -> bool {
        *self.configured.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn configure_team(&self, server_name: &str, username: &str, password: &str) -> Result<Value, ServiceError> {
        self.log.write(json!({ "call": "configure", "serverName": server_name, "username": username, "password": password }));
        self.config.error("configureError")?;
        *self.configured.lock().unwrap_or_else(PoisonError::into_inner) = true;
        Ok(json!({}))
    }

    async fn start_loopback_only(&self) -> Result<Value, ServiceError> {
        self.log.write(json!({ "call": "startLoopbackOnly" }));
        tokio::time::sleep(self.config.millis("startDelayMs", 0)).await;
        self.config.error("startError")?;
        Ok(json!({ "apiUrl": self.config.text("apiUrl", "http://127.0.0.1:45123") }))
    }

    async fn team_identity(&self) -> Option<Value> {
        self.config.identity()
    }

    async fn team_owner_member_id(&self) -> Option<String> {
        self.config.text("ownerMemberId", "owner-member-1")
    }

    async fn team_server_id(&self) -> Option<String> {
        self.config.identity()?.get("serverId")?.as_str().map(str::to_owned)
    }

    async fn apply_account_directory(&self, members: Vec<Value>) -> Result<(), ServiceError> {
        self.log.write(json!({ "call": "applyAccountDirectory", "members": members }));
        self.config.error("applyError")
    }

    async fn publish_local_server(&self) -> Result<(), ServiceError> {
        self.log.write(json!({ "call": "publishLocalServer" }));
        tokio::time::sleep(self.config.millis("publishDelayMs", 0)).await;
        self.log.write(json!({ "call": "publishLocalServer.done" }));
        self.config.error("publishError")
    }

    async fn unpublish_local_server(&self) -> Result<(), ServiceError> {
        self.log.write(json!({ "call": "unpublishLocalServer" }));
        self.config.error("unpublishError")
    }

    async fn refresh_webhook_principal(&self, sync_all: bool) {
        self.log.write(json!({ "call": "setAccountPrincipal" }));
        if sync_all {
            self.log.write(json!({ "call": "syncRoutes" }));
        }
    }

    async fn reconnect_signal_ingress(&self) {
        self.log.write(json!({ "call": "reconnect" }));
    }
}

struct Account(Log);

#[async_trait]
impl CentralAuth for Account {
    async fn use_host_credential(&self, host_id: &str, machine_token: Option<String>) {
        self.0.write(json!({ "call": "useHostCredential", "hostId": host_id, "machineToken": machine_token }));
    }
}

#[derive(Default)]
struct Agents(Mutex<Vec<Value>>);

#[async_trait]
impl AgentService for Agents {
    async fn working_agents(&self) -> Vec<Value> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// Warnings and errors of the child go to the log as `{event, message, error}`.
struct LogLayer(Log);

#[derive(Default)]
struct Fields {
    message: Option<String>,
    error: Option<String>,
}

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let text = format!("{value:?}");
        match field.name() {
            "message" => self.message = Some(text),
            "error" => self.error = Some(text),
            _ => {}
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        match field.name() {
            "message" => self.message = Some(value.to_owned()),
            "error" => self.error = Some(value.to_owned()),
            _ => {}
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for LogLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        let level = *event.metadata().level();
        let kind = match level {
            tracing::Level::ERROR => "error",
            tracing::Level::WARN => "warn",
            _ => return,
        };
        let mut fields = Fields::default();
        event.record(&mut fields);
        self.0.write(json!({ "event": kind, "message": fields.message, "error": fields.error }));
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn answer<T>(result: Result<T, ServiceError>, ok: impl FnOnce(T) -> Value) -> (&'static str, Value) {
    match result {
        Ok(value) => ("ok", ok(value)),
        Err(error) => ("error", Value::String(error.message)),
    }
}

/// Runs one trigger.
fn trigger(value: Value, relays: &Relays, services: &AppServices, agents: &Agents, log: &Log) {
    if let Some(tag) = value.get("members").cloned() {
        let (members, log) = (Arc::clone(&relays.members), log.clone());
        tokio::spawn(async move {
            let (key, result) = answer(members.list().await, Value::Array);
            log.write(json!({ "result": "members", "tag": tag, key: result }));
        });
    } else if let Some(request) = value.get("marketplace").cloned() {
        let (marketplace, log) = (Arc::clone(&relays.marketplace), log.clone());
        tokio::spawn(async move {
            let tag = request.get("tag").cloned().unwrap_or(Value::Null);
            let path = request.get("path").and_then(Value::as_str).unwrap_or_default().to_owned();
            let (key, result) = if request.get("download").and_then(Value::as_bool) == Some(true) {
                answer(marketplace.download_authorized(&path).await, |bytes| Value::String(hex(&bytes)))
            } else {
                let init = AuthRequest {
                    method: request.get("method").and_then(Value::as_str).unwrap_or_default().to_owned(),
                    body: request.get("body").and_then(Value::as_str).map(str::to_owned),
                    ..AuthRequest::default()
                };
                answer(marketplace.request_authorized(&path, &init).await, |value| value)
            };
            log.write(json!({ "result": "marketplace", "tag": tag, key: result }));
        });
    } else if let Some(Value::Array(list)) = value.get("working") {
        *agents.0.lock().unwrap_or_else(PoisonError::into_inner) = list.clone();
    } else if let Some(name) = value.get("event").and_then(Value::as_str) {
        services.agent_events().publish(name, &json!([{ "type": "probe" }]));
    } else if let Some(code) = value.get("exit").and_then(Value::as_i64) {
        log.write(json!({ "event": "crash", "code": code }));
        std::process::exit(i32::try_from(code).unwrap_or(1));
    }
}

/// Reads `triggers/*.json` in name order every 5 ms.
async fn read_triggers(folder: PathBuf, relays: Relays, services: AppServices, agents: Arc<Agents>, log: Log) {
    let triggers = folder.join("triggers");
    loop {
        let mut names: Vec<PathBuf> = std::fs::read_dir(&triggers)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                    .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        for path in names {
            let parsed = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            let _ = std::fs::remove_file(&path);
            if let Some(value) = parsed {
                trigger(value, &relays, &services, &agents, &log);
            }
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn main() {
    let Some(folder) = std::env::var_os(PROBE_ENV).map(PathBuf::from) else {
        eprintln!("{PROBE_ENV} is not set");
        std::process::exit(2);
    };
    let child = take_child();
    let log = Log(Arc::new(Mutex::new(folder.join("log.jsonl"))));
    {
        use tracing_subscriber::layer::SubscriberExt as _;
        use tracing_subscriber::util::SubscriberInitExt as _;
        let _ = tracing_subscriber::registry().with(LogLayer(log.clone())).try_init();
    }
    let left: Vec<&str> = codebot_local_server::protocol::env::ALL
        .into_iter()
        .filter(|name| std::env::var_os(name).is_some())
        .collect();
    log.write(json!({
        "event": "start",
        "child": child.is_some(),
        "left": left,
        "userData": std::env::var("CODEBOT_USER_DATA").ok(),
    }));
    let Some(child) = child else {
        log.write(json!({ "event": "exit", "code": 0 }));
        return;
    };
    let Some(_lock) = child.hold_folder() else {
        log.write(json!({ "event": "exit", "code": 0 }));
        return;
    };
    let config = Config::read(&folder);
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
    let services = AppServices::not_ready();
    let agents = Arc::new(Agents::default());
    services.install_agents(agents.clone());
    services.install_account(Arc::new(Account(log.clone())));
    let members_timeout = config.millis("membersTimeoutMs", 30_000);
    let marketplace_timeout = config.millis("marketplaceTimeoutMs", 60_000);
    let configured = Mutex::new(config.0.get("configured") == Some(&Value::Bool(true)));
    services.install_host(Arc::new(Host { log: log.clone(), configured, config }));
    let input = match open_control() {
        Ok(input) => input,
        Err(error) => {
            tracing::error!(%error, "The local server has no control pipe from the desktop app:");
            log.write(json!({ "event": "exit", "code": 0 }));
            return;
        }
    };
    let output = Output::stdout().expect("stdout");
    let write_output = output.clone();
    let write: codebot_local_server::child::Write = Arc::new(move |line| write_output.write(line));
    let relays = Relays::with_timeouts(&write, members_timeout, marketplace_timeout);
    runtime.spawn(read_triggers(folder, relays.clone(), services.clone(), agents, log.clone()));
    let code = child.serve_with(runtime.handle(), services, Io { input, output, relays });
    log.write(json!({ "event": "exit", "code": code }));
    runtime.shutdown_timeout(Duration::from_millis(200));
    std::process::exit(code);
}
