//! The renderer's app channels that the core answers in an app without a TypeScript main process (the Tauri shell):
//! one module per contract group (`IPC_ENDPOINTS.<group>` of `packages/contracts/src/ipc-endpoints.ts`), each owned by
//! one worker. How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
//!
//! A group module has one `pub const GROUP: Group` and its `register` function; nothing else in the core changes when a
//! channel is added. The names in `GROUP` are the allow-list of the Tauri shell ([`renderer_may_call`],
//! [`renderer_may_receive`], [`routes_remote`]) and the rows that `crates/tauri-shell/tools/ipc-coverage.ts` marks
//! TAURI. The tests check that every name is a channel of the group's contract, that no name is also an internal
//! method or in two groups, and that `register` answers every request.
//!
//! The shared services that many groups call (the agent service, the account, the host, the remote servers) are in
//! [`Context::services`] (`codebot_app_services`): a group never keeps its own copy of them.
//!
//! Only the app registers the groups (an app data folder in [`crate::ServicesConfig`]); the Electron app answers these
//! channels in TypeScript. Older modules that answer app channels and are listed in
//! `domain_endpoints::RENDERER_METHODS` (`app_prefs`, `agent_groups`, `prefs`, the explorer and Velm) work as before.
use crate::Background;
use crate::app_prefs::AppPreferences;
use codebot_app_services::AppServices;
use codebot_bridge::server::Registry;
use codebot_db::endpoints::MainDb;
use serde_json::Value;
use std::collections::HashSet;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

pub mod acp_registry;
pub mod agent;
pub mod agent_admin;
pub mod agent_attachments;
pub mod agent_folders;
pub mod agent_import;
pub mod agent_instructions;
pub mod agent_memories;
pub mod agent_routines;
pub mod agent_templates;
pub mod app;
pub mod attachment_imports;
pub mod auth;
pub mod background_processes;
pub mod bitwarden_connector;
pub mod browser;
pub mod browser_input;
pub mod channel_folders;
pub mod channel_memories;
pub mod channel_routines;
pub mod cloud_sync;
pub mod computer_use;
pub mod crm;
pub mod custom_agents;
pub mod custom_providers;
pub mod events;
pub mod github_connector;
pub mod hidden_reload;
pub mod host;
pub mod host_admin;
pub mod host_borrow;
pub mod instance_transfer;
pub mod leftover;
pub mod live_page_shares;
pub mod live_pages;
pub mod local_model_servers;
pub mod local_servers;
pub mod mac_automation;
pub mod maintenance;
pub mod marketplace_agents;
pub mod mcp_servers;
pub mod messaging;
pub mod one_password_connector;
pub mod password_managers;
pub mod projects;
pub mod provider_admin;
pub mod provider_detection;
pub mod provider_runtimes;
pub mod providers;
pub mod remote_desktop;
pub mod replies;
pub mod routine_feed;
pub mod routine_results;
pub mod servers;
pub mod shared_tables;
pub mod skills;
pub mod slash_commands;
pub mod storage;
pub mod vault;
pub mod voice;
pub mod workflows;

/// The channels of one contract group that the core answers.
pub struct Group {
    /// The contract group: `IPC_ENDPOINTS.<name>`.
    pub name: &'static str,
    /// The request channels that `register` answers. Literal names: the coverage tool reads them from the source.
    pub requests: &'static [&'static str],
    /// The scoped requests of `requests` whose handlers route a call for another server themselves (through
    /// `context.services.servers()`); the shell refuses every other scoped call that is not for the local server.
    pub remote: &'static [&'static str],
    /// The events that the group sends to the renderer ([`Context::emit`], or `call.events` in a handler).
    pub events: &'static [&'static str],
    /// Registers the handlers of `requests` (and internal helpers, whose names are not contract channels).
    pub register: fn(&mut Registry, &Context),
}

/// Every group with a module, in the order of the contract. The groups of the shell (`dynamicIsland`, `agentDock`,
/// `browserDock`: `overlays/`; the SHELL-FEAT groups) and the done groups of `RENDERER_METHODS` (`explorer`, `velm`)
/// have none.
pub const GROUPS: &[&Group] = &[
    &app::GROUP,
    &maintenance::GROUP,
    &providers::GROUP,
    &provider_runtimes::GROUP,
    &voice::GROUP,
    &hidden_reload::GROUP,
    &computer_use::GROUP,
    &mac_automation::GROUP,
    &background_processes::GROUP,
    &leftover::GROUP,
    &slash_commands::GROUP,
    &skills::GROUP,
    &custom_providers::GROUP,
    &provider_detection::GROUP,
    &local_model_servers::GROUP,
    &acp_registry::GROUP,
    &custom_agents::GROUP,
    &provider_admin::GROUP,
    &messaging::GROUP,
    &host_admin::GROUP,
    &cloud_sync::GROUP,
    &live_pages::GROUP,
    &live_page_shares::GROUP,
    &github_connector::GROUP,
    &bitwarden_connector::GROUP,
    &password_managers::GROUP,
    &vault::GROUP,
    &one_password_connector::GROUP,
    &routine_feed::GROUP,
    &local_servers::GROUP,
    &marketplace_agents::GROUP,
    &agent_templates::GROUP,
    &auth::GROUP,
    &agent::GROUP,
    &agent_memories::GROUP,
    &shared_tables::GROUP,
    &agent_routines::GROUP,
    &channel_memories::GROUP,
    &channel_folders::GROUP,
    &channel_routines::GROUP,
    &workflows::GROUP,
    &crm::GROUP,
    &projects::GROUP,
    &routine_results::GROUP,
    &agent_attachments::GROUP,
    &agent_folders::GROUP,
    &agent_instructions::GROUP,
    &attachment_imports::GROUP,
    &browser::GROUP,
    &browser_input::GROUP,
    &servers::GROUP,
    &agent_admin::GROUP,
    &mcp_servers::GROUP,
    &storage::GROUP,
    &agent_import::GROUP,
    &instance_transfer::GROUP,
    &host::GROUP,
    &events::GROUP,
    &remote_desktop::GROUP,
    &replies::GROUP,
    &host_borrow::GROUP,
];

