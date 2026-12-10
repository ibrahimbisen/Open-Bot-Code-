//! The app channels of projects, workflows, routine results and the routine feed for an app without a TypeScript main
//! process (the Tauri shell): the local branch of `project-handlers.ts`, `workflow-handlers.ts`,
//! `routine-result-handlers.ts` and `routine-feed-handlers.ts`, with Electron's results, error texts and references,
//! events and their order, and stored data.
//!
//! The core makes one [`WorkflowApp`] when it knows the app data folder and calls [`register`]. Each channel module
//! exports `METHODS` (the renderer channels it answers) and `EVENTS`; [`renderer_may_call`] and
//! [`renderer_may_receive`] are their union. Internal methods (for the shell's dialogs) start with `workflows:app.`.
//!
//! The other services (agent service, host) come from `codebot_app_services::AppServices` at each call.
pub mod agents;
pub mod contracts;
pub mod db;
pub mod fail;
pub mod files;
pub mod js;
pub mod projects;
pub mod text;

use agents::ServiceAgents;
use codebot_app_services::AppServices;
use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::{Call, EventSink, Registry};
use codebot_db::endpoints::MainDb;
use db::Database;
use fail::{Failure, Outcome};
use projects::service::{ProjectService, SharedProjects};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

const MODULES: &[&[&str]] = &[projects::METHODS];
const EVENT_MODULES: &[&[&str]] = &[projects::EVENTS];
const INTERNAL: &[&str] = &[projects::FOLDER_DIALOG, projects::CHECK_FOLDER];

/// Every app channel of this crate.
pub fn renderer_methods() -> impl Iterator<Item = &'static str> {
    MODULES.iter().flat_map(|methods| methods.iter().copied())
}

/// Every app event of this crate.
pub fn renderer_events() -> impl Iterator<Item = &'static str> {
    EVENT_MODULES.iter().flat_map(|events| events.iter().copied())
}

/// True when this crate answers the app channel `method` (the Tauri shell's allow-list).
pub fn renderer_may_call(method: &str) -> bool {
    renderer_methods().any(|name| name == method)
}

/// True when `event` is an app event of this crate.
pub fn renderer_may_receive(event: &str) -> bool {
    renderer_events().any(|name| name == event)
}

pub struct WorkflowAppConfig {
    /// The app data folder (`app.getPath("userData")`).
    pub user_data: PathBuf,
    /// The app version, for the first open of `codebot.db`.
    pub app_version: Option<String>,
    /// The one database of the process.
    pub db: Arc<MainDb>,
    pub services: AppServices,
}

pub struct WorkflowApp {
    db: Database,
    agents: Arc<ServiceAgents>,
    shared: Arc<RwLock<SharedProjects>>,
    projects: Mutex<Option<ProjectService>>,
    sink: Mutex<Option<EventSink>>,
    runtime: tokio::runtime::Handle,
    wake_pending: AtomicBool,
    stopped: AtomicBool,
}

/// What other services read from the projects without waiting for a project call (`project-context.ts`).
#[derive(Clone)]
pub struct ProjectContexts {
    shared: Arc<RwLock<SharedProjects>>,
    db: Database,
}

