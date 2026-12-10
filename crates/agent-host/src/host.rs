//! [`AgentHost`]: the state that the agent channels share, the part of `AgentService` that its handlers reach.
//!
//! One host per app process. The core makes it when it knows the app data folder (the Tauri app); it is idle until
//! the first agent call.
use crate::agent_thread::AgentThread;
use crate::error::{AgentError, AgentResult};
use crate::ports::AgentPorts;
use codebot_runtime::host_ports::{HostCall, NativeHost};
use codebot_app_services::AppServices;
use codebot_bridge::server::{Call, EventSink};
use codebot_db::endpoints::MainDb;
use codebot_db::store::CodeBotDb;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError, Weak};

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

/// `teamStore.configured ? teamStore.getOwnerMemberId() : null`.
pub type OwnerMemberId = Box<dyn Fn() -> Option<String> + Send + Sync>;

/// Calls from the host into the app shell. The defaults do nothing (tests, and a shell without the feature).
pub struct HostHooks {
    pub close_chat_notifications: CloseChatNotifications,
    /// The owner of the team, for the events of one member (default: no team).
    pub owner_member_id: OwnerMemberId,
}

impl Default for HostHooks {
    fn default() -> Self {
        Self { close_chat_notifications: Box::new(|_, _| {}), owner_member_id: Box::new(|| None) }
    }
}

/// `OWNER_LEFTOVER_KEY` (`src/main/leftover-limits/leftover-host.ts`).
pub const OWNER_LEFTOVER_KEY: &str = "owner";

/// A part's look at each agent event before it is sent (`#emit` of agent-service.ts).
pub type EventObserver = Arc<dyn Fn(&Arc<AgentHost>, &Value) + Send + Sync>;
/// A part that takes an agent event as its own (true: the event is not sent: `channels.event`, `messaging.event`,
/// `tasks.event`).
pub type EventInterceptor = Arc<dyn Fn(&Arc<AgentHost>, &Value) -> bool + Send + Sync>;

/// The stages of `#emit`, each in the order the parts registered (the host setup registers them in the TS order).
#[derive(Default, Clone)]
struct EmitStages {
    before: Vec<EventObserver>,
    intercept: Vec<EventInterceptor>,
    after: Vec<EventObserver>,
}

