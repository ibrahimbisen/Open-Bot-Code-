//! Registers the service crates into the sidecar's endpoint registry.
//!
//! - `explorer:*`, `workspace:*` -> codebot-workspace (files, git, watching, file map, local servers)
//! - `catalog:*` -> codebot-catalog (`codebot_catalog::endpoints::register`: the sync functions on a blocking
//!   thread, plus `catalog:password.opRun` and `catalog:password.protonRun`, which run the password CLIs with cancel;
//!   `protonRun` streams `catalog:password.output` events)
//! - `os:<method>` -> codebot-os host methods (secrets, notify, idle, launcher, machine load, resource). Launcher output
//!   arrives as the event `os:launcher`.
//! - `db:*`, `runtime:*`, `workflows:*` (+ the routine scheduler), `services:*` (+ the Bitwarden host
//!   `services:bw.host.*` with its `services:bw.*` events), `team:*` (+ the egress links, `egress_endpoints`),
//!   `messaging:*`: see `db_endpoints`, `domain_endpoints`, `routine_scheduler`, `messaging_endpoints`.
//! - `whatsapp:*` -> codebot-whatsapp (`codebot_whatsapp::host`: the Rust WhatsApp connector of the TypeScript
//!   messaging service; idle until `whatsapp:init`, main process only).
//! - `app:*` (the app's preference files, the setup state, the renderer timing) -> `app_prefs`, only with an app data
//!   folder in the config (the Tauri shell; the Electron app serves these channels itself).
//! - `velm:*` -> codebot-velm-host (Velm's board server `velmd` as a supervised child; off unless `CODEBOT_VELM=1`,
//!   macOS and Windows only); `velm:tools.*` -> codebot-velm-tools (the agents' board tools, main process only).
//!
//! Each group is only used by the TypeScript side when its flag names it (see src/main/rust-bridge/flags.ts);
//! registering an endpoint costs nothing while nobody calls it.
use codebot_bridge::protocol::{RpcError, code};
use codebot_bridge::server::{EventSink, Registry};
use codebot_messaging::host::MessagingHost;
use codebot_velm_host::VelmHost;
use codebot_whatsapp::host::WhatsAppHost;
use codebot_workspace::handlers::{Workspace, WorkspaceConfig};

pub mod app_config;
pub mod app_prefs;
pub mod appearance;
pub mod db_endpoints;
pub mod domain_endpoints;
pub mod egress_endpoints;
pub mod messaging_endpoints;
pub mod routine_scheduler;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

/// What differs between hosts. Everything else (which services, which method names) is the same.
pub struct ServicesConfig {
    pub workspace: WorkspaceConfig,
    /// The app data folder of an app that has no TypeScript main process (the Tauri shell): the core then serves the
    /// app's preference files itself (`app_prefs`). `None` for the sidecar of the Electron app.
    pub user_data: Option<PathBuf>,
}

impl ServicesConfig {
    /// Every agent scope resolves to the same folders (a test setting).
    pub fn with_shared_folders(folders: Vec<String>) -> Self {
        let source: codebot_workspace::handlers::FolderSource = Arc::new(move |_agent| Some(folders.clone()));
        Self { workspace: WorkspaceConfig { folders: Some(source), ..WorkspaceConfig::default() }, user_data: None }
    }

    /// The same with the app data folder (see [`ServicesConfig::user_data`]).
    pub fn with_user_data(mut self, folder: PathBuf) -> Self {
        self.user_data = Some(folder);
        self
    }

    /// Folders for each agent come from the app data folder named by `CODEBOT_USER_DATA` (read only; use a copy).
    /// Without it the workspace service only answers requests that carry their own `folders` (the TypeScript app
    /// sends them).
    pub fn from_env() -> Self {
        let mut workspace = WorkspaceConfig::default();
        if let Some(dir) = app_config::user_data_from_env() {
            workspace.folders = Some(app_config::folder_source(dir));
        }
        Self { workspace, user_data: None }
    }
}

pub struct Services {
    pub registry: Registry,
    /// What runs in the background; [`Background::shutdown`] stops it at exit.
    pub background: Background,
}

/// The stateful services of the registry. Each is idle until a call starts it.
#[derive(Clone)]
pub struct Background {
    pub workspace: Arc<Workspace>,
    /// The routine scheduler. Idle until the host calls `workflows:scheduler.start`.
    pub routines: Arc<routine_scheduler::RoutineScheduler>,
    /// The direct-mode messaging host (`messaging:direct.*`, `messaging:conn.*`).
    pub messaging: Arc<MessagingHost>,
    /// The WhatsApp host (`whatsapp:*`): device stores, sessions and connections. Idle until `whatsapp:init`.
    pub whatsapp: Arc<WhatsAppHost>,
    /// The browser egress links (`team:egress.*`), one per attached data channel.
    pub egress: Arc<egress_endpoints::EgressChannels>,
    /// The Velm host (`velm:*`): it supervises velmd. The Tauri shell also gives it the app's folders
    /// ([`VelmHost::configure`]); the Electron app does that with `velm:configure`.
    pub velm: Arc<VelmHost>,
    /// The app's preference files (`app:*`), when the core knows the app data folder ([`ServicesConfig::user_data`]).
    /// The palette folder of the appearance preference is followed until the shutdown.
    pub app: Option<Arc<app_prefs::AppPreferences>>,
}

