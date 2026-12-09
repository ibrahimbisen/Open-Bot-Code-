//! Registers the service crates into the sidecar's endpoint registry.
//!
//! - `explorer:*`, `workspace:*` -> codebot-workspace (files, git, watching, file map, local servers)
//! - `catalog:*` -> codebot-catalog (pure functions: skills, plugins, agent templates, memory, password CLIs)
//! - `os:<method>` -> codebot-os host methods (secrets, notify, idle, launcher, resource). Launcher output
//!   arrives as the event `os:launcher`.
//!
//! Each group is only used by the TypeScript side when its flag names it (see src/main/rust-bridge/flags.ts);
//! registering an endpoint costs nothing while nobody calls it.
use codebot_bridge::protocol::{RpcError, code};
use codebot_bridge::server::{EventSink, Registry};
use codebot_workspace::handlers::{Workspace, WorkspaceConfig};

pub mod app_config;
pub mod db_endpoints;
pub mod domain_endpoints;
use serde_json::Value;
use std::sync::Arc;

/// What differs between hosts. Everything else (which services, which method names) is the same.
pub struct ServicesConfig {
    pub workspace: WorkspaceConfig,
}

impl ServicesConfig {
    /// Every agent scope resolves to the same folders (a test setting).
    pub fn with_shared_folders(folders: Vec<String>) -> Self {
        let source: codebot_workspace::handlers::FolderSource = Arc::new(move |_agent| Some(folders.clone()));
        Self { workspace: WorkspaceConfig { folders: Some(source), ..WorkspaceConfig::default() } }
    }

    /// Folders for each agent come from the app data folder named by `CODEBOT_USER_DATA` (read only; use a copy).
    /// Without it the workspace service only answers requests that carry their own `folders` (the TypeScript app
    /// sends them).
    pub fn from_env() -> Self {
        let mut workspace = WorkspaceConfig::default();
        if let Some(dir) = app_config::user_data_from_env() {
            workspace.folders = Some(app_config::folder_source(dir));
        }
        Self { workspace }
    }
}

pub struct Services {
    pub registry: Registry,
    pub workspace: Arc<Workspace>,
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
        register_catalog(&mut registry);
        register_os(&mut registry);
        db_endpoints::register_db(&mut registry);
        domain_endpoints::register_runtime(&mut registry);
        domain_endpoints::register_workflows(&mut registry);
        domain_endpoints::register_services(&mut registry);
        domain_endpoints::register_team(&mut registry);
        Self { registry, workspace }
    }
}

pub const CATALOG_METHODS: &[&str] = &[
    "catalog:agents.imageMime",
    "catalog:agents.snapshotProblem",
    "catalog:memory.normalizeSite",
    "catalog:memory.promptLine",
    "catalog:memory.sitesForHost",
    "catalog:password.opAccountLabel",
    "catalog:password.opVersionSupported",
    "catalog:password.protonAccessKey",
    "catalog:password.protonEnv",
    "catalog:password.protonFailure",
    "catalog:password.signInPage",
    "catalog:password.websiteMatches",
    "catalog:plugins.appConfig",
    "catalog:plugins.servers",
    "catalog:plugins.slugFor",
    "catalog:plugins.validate",
    "catalog:skills.frontmatter",
    "catalog:skills.homeTagSlug",
    "catalog:skills.inspectArchive",
    "catalog:skills.inspectMarkdown",
    "catalog:skills.slugify",
    "catalog:skills.unsafePath",
];

fn register_catalog(registry: &mut Registry) {
    for method in CATALOG_METHODS {
        registry.register(method, |call| async move {
            let method = call.method;
            let params = call.params;
            // Some catalog calls read files or unzip archives, so they run off the async workers.
            tokio::task::spawn_blocking(move || codebot_catalog::dispatch::call(&method, &params))
                .await
                .map_err(|e| RpcError::internal(format!("The catalog task failed: {e}")))?
                .map_err(|e| RpcError::new(e.code, e.message))
        });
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