pub struct AgentHost {
    config: AgentHostConfig,
    hooks: HostHooks,
    /// The renderer connection (the event sink of the newest renderer call).
    events: Arc<Mutex<Option<EventSink>>>,
    /// `agent:event` payloads in the order they were emitted; one task on the agent thread sends them.
    outbox: tokio::sync::mpsc::UnboundedSender<Value>,
    /// The stages of `#emit`.
    stages: std::sync::RwLock<EmitStages>,
    /// The answers to the engines' port calls (each part registers its own).
    ports: Arc<AgentPorts>,
    /// Where the state of the service changes ([`crate::agent_thread`]).
    thread: AgentThread,
    /// The live conversation snapshots (RT-WIRE3, [`crate::conversation`]).
    conversation: crate::conversation::Conversation,
    /// The prompts, approvals and browser takeovers (AGENT-ATTN, [`crate::attention`]).
    attention: crate::attention::Attention,
    /// The redaction registry and the MCP probe and sign-in state (AGENT-ATTN, [`crate::service_parts`]).
    parts: crate::service_parts::Parts,
    /// The agent store (AGENT-STORE, [`crate::store`]): made here, started at its first use ([`AgentHost::store`]).
    store: Arc<crate::store::AgentStore>,
    /// The runtime engines (RT-WIRE3, [`crate::engines`]): made at their first use.
    engines: crate::engines::HostEngines,
    /// `#stopping`: the service is stopping (`stop()` started).
    stopping: std::sync::atomic::AtomicBool,
    /// `#mcp.redact` (`redactMcpValues` with the MCP gateway's secret values): the MCP part sets it.
    mcp_redactor: std::sync::OnceLock<Box<dyn Fn(&str) -> String + Send + Sync>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl AgentHost {
    pub fn new(config: AgentHostConfig) -> Arc<Self> {
        Self::with_hooks(config, HostHooks::default())
    }

    pub fn with_hooks(config: AgentHostConfig, hooks: HostHooks) -> Arc<Self> {
        let events: Arc<Mutex<Option<EventSink>>> = Arc::default();
        let (outbox, sent) = tokio::sync::mpsc::unbounded_channel();
        let thread = AgentThread::start();
        let sink = Arc::clone(&events);
        thread.spawn(move || send_agent_events(sent, sink));
        let store = Arc::new(crate::store::AgentStore::new(crate::store::StoreConfig {
            user_data: config.user_data.clone(),
            codebot_root: config.home.join("CodeBot"),
            app_version: config.app_version.clone(),
            db: Arc::clone(&config.db),
        }));
        let host = Arc::new(Self {
            config,
            hooks,
            events,
            outbox,
            stages: std::sync::RwLock::default(),
            ports: AgentPorts::new(),
            thread,
            conversation: crate::conversation::Conversation::default(),
            attention: crate::attention::Attention::default(),
            parts: crate::service_parts::Parts::default(),
            store,
            engines: crate::engines::HostEngines::new(),
            stopping: std::sync::atomic::AtomicBool::new(false),
            mcp_redactor: std::sync::OnceLock::new(),
        });
        crate::install_parts(&host);
        host
    }

    /// The runtime engines of the host, made at the first call (see [`crate::engines`]).
    pub fn engines(self: &Arc<Self>) -> AgentResult<Arc<codebot_runtime::host_ports::engines::Engines>> {
        self.engines.get(self)
    }

    /// One engine request (`runtime:turns.handleNotification`, ...): it runs on the engines' runtime, and its port
    /// calls come back to the agent thread.
    pub async fn engine_call(
        self: &Arc<Self>,
        method: &str,
        params: Value,
    ) -> Result<Value, codebot_runtime::host_ports::engines::EngineError> {
        self.engines.call(self, method, params).await
    }

    /// `#stopping`.
    pub fn is_stopping(&self) -> bool {
        self.stopping.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Sets `#stopping` (at the start and the end of `stop()`).
    pub fn set_stopping(&self, stopping: bool) {
        self.stopping.store(stopping, std::sync::atomic::Ordering::SeqCst);
    }

    /// Sets `#mcp.redact` (once, at the host setup, by the MCP part).
    pub fn set_mcp_redactor(&self, redact: Box<dyn Fn(&str) -> String + Send + Sync>) {
        if self.mcp_redactor.set(redact).is_err() {
            tracing::warn!("The MCP redaction was already set.");
        }
    }

    /// `#mcp.redact(text)`: the text without the MCP gateway's secret values. Before the MCP part sets it, the
    /// gateway has no secret values, so the text stays as it is.
    pub fn redact_mcp(&self, text: &str) -> String {
        match self.mcp_redactor.get() {
            Some(redact) => redact(text),
            None => text.to_string(),
        }
    }

    /// `#emitError(code, error, agentId, context, link)`: reports the failure (the service event `failure`, the log)
    /// and sends the `error` event with the redacted message.
    pub fn emit_error(
        self: &Arc<Self>,
        code: &str,
        error: &ReportedError,
        agent_id: Option<&str>,
        context: Option<&Map<String, Value>>,
        link: Option<&str>,
    ) {
        let message = self.report_failure(code, error, agent_id, context);
        let mut event = Map::new();
        event.insert("type".into(), json!("error"));
        if let Some(agent_id) = agent_id {
            event.insert("agentId".into(), json!(agent_id));
        }
        event.insert("code".into(), json!(code));
        event.insert("message".into(), json!(message));
        for key in ["provider", "model"] {
            if let Some(value) = context.and_then(|context| context.get(key)).filter(|value| truthy(value)) {
                event.insert(key.into(), value.clone());
            }
        }
        if let Some(link) = link.filter(|link| !link.is_empty()) {
            event.insert("link".into(), json!(link));
        }
        self.emit(Value::Object(event));
    }

    /// `#reportFailure(code, error, agentId, context)`: the service event `failure` (`{...context, code, agentId,
    /// causeCode}`), a warning in the log, and the redacted message.
    pub fn report_failure(
        &self,
        code: &str,
        error: &ReportedError,
        agent_id: Option<&str>,
        context: Option<&Map<String, Value>>,
    ) -> String {
        let cause_code = match context.and_then(|context| context.get("causeCode")).filter(|value| !value.is_null()) {
            Some(cause) => cause.clone(),
            None => json!(codebot_runtime::turn_lifecycle::causes::classify_failure(error.record.as_ref(), &error.message)),
        };
        let mut failure = context.cloned().unwrap_or_default();
        failure.insert("code".into(), json!(code));
        if let Some(agent_id) = agent_id {
            failure.insert("agentId".into(), json!(agent_id));
        }
        failure.insert("causeCode".into(), cause_code.clone());
        self.config.services.agent_events().publish(FAILURE_EVENT, &json!([Value::Object(failure)]));
        let message = self.redact_mcp(&error.message);
        let field = |key: &str| context.and_then(|context| context.get(key)).cloned().unwrap_or(Value::Null);
        tracing::warn!(
            code,
            agent_id = agent_id.unwrap_or_default(),
            provider = %field("provider"),
            model = %field("model"),
            turn_id = %field("turnId"),
            cause_code = %cause_code,
            message = %message.chars().take(DIAGNOSTIC_TEXT_LIMIT).collect::<String>(),
            "An agent error was reported."
        );
        message
    }

    /// The prompts, approvals and browser takeovers (AGENT-ATTN).
    pub fn attention(&self) -> &crate::attention::Attention {
        &self.attention
    }

    /// The agent store, started: `initialize` runs at the first call (call it on the agent thread) and its outcome
    /// stays, as at the TypeScript app's start.
    pub fn store(&self) -> AgentResult<Arc<crate::store::AgentStore>> {
        self.store.ready()?;
        Ok(Arc::clone(&self.store))
    }

    /// The agent store before its start, for the parts that connect to it at the host setup ([`crate::install_parts`]).
    pub(crate) fn unstarted_store(&self) -> &Arc<crate::store::AgentStore> {
        &self.store
    }

    /// The state of AGENT-ATTN's AgentService parts.
    pub fn parts(&self) -> &crate::service_parts::Parts {
        &self.parts
    }

    /// Runs `work` on the agent thread ([`crate::agent_thread`]): every channel handler that reads or changes the state
    /// of the service. The future may wait; other jobs run meanwhile, as other handlers do in Electron.
    pub async fn run<T, F, Fut>(self: &Arc<Self>, work: F) -> AgentResult<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<AgentHost>) -> Fut + Send + 'static,
        Fut: Future<Output = T> + 'static,
    {
        let host = Arc::clone(self);
        self.thread.run(move || work(host)).await
    }

    /// Runs synchronous `work` on the agent thread from a thread that may block, and waits (at once on the agent thread).
    pub fn run_blocking<T, F>(self: &Arc<Self>, work: F) -> AgentResult<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<AgentHost>) -> T + Send + 'static,
    {
        let host = Arc::clone(self);
        self.thread.run_blocking(move || work(host))
    }