impl Background {
    /// Stops what runs in the background: the routine timer, the direct-mode messaging connections and the WhatsApp
    /// sessions (side by side), the egress links and their sockets, the workspace (watchers, local servers), and velmd.
    /// Each part has its own time limits.
    ///
    /// velmd stops at the same time as the other parts, not after them: its ordered stop can take some seconds, and
    /// the sidecar has a short cleanup time. If the process ends first, velmd still stops by itself (its stdin closes,
    /// and it watches the parent process). The app normally stopped it before, with `velm:stop` (the page pushes its
    /// edits first); then this returns at once.
    pub async fn shutdown(self) {
        let Self { workspace, routines, messaging, whatsapp, egress, velm, app } = self;
        if let Some(app) = app {
            app.stop();
        }
        let others = async move {
            routines.stop().await;
            egress.close_all();
            tokio::join!(messaging.shutdown(), whatsapp.shutdown());
            workspace.close().await;
        };
        tokio::join!(velm.shutdown(), others);
    }
}

impl Services {
    /// Must be called inside a tokio runtime.
    pub fn register() -> Self {
        Self::register_with(ServicesConfig::from_env())
    }

    /// The one setup used by the sidecar and the Tauri shell. Must be called inside a tokio runtime.
    pub fn register_with(config: ServicesConfig) -> Self {
        let mut registry = Registry::with_builtin();
        let workspace = Workspace::new(config.workspace);
        codebot_workspace::handlers::register(&mut registry, workspace.clone());
        codebot_catalog::endpoints::register(&mut registry);
        register_os(&mut registry);
        let main_db = db_endpoints::register_db(&mut registry);
        domain_endpoints::register_runtime(&mut registry, Arc::clone(&main_db));
        domain_endpoints::register_workflows(&mut registry);
        domain_endpoints::register_services(&mut registry);
        domain_endpoints::register_bitwarden(&mut registry);
        domain_endpoints::register_team(&mut registry);
        let egress = egress_endpoints::EgressChannels::new();
        egress_endpoints::register_egress(&mut registry, Arc::clone(&egress));
        messaging_endpoints::register_messaging(&mut registry);
        let history = messaging_endpoints::app_history();
        let (messaging, messaging_events) = messaging_endpoints::app_messaging_host(history.clone());
        messaging_endpoints::register_messaging_host(&mut registry, Arc::clone(&messaging), messaging_events);
        let (whatsapp, whatsapp_events) = codebot_whatsapp::host::app_host(history);
        codebot_whatsapp::host::register(&mut registry, Arc::clone(&whatsapp), whatsapp_events);
        let routines = routine_scheduler::RoutineScheduler::new(main_db);
        routine_scheduler::register(&mut registry, Arc::clone(&routines));
        // Settings from the environment (`CODEBOT_VELM`, ...): off by default, and then every method answers
        // `VELM_DISABLED` and nothing starts.
        let velm = codebot_velm_host::rpc::register(&mut registry);
        // The agents' board tools (`velm:tools.list`, `velm:tools.call`; on the same switch) and the locator that gives
        // every tool call of this process, also the runtime's tool router, the velmd of this host.
        codebot_velm_tools::rpc::register(&mut registry, &velm);
        // The app's preference files, for an app without a TypeScript main process (the Tauri shell).
        let app = config.user_data.map(|folder| {
            let preferences = Arc::new(app_prefs::AppPreferences::new(folder));
            app_prefs::register(&mut registry, &preferences);
            preferences.start();
            preferences
        });
        Self { registry, background: Background { workspace, routines, messaging, whatsapp, egress, velm, app } }
    }
}

pub const OS_METHODS: &[&str] = &[
    "host.ping",
    "secrets.keyFile.encrypt",
    "secrets.keyFile.decrypt",
    "secrets.osCrypt.decrypt",
    "secrets.osCrypt.encrypt",
    "secrets.keyring.set",
    "secrets.keyring.get",
    "secrets.keyring.delete",
    "secrets.claudeCredentials.read",
    "notify.show",
    "notify.isSupported",
    "notify.settingsUrl",
    "idle.seconds",
    "idle.state",
    "launcher.request",
    "machine.metrics",
    "machine.load",
    "resource.system",
    "resource.processes",
    "resource.parsePs",
    "resource.providerTrees",
    "resource.deviceClass",
];

fn register_os(registry: &mut Registry) {
    use codebot_os::host::Host;
    use std::sync::Mutex;
    use tokio::sync::mpsc;

    let (events_tx, mut events_rx) = mpsc::channel(256);
    let host = Arc::new(Host::new(events_tx));
    // The newest caller's event sink receives the launcher output (the sidecar has one client).
    let sink: Arc<Mutex<Option<EventSink>>> = Arc::default();
    let forward = sink.clone();
    // Lives as long as the process; ends when the host (and its sender) is dropped at exit.
    tokio::spawn(async move {
        while let Some(event) = events_rx.recv().await {
            let target = forward.lock().unwrap().clone();
            if let Some(target) = target {
                target.emit("os:launcher", serde_json::to_value(&event).unwrap_or(Value::Null)).await;
            }
        }
    });
    for method in OS_METHODS {
        let host = host.clone();
        let sink = sink.clone();
        let local = (*method).to_owned();
        registry.register(&format!("os:{method}"), move |call| {
            let host = host.clone();
            let sink = sink.clone();
            let local = local.clone();
            async move {
                *sink.lock().unwrap() = Some(call.events.clone());
                host.call(&local, call.params).await.map_err(|e| {
                    let rpc = match e.code {
                        "INVALID_PARAMS" => code::INVALID_PARAMS,
                        "METHOD_NOT_FOUND" => code::METHOD_NOT_FOUND,
                        _ => code::INTERNAL,
                    };
                    let mut error = RpcError::new(rpc, e.message);
                    error.data = Some(serde_json::json!({ "reason": e.code }));
                    error
                })
            }
        });
    }
}