impl ProjectContexts {
    fn read<T>(&self, work: impl FnOnce(&SharedProjects) -> T) -> T {
        work(&self.shared.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// `agentProjectContext(agentId)`: `{ projectId, projectName, mainFolder, workspace, folders, accessLevel,
    /// replyRule, instructions }` of the agent's project, or none.
    pub fn agent_project_context(&self, agent_id: &str) -> Option<Value> {
        self.read(|shared| shared.context_of(agent_id))
    }

    /// `chatRuntime(agentId, taskId)`: the runtime chosen for a project chat, or `null`.
    pub fn chat_runtime(&self, agent_id: &str, task_id: &str) -> Value {
        let queries = projects::queries::ProjectChatQueries::new(self.db.clone());
        queries.chat(agent_id, task_id).ok().flatten().map_or(Value::Null, |row| row.settings.runtime)
    }

    /// `projectProviderUse.block(agentId, provider, accountId)`: the refusal text when the agent's project turns the
    /// provider or the account off. `globally_on` is `providerGloballyOn(provider)` of the caller.
    pub fn provider_block(&self, agent_id: &str, provider: &str, account_id: Option<&str>, globally_on: bool) -> Option<String> {
        self.read(|shared| shared.provider_block(agent_id, provider, account_id, globally_on))
    }

    /// `projectProviderUse.forcesOn(agentId, provider)`.
    pub fn forces_on(&self, agent_id: &str, provider: &str) -> bool {
        self.read(|shared| shared.forces_on(agent_id, provider))
    }

    /// `projectProviderUse.accountOn(agentId, provider, accountId)`.
    pub fn account_on(&self, agent_id: &str, provider: &str, account_id: Option<&str>) -> bool {
        self.read(|shared| shared.account_on(agent_id, provider, account_id))
    }
}

type Emitted = Vec<(&'static str, Value)>;

impl WorkflowApp {
    /// Must be called inside a tokio runtime. Nothing opens before the first call.
    pub fn new(config: WorkflowAppConfig) -> Arc<Self> {
        let db = Database::new(config.db, config.user_data.clone(), config.app_version);
        let app = Arc::new(Self {
            shared: ProjectService::shared_state(&config.user_data),
            db,
            agents: Arc::new(ServiceAgents::new(config.services)),
            projects: Mutex::new(None),
            sink: Mutex::new(None),
            runtime: tokio::runtime::Handle::current(),
            wake_pending: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&app);
        app.agents.set_wake(Arc::new(move || {
            if let Some(app) = weak.upgrade() {
                app.schedule_wake();
            }
        }));
        app
    }

    pub fn project_contexts(&self) -> ProjectContexts {
        ProjectContexts { shared: Arc::clone(&self.shared), db: self.db.clone() }
    }

    /// `projects.stop()` (teardown): no more agent events are handled.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    fn remember_sink(&self, sink: &EventSink) {
        *self.sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(sink.clone());
    }

    /// Runs `work` on the project service (made and started at the first call). Blocks: call it on a blocking thread.
    fn with_projects<T>(&self, work: impl FnOnce(&mut ProjectService) -> Outcome<T>) -> (Outcome<T>, Emitted, bool) {
        let mut slot = self.projects.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            let made = self.db.open().and_then(|()| {
                ProjectService::new(self.db.clone(), Arc::clone(&self.agents) as _, Arc::clone(&self.shared))
            });
            match made {
                Ok(service) => *slot = Some(service),
                Err(error) => return (Err(error), Vec::new(), false),
            }
        }
        let Some(service) = slot.as_mut() else {
            return (Err(Failure::text(text::text("error.app.notReady"))), Vec::new(), false);
        };
        let result = service.ensure_started().and_then(|()| work(service));
        let settle = service.has_settles();
        (result, service.take_events(), settle)
    }

    fn schedule_wake(self: &Arc<Self>) {
        if self.stopped.load(Ordering::SeqCst) || self.wake_pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let weak: Weak<Self> = Arc::downgrade(self);
        self.runtime.spawn(async move {
            let Some(app) = weak.upgrade() else { return };
            let worker = Arc::clone(&app);
            let woke = tokio::task::spawn_blocking(move || {
                worker.wake_pending.store(false, Ordering::SeqCst);
                let mut slot = worker.projects.lock().unwrap_or_else(PoisonError::into_inner);
                let Some(service) = slot.as_mut() else { return Vec::new() };
                service.wake();
                service.take_events()
            })
            .await
            .unwrap_or_default();
            app.emit(woke).await;
        });
    }

    async fn emit(&self, events: Emitted) {
        if events.is_empty() {
            return;
        }
        let sink = self.sink.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(sink) = sink {
            for (name, payload) in events {
                sink.emit(name, payload).await;
            }
        }
    }
}

fn rpc_error(failure: Failure) -> RpcError {
    failure.into()
}

/// Registers every app channel of [`renderer_methods`] and the internal methods of the shell.
pub fn register(registry: &mut Registry, app: &Arc<WorkflowApp>) {
    for method in projects::METHODS.iter().chain(INTERNAL) {
        let app = Arc::clone(app);
        registry.register(method, move |call: Call| {
            let app = Arc::clone(&app);
            async move {
                app.remember_sink(&call.events);
                let worker = Arc::clone(&app);
                let (channel, params) = (call.method.clone(), call.params);
                let ran = tokio::task::spawn_blocking(move || {
                    worker.with_projects(|service| projects::call(service, &channel, &params))
                })
                .await;
                let (result, events, settle) = ran.map_err(|error| RpcError::internal(error.to_string()))?;
                for (name, payload) in events {
                    call.events.emit(name, payload).await;
                }
                if settle {
                    app.schedule_wake();
                }
                result.map_err(rpc_error)
            }
        });
    }
}