    /// Runs `work`, a future, on the agent thread from a thread that may block, and waits for its result (an engine's port
    /// call whose answer waits). Fails on the agent thread.
    pub fn run_wait<T, F, Fut>(self: &Arc<Self>, work: F) -> AgentResult<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<AgentHost>) -> Fut + Send + 'static,
        Fut: Future<Output = T> + 'static,
    {
        let host = Arc::clone(self);
        self.thread.run_wait(move || work(host))
    }

    /// Sends `work` to the agent thread without waiting.
    pub fn spawn<F, Fut>(self: &Arc<Self>, work: F) -> bool
    where
        F: FnOnce(Arc<AgentHost>) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + 'static,
    {
        let host = Arc::clone(self);
        self.thread.spawn(move || work(host))
    }

    /// True on the agent thread.
    pub fn on_agent_thread(&self) -> bool {
        self.thread.is_current()
    }

    /// The engines' side of the ports ([`NativeHost`] for `HostLink::attach_native`): each call is answered on the
    /// agent thread by [`AgentPorts`].
    pub fn native_host(self: &Arc<Self>) -> Arc<dyn NativeHost> {
        Arc::new(HostPorts(Arc::downgrade(self)))
    }

    /// The live conversation snapshots (`ConversationRuntime`).
    pub fn conversation(&self) -> &crate::conversation::Conversation {
        &self.conversation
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

    /// Adds a stage that sees each event before it is sent (`recordAgentRestartActivity`, the usage pools, live voice,
    /// the steer after a turn start, the browser's running turns).
    pub fn observe_events_before(&self, observer: impl Fn(&Arc<AgentHost>, &Value) + Send + Sync + 'static) {
        self.change_stages(|stages| stages.before.push(Arc::new(observer)));
    }

    /// Adds a stage that may take an event as its own (`channels.event`, `messaging.event`, `tasks.event`).
    pub fn intercept_events(&self, interceptor: impl Fn(&Arc<AgentHost>, &Value) -> bool + Send + Sync + 'static) {
        self.change_stages(|stages| stages.intercept.push(Arc::new(interceptor)));
    }

    /// Adds a stage that sees each sent event after the listeners (`#providerStatusChanged` and the slash commands of
    /// a `status` event).
    pub fn observe_events_after(&self, observer: impl Fn(&Arc<AgentHost>, &Value) + Send + Sync + 'static) {
        self.change_stages(|stages| stages.after.push(Arc::new(observer)));
    }

    fn change_stages(&self, change: impl FnOnce(&mut EmitStages)) {
        change(&mut self.stages.write().unwrap_or_else(PoisonError::into_inner));
    }

    /// `#emit(event, memberId)` of `AgentService`, synchronous as in TypeScript: the stages before, then a part may
    /// take the event; else `this.emit("event", event, memberId)`: the listeners of the service (args
    /// `[event, memberId?]` on [`AppServices::agent_events`]) and `agent:event` to the renderer with the payload
    /// `{ serverId: "local", event }` (`ScopedAgentEvent`; not a leftover reminder of another member:
    /// `leftoverEventForLocal`); then the stages after. The renderer gets the events in the order of the calls.
    /// False when the event was not sent to a renderer (taken by a part, or no renderer is connected: Electron then
    /// sends to no window and keeps nothing).
    pub fn emit_event(self: &Arc<Self>, event: Value, member_id: Option<&str>) -> bool {
        // A copy of the lists, so a stage may emit again.
        let stages = self.stages.read().unwrap_or_else(PoisonError::into_inner).clone();
        for observer in &stages.before {
            observer(self, &event);
        }
        if stages.intercept.iter().any(|intercept| intercept(self, &event)) {
            return false;
        }
        let args = match member_id {
            Some(member) => json!([event, member]),
            None => json!([event]),
        };
        self.config.services.agent_events().publish(SERVICE_EVENT, &args);
        let sent = self.leftover_event_for_local(&event, member_id)
            && lock(&self.events).is_some()
            && self.outbox.send(json!({ "serverId": LOCAL_SERVER_ID, "event": event })).is_ok();
        for observer in &stages.after {
            observer(self, &event);
        }
        sent
    }

    /// `leftoverEventForLocal(event, memberId, ownerMemberId)`.
    fn leftover_event_for_local(&self, event: &Value, member_id: Option<&str>) -> bool {
        event.get("type").and_then(Value::as_str) != Some("leftover-reminder")
            || member_id.is_none_or(|member| {
                member == OWNER_LEFTOVER_KEY || Some(member) == (self.hooks.owner_member_id)().as_deref()
            })
    }

    /// [`AgentHost::emit_event`] with no member.
    pub fn emit(self: &Arc<Self>, event: Value) -> bool {
        self.emit_event(event, None)
    }

    /// [`AgentHost::emit`] for async callers.
    pub async fn emit_agent_event(self: &Arc<Self>, event: Value) -> bool {
        self.emit(event)
    }

    /// `closeChatNotifications(serverId, chat)`.
    pub fn close_chat_notifications(&self, server_id: &str, chat: &NotificationChat) {
        (self.hooks.close_chat_notifications)(server_id, chat);
    }
}

