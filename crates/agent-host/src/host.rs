//! [`AgentHost`]: the state that the agent channels share, the part of `AgentService` that its handlers reach.
//!
//! One host per app process. The core makes it when it knows the app data folder (the Tauri app); it is idle until
//! the first agent call.
use crate::error::{AgentError, AgentResult};
use crate::ports::AgentPorts;
use codebot_app_services::AppServices;
use codebot_bridge::server::{Call, EventSink};
use codebot_db::endpoints::MainDb;
use codebot_db::store::CodeBotDb;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// The app event of the agent service (`IPC_ENDPOINTS.agent.scopedEvent`, payload `ScopedAgentEvent`).
pub const AGENT_EVENT: &str = "agent:event";
/// `LOCAL_SERVER_ID`: the server of this app.
pub const LOCAL_SERVER_ID: &str = "local";
/// The name of an agent event among `AgentServiceEvents` (`service.on("event", ...)`).
pub const SERVICE_EVENT: &str = "event";

/// What the host needs from its app.
pub struct AgentHostConfig {
    /// `app.getPath("userData")`.
    pub user_data: PathBuf,
    /// `os.homedir()`: the CodeBot folder (`~/CodeBot`) is under it.
    pub home: PathBuf,
    /// `app.getVersion()`: written into the database's migration records.
    pub app_version: String,
    /// The app database of the core (`db_endpoints::register_db`), shared with the runtime's data ports.
    pub db: Arc<MainDb>,
    /// The shared services of the app: the host reads the others (account, host, remote servers) at each call, and
    /// publishes its `AgentServiceEvents` on [`AppServices::agent_events`].
    pub services: AppServices,
}

/// A chat whose notifications the app closes (`NotificationChat`).
#[derive(Debug, Clone, PartialEq)]
pub enum NotificationChat {
    Agent(String),
    Channel(String),
}

/// `closeChatNotifications(serverId, chat)` of the notification feature (SHELL-FEAT).
pub type CloseChatNotifications = Box<dyn Fn(&str, &NotificationChat) + Send + Sync>;

/// Calls from the host into the app shell. The defaults do nothing (tests, and a shell without the feature).
pub struct HostHooks {
    pub close_chat_notifications: CloseChatNotifications,
}

impl Default for HostHooks {
    fn default() -> Self {
        Self { close_chat_notifications: Box::new(|_, _| {}) }
    }
}

pub struct AgentHost {
    config: AgentHostConfig,
    hooks: HostHooks,
    events: Mutex<Option<EventSink>>,
    /// The answers to the engines' port calls (each part registers its own).
    ports: Arc<AgentPorts>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl AgentHost {
    pub fn new(config: AgentHostConfig) -> Arc<Self> {
        Self::with_hooks(config, HostHooks::default())
    }

    pub fn with_hooks(config: AgentHostConfig, hooks: HostHooks) -> Arc<Self> {
        Arc::new(Self { config, hooks, events: Mutex::new(None), ports: AgentPorts::new() })
    }

    /// The native port host of the engines: a part registers its answers with [`AgentPorts::answer`].
    pub fn ports(&self) -> &Arc<AgentPorts> {
        &self.ports
    }

    /// The app data folder (`app.getPath("userData")`).
    pub fn user_data(&self) -> &Path {
        &self.config.user_data
    }

    /// The user's home folder (`os.homedir()`).
    pub fn home(&self) -> &Path {
        &self.config.home
    }

    pub fn app_version(&self) -> &str {
        &self.config.app_version
    }

    /// The shared app database handle.
    pub fn main_db(&self) -> &Arc<MainDb> {
        &self.config.db
    }

    /// The shared services of the app.
    pub fn services(&self) -> &AppServices {
        &self.config.services
    }

    /// Runs `work` on the open app database. The first call opens it (`db:init` with this app's folder and version),
    /// as `CodeBotDatabase.initialize` does at the agent store's start. Blocking: call it from a blocking thread.
    pub fn with_db<T>(&self, work: impl FnOnce(&CodeBotDb) -> T) -> AgentResult<T> {
        let init = json!({
            "userData": self.config.user_data.display().to_string(),
            "appVersion": self.config.app_version,
        });
        self.config.db.call("db:init", &init).map_err(|error| AgentError::new(error.message))?;
        self.config.db.with_db(work).ok_or_else(|| AgentError::new("The database is not open."))
    }

    /// Keeps the event sink of a renderer call: the host sends its events there (the core has one client).
    pub fn remember(&self, call: &Call) {
        *lock(&self.events) = Some(call.events.clone());
    }

    /// `this.emit("event", event)` of `AgentService`: first the listeners of the service (`AgentServiceEvents.event`,
    /// args `[event]`, on [`AppServices::agent_events`]), then `agent:event` to the renderer with the payload
    /// `{ serverId: "local", event }` (`ScopedAgentEvent`). False when no renderer is connected yet.
    pub async fn emit_agent_event(&self, event: Value) -> bool {
        self.config.services.agent_events().publish(SERVICE_EVENT, &json!([event]));
        let sink = lock(&self.events).clone();
        match sink {
            Some(sink) => sink.emit(AGENT_EVENT, json!({ "serverId": LOCAL_SERVER_ID, "event": event })).await,
            None => false,
        }
    }

    /// The same from a blocking thread (an engine request, a database task).
    pub fn emit_agent_event_blocking(&self, handle: &tokio::runtime::Handle, event: Value) -> bool {
        handle.block_on(self.emit_agent_event(event))
    }

    /// `closeChatNotifications(serverId, chat)`.
    pub fn close_chat_notifications(&self, server_id: &str, chat: &NotificationChat) {
        (self.hooks.close_chat_notifications)(server_id, chat);
    }
}