/// Sends an app event to the renderer windows (the Tauri shell's `codebot://ipc` event).
pub type Emit = Arc<dyn Fn(String, Value) + Send + Sync>;

type Stop = Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

/// The stop steps of the groups, run at the shutdown of the core in the order of their number (`TEARDOWN_ORDER` of
/// `src/main/application-services.ts`; equal numbers in the order they were added), one after the other, each with a
/// time limit of [`Teardown::STEP_LIMIT`].
#[derive(Clone, Default)]
pub struct Teardown(Arc<Mutex<Vec<(f64, &'static str, Stop)>>>);

impl Teardown {
    pub const STEP_LIMIT: Duration = Duration::from_secs(5);

    pub fn add(&self, order: f64, name: &'static str, stop: Stop) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push((order, name, stop));
    }

    /// Runs the steps once (later calls find none).
    pub async fn run(&self) {
        let mut steps = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        steps.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (order, name, stop) in steps {
            if tokio::time::timeout(Self::STEP_LIMIT, stop()).await.is_err() {
                tracing::warn!(order, name, "a stop step of the app channels took too long; the shutdown goes on");
            }
        }
    }

    pub fn len(&self) -> usize {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// What a group's `register` gets. Cheap to clone; keep a clone in the handlers that need it.
#[derive(Clone)]
pub struct Context {
    /// The app data folder (Electron's `userData`).
    pub user_data: PathBuf,
    /// The app's version (`package.json`), when the host gave it.
    pub app_version: Option<String>,
    /// The shared services: agent service, account, host, remote servers (`codebot_app_services`; not ready until
    /// their owners install them, so read them at each call).
    pub services: AppServices,
    /// The app's main database (`codebot.db` in the data folder; every area). `MainDb::call("db:...", ...)` in process.
    pub db: Arc<MainDb>,
    /// The app's preference files (`app_prefs`).
    pub preferences: Arc<AppPreferences>,
    /// The other services of the core: workspace, routine scheduler, messaging, WhatsApp, egress links, Velm.
    pub core: Background,
    emit: Emit,
    teardown: Teardown,
}

impl Context {
    pub fn new(
        user_data: PathBuf,
        app_version: Option<String>,
        db: Arc<MainDb>,
        preferences: Arc<AppPreferences>,
        core: Background,
        emit: Option<Emit>,
    ) -> Self {
        let services = core.services.clone();
        let teardown = core.teardown.clone();
        let emit =
            emit.unwrap_or_else(|| Arc::new(|event, _| tracing::debug!(event, "no renderer for this app event")));
        Self { user_data, app_version, services, db, preferences, core, emit, teardown }
    }

    /// Sends an app event to the renderer windows, outside of a call (a handler can also use `call.events`). Only
    /// events of a group's `events` (or of `RENDERER_EVENTS`) reach the renderer; another name is dropped with a
    /// warning.
    pub fn emit(&self, event: &str, payload: Value) {
        if crate::domain_endpoints::renderer_may_receive(event) {
            (self.emit)(event.to_owned(), payload);
        } else {
            tracing::warn!(event, "an app event that no group declares was not sent to the renderer");
        }
    }

    /// Adds a stop step for the shutdown of the core. `order`: the group's number in `TEARDOWN_ORDER` of
    /// `src/main/application-services.ts` (for example `remoteServers: 60`, `host: 90`, `centralAuth: 115`).
    pub fn on_shutdown<F, Fut>(&self, order: f64, name: &'static str, stop: F)
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.teardown.add(order, name, Box::new(move || Box::pin(stop())));
    }
}

/// Registers every group (the app only). A group whose request has the name of a method that is already registered
/// is skipped with an error in the log (a test fails first); a declared request that `register` did not register is
/// logged too.
pub fn register(registry: &mut Registry, context: &Context) {
    let mut registered: HashSet<String> = registry.methods().into_iter().collect();
    for group in GROUPS {
        if let Some(clash) = group.requests.iter().find(|channel| registered.contains(**channel)) {
            tracing::error!(
                group = group.name,
                channel = clash,
                "app channel group skipped: a method of this name exists"
            );
            continue;
        }
        (group.register)(registry, context);
        registered = registry.methods().into_iter().collect();
        for channel in group.requests.iter().filter(|channel| !registered.contains(**channel)) {
            tracing::error!(group = group.name, channel, "an app channel of the group's list was not registered");
        }
    }
}

/// True when a group answers the request channel `method` (the shell passes it to the core).
pub fn renderer_may_call(method: &str) -> bool {
    GROUPS.iter().any(|group| group.requests.contains(&method))
}

/// True when a group sends the event to the renderer.
pub fn renderer_may_receive(event: &str) -> bool {
    GROUPS.iter().any(|group| group.events.contains(&event))
}

/// True when the handler of the scoped channel routes a call for another server itself ([`Group::remote`]).
pub fn routes_remote(channel: &str) -> bool {
    GROUPS.iter().any(|group| group.remote.contains(&channel))
}

/// The group of a channel name, by the module lists.
pub fn group_of(channel: &str) -> Option<&'static Group> {
    GROUPS.iter().copied().find(|group| group.requests.contains(&channel) || group.events.contains(&channel))
}

#[cfg(test)]
mod tests;