/// [`NativeHost`] of a host: the port calls and events of the engines, answered on the agent thread.
/// The service event of a reported failure (`this.emit("failure", ...)`).
pub const FAILURE_EVENT: &str = "failure";

/// `DIAGNOSTIC_TEXT_LIMIT` of `shortenDiagnostic`.
const DIAGNOSTIC_TEXT_LIMIT: usize = 2_000;

/// A JavaScript truthy value (for the optional fields that TypeScript copies with `context?.x ? ... : {}`).
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(on) => *on,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0 && !number.is_nan()),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// The `error` of `#emitError` and `#reportFailure`: the text TypeScript reports (`error.message` of an `Error`, else
/// `String(error)`), and the value that `classifyFailure` reads (`None` for a thrown text).
#[derive(Debug, Clone, PartialEq)]
pub struct ReportedError {
    pub message: String,
    pub record: Option<Value>,
}

impl ReportedError {
    /// An `Error` with `message` (and the `code` of a Node error, such as `ENOENT`).
    pub fn error(message: impl Into<String>, code: Option<&str>) -> Self {
        let message = message.into();
        let mut record = Map::new();
        record.insert("message".into(), json!(message));
        if let Some(code) = code {
            record.insert("code".into(), json!(code));
        }
        Self { message, record: Some(Value::Object(record)) }
    }

    /// A thrown text.
    pub fn text(message: impl Into<String>) -> Self {
        Self { message: message.into(), record: None }
    }
}

impl From<&AgentError> for ReportedError {
    fn from(error: &AgentError) -> Self {
        Self::error(error.message.clone(), None)
    }
}

struct HostPorts(Weak<AgentHost>);

impl NativeHost for HostPorts {
    fn call(&self, call: &HostCall) -> Result<Value, String> {
        let host = self.0.upgrade().ok_or_else(|| AgentError::text("error.app.notReady").message)?;
        if host.on_agent_thread() {
            return NativeHost::call(host.ports().as_ref(), call);
        }
        let call = call.clone();
        host.run_wait(move |host| async move {
            let answer = host.ports().handle_async(&call).await;
            crate::ports::log_missing_port(&call, &answer);
            answer
        })
        .map_err(|error| error.message)?
    }

    fn notify(&self, event: &'static str, payload: &Value) -> bool {
        let Some(host) = self.0.upgrade() else { return false };
        let payload = payload.clone();
        host.run_blocking(move |host| host.ports().notify(event, &payload)).unwrap_or(false)
    }
}

/// The task that sends `agent:event` to the renderer, one event after the other.
async fn send_agent_events(mut sent: tokio::sync::mpsc::UnboundedReceiver<Value>, sink: Arc<Mutex<Option<EventSink>>>) {
    while let Some(payload) = sent.recv().await {
        let target = lock(&sink).clone();
        if let Some(target) = target {
            target.emit(AGENT_EVENT, payload).await;
        }
    }
}
