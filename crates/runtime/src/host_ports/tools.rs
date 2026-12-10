//! `runtime:tools.*`: the CodeBot tool router ([`crate::tools`]) for the app's `item/tool/call` requests (app part
//! `tools`).
//!
//! - `runtime:tools.list` → `{tools}`: the tools Rust answers. The app sends only these and keeps its own path for
//!   every other tool. The list does not change while the sidecar runs (the Velm tools are in it only while
//!   `CODEBOT_VELM` is on).
//! - `runtime:tools.call {id, call, agentId, gate, sidebar, tables}`: one call of the `codebot` namespace, after the
//!   gates the app runs first (the deferred-tool resolution, the advanced features, the history tools). `call` is the
//!   `DynamicToolCallParams`, `agentId` is `conversation.agentForThread(call.threadId)` and `gate` the switches
//!   (`{features, browser}`), both read by the app when it sends the call. `sidebar` and `tables` say if the app has
//!   the sidebar layout store and the shared tables (`AgentSidebar | null`, `AgentTables | null`). The reply:
//!   `{outcome: "answer", answer} | {outcome: "notHandled"} | {outcome: "error", message} | {outcome: "cancelled"}`,
//!   with `remembered` (the `#rememberToolFailure(threadId, tool, answer)` calls, `{threadId, tool, answer}`, that the
//!   app runs in this order before it answers the provider) and `hostCalls`. `message` is the text of the JSON-RPC
//!   error (`String(error)`) for a failure that the TypeScript lets escape.
//! - `runtime:tools.cancel {id}`: the provider stopped waiting (`request.signal`). Only the tools that the TypeScript
//!   races against `requestAborted` end early (see `NetRouter::call`); the others run to their end.
//! - `runtime:tools.stats`.
//!
//! Order: the network router ([`NetRouter`], async) first, then the sync [`Router`], as `tools/net/mod.rs` says. The
//! handlers: the Velm tools (network), then the sidebar tools and the data tools (sync, in the order of the TypeScript
//! chain). Their ports are host calls of scope `tools`:
//!
//! | Port | Answer |
//! | --- | --- |
//! | `conversation.agentForThread [threadId]` | for a thread other than the call's |
//! | `hooks.redactMcp [text]`, `hooks.redactMcpForAgent [text]`, `logging.redactText [text]` | the text |
//! | `velm.fromRemoteMember [agentId, turnId]`, `velm.visibleToMembers [agentId]`, `velm.externalOrChannel [agentId, threadId]` | a boolean |
//! | `sidebar.getSnapshot []`, `sidebar.mutate [action, knownIds]` | the layout |
//! | `ids.agents []`, `ids.channels []` | the ids |
//! | `tables.list []`, `tables.query [sql, params]`, `tables.execute [agentId, sql, params]`, `tables.remove [agentId, name]` | `{ok, value}` or `{ok: false, message}`; a failed operation is the error `String(error)` |
//!
//! Threads: each call runs on its own blocking thread, and the network router runs there under `Handle::block_on`. A
//! port waits for its host answer on a std channel while a runtime task makes the host call (a nested `block_on` would
//! panic). Tool calls take no engine lock, so they run in parallel with each other and with the engines.
//!
//! A port whose trait method cannot report a failure (the router hosts, the Velm guard, the sidebar snapshot and ids)
//! keeps the failure. From then on every port of the call fails at once without a host call, so nothing is written
//! after it, and the call ends with that failure as its error. The Velm guard refuses while it has no answer.
use super::engines::EngineError;
use super::{HostCall, HostError, HostLink};
use crate::tool_catalog::Gate;
use crate::tools::data::{AgentTables, Check, DataTools};
use crate::tools::net::velm::{VelmGuard, VelmRun, VelmTools};
use crate::tools::net::{NetHandler, NetOutcome, NetRouter, NetRouterHost};
use crate::tools::router::{Outcome, Router, RouterHost};
use crate::tools::sidebar::{AgentSidebar, SidebarTools};
use crate::tools::{Handler, ToolCall};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

/// The port scope of the tool calls.
pub const TOOLS_SCOPE: &str = "tools";
/// Cancellations that came before their call; the oldest are dropped past this number.
const EARLY_CANCEL_LIMIT: usize = 256;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What the app has (`sidebar`, `tables` of `runtime:tools.call`).
#[derive(Debug, Clone, Copy, Default)]
struct Have {
    sidebar: bool,
    tables: bool,
}

#[derive(Default)]
struct ToolStats {
    calls: u64,
    answered: u64,
    not_handled: u64,
    errors: u64,
    cancelled: u64,
    port_failures: u64,
    host_calls: u64,
}

/// The tool router endpoints of one sidecar.
pub struct ToolsEngine {
    link: Arc<HostLink>,
    handle: Handle,
    /// A fixed Velm switch and runner instead of `CODEBOT_VELM` and the crate (tests).
    velm: Option<(bool, VelmRun)>,
    running: Mutex<HashMap<String, CancellationToken>>,
    early_cancels: Mutex<VecDeque<String>>,
    stats: Mutex<ToolStats>,
}

/// The answer of one call.
#[derive(Debug, Clone, PartialEq)]
enum Reply {
    NotHandled,
    Answer(Value),
    Error(String),
    Cancelled,
}

impl ToolsEngine {
    /// Must be created inside a tokio runtime (the ports make their host calls on it).
    pub fn new(link: Arc<HostLink>) -> Self {
        Self::build(link, None)
    }

    /// [`ToolsEngine::new`] with a fixed Velm switch and runner (tests).
    pub fn with_velm(link: Arc<HostLink>, on: bool, run: VelmRun) -> Self {
        Self::build(link, Some((on, run)))
    }

    fn build(link: Arc<HostLink>, velm: Option<(bool, VelmRun)>) -> Self {
        Self {
            link,
            handle: Handle::current(),
            velm,
            running: Mutex::new(HashMap::new()),
            early_cancels: Mutex::new(VecDeque::new()),
            stats: Mutex::new(ToolStats::default()),
        }
    }

    /// One `runtime:tools.*` request.
    pub async fn request(self: &Arc<Self>, name: &str, p: Value) -> Result<Value, EngineError> {
        match name {
            "list" => Ok(json!({ "tools": self.owned() })),
            "call" => self.call(p).await,
            "cancel" => {
                let id = p.get("id").and_then(Value::as_str).ok_or_else(|| invalid("Missing string parameter id."))?;
                Ok(json!(self.cancel(id)))
            }
            "stats" => Ok(self.stats_json()),
            _ => Err(EngineError { code: super::engines::METHOD_NOT_FOUND, message: format!("No such method: runtime:tools.{name}") }),
        }
    }

    /// Every tool a handler owns, in handler order.
    fn owned(&self) -> Vec<String> {
        let host = Arc::new(CallHost::new(Arc::clone(&self.link), self.handle.clone(), String::new(), &Value::Null));
        let have = Have { sidebar: true, tables: true };
        let mut tools: Vec<String> =
            self.net_handlers(&host).iter().flat_map(|h| h.tools()).map(str::to_string).collect();
        tools.extend(sync_handlers(&host, have).iter().flat_map(|h| h.tools()));
        tools
    }

    fn net_handlers(&self, host: &Arc<CallHost>) -> Vec<Arc<dyn NetHandler>> {
        let guard: Arc<dyn VelmGuard> = Arc::new(HostGuard(Arc::clone(host)));
        let velm = match &self.velm {
            Some((on, run)) => VelmTools::with_runner(guard, *on, Arc::clone(run)),
            None => VelmTools::new(guard),
        };
        vec![Arc::new(velm) as Arc<dyn NetHandler>]
    }

    fn cancel(&self, id: &str) -> bool {
        if let Some(token) = lock(&self.running).get(id) {
            token.cancel();
            return true;
        }
        let mut early = lock(&self.early_cancels);
        early.push_back(id.to_string());
        while early.len() > EARLY_CANCEL_LIMIT {
            early.pop_front();
        }
        false
    }

    async fn call(self: &Arc<Self>, p: Value) -> Result<Value, EngineError> {
        let id = p.get("id").and_then(Value::as_str).ok_or_else(|| invalid("Missing string parameter id."))?.to_string();
        let call = p
            .get("call")
            .and_then(ToolCall::from_json)
            .ok_or_else(|| invalid("call must be the params of an item/tool/call request."))?;
        let have = Have {
            sidebar: p.get("sidebar") == Some(&Value::Bool(true)),
            tables: p.get("tables") == Some(&Value::Bool(true)),
        };
        let token = CancellationToken::new();
        {
            let mut early = lock(&self.early_cancels);
            if let Some(at) = early.iter().position(|one| *one == id) {
                early.remove(at);
                token.cancel();
            }
        }
        lock(&self.running).insert(id.clone(), token.clone());
        let engine = Arc::clone(self);
        let ctx = id.clone();
        let run = tokio::task::spawn_blocking(move || engine.run(ctx, &call, &p, have, &token)).await;
        lock(&self.running).remove(&id);
        let (reply, remembered, host_calls, port_failed) =
            run.map_err(|e| EngineError { code: super::engines::INTERNAL, message: format!("The tool call stopped: {e}") })?;
        let mut stats = lock(&self.stats);
        stats.calls += 1;
        stats.host_calls += host_calls;
        stats.port_failures += u64::from(port_failed);
        let mut out = match reply {
            Reply::NotHandled => {
                stats.not_handled += 1;
                json!({ "outcome": "notHandled" })
            }
            Reply::Answer(answer) => {
                stats.answered += 1;
                json!({ "outcome": "answer", "answer": answer })
            }
            Reply::Error(message) => {
                stats.errors += 1;
                json!({ "outcome": "error", "message": message })
            }
            Reply::Cancelled => {
                stats.cancelled += 1;
                json!({ "outcome": "cancelled" })
            }
        };
        out["remembered"] = Value::Array(remembered);
        out["hostCalls"] = json!(host_calls);
        Ok(out)
    }

    /// The call on its blocking thread: `(reply, remembered failures, host calls, a port failed)`.
    fn run(
        &self,
        ctx: String,
        call: &ToolCall,
        p: &Value,
        have: Have,
        token: &CancellationToken,
    ) -> (Reply, Vec<Value>, u64, bool) {
        let host = Arc::new(CallHost::new(Arc::clone(&self.link), self.handle.clone(), ctx, p));
        let net = NetRouter::new(Arc::clone(&host) as Arc<dyn NetRouterHost>, self.net_handlers(&host));
        let reply = match self.handle.block_on(net.call(call, token)) {
            NetOutcome::NotHandled => {
                let mut router = Router::new(SyncHost(Arc::clone(&host)), sync_handlers(&host, have));
                match router.call(call) {
                    Outcome::NotHandled => Reply::NotHandled,
                    Outcome::Answer(answer) => Reply::Answer(answer),
                    Outcome::Error(message) => Reply::Error(message),
                }
            }
            NetOutcome::Answer(answer) => Reply::Answer(answer),
            NetOutcome::Error(message) => Reply::Error(message),
            NetOutcome::Cancelled => Reply::Cancelled,
        };
        let host_calls = host.host_calls.load(Ordering::Relaxed);
        match host.failure() {
            // The answer was made from a fallback value, so it does not count, and neither do its remembered failures.
            Some(failure) => (Reply::Error(format!("Error: {failure}")), Vec::new(), host_calls, true),
            None => (reply, std::mem::take(&mut *lock(&host.remembered)), host_calls, false),
        }
    }

    fn stats_json(&self) -> Value {
        let s = lock(&self.stats);
        json!({
            "calls": s.calls,
            "answered": s.answered,
            "notHandled": s.not_handled,
            "errors": s.errors,
            "cancelled": s.cancelled,
            "portFailures": s.port_failures,
            "hostCalls": s.host_calls,
            "running": lock(&self.running).len(),
        })
    }
}

fn invalid(message: &str) -> EngineError {
    EngineError { code: super::engines::INVALID_PARAMS, message: message.to_string() }
}

/// The sync handlers in the order of the TypeScript chain: the sidebar tools, then the data tools.
fn sync_handlers(host: &Arc<CallHost>, have: Have) -> Vec<Box<dyn Handler>> {
    let (agents, channels) = (Arc::clone(host), Arc::clone(host));
    vec![
        Box::new(SidebarTools {
            sidebar: have.sidebar.then(|| HostSidebar(Arc::clone(host))),
            agent_ids: Box::new(move || agents.ids("ids.agents")),
            channel_ids: Box::new(move || channels.ids("ids.channels")),
        }) as Box<dyn Handler>,
        Box::new(DataTools { tables: have.tables.then(|| HostTables(Arc::clone(host))) }),
    ]
}

/// The ports of one call.
struct CallHost {
    link: Arc<HostLink>,
    handle: Handle,
    ctx: String,
    /// `call.threadId` and the agent the app read for it.
    thread_id: String,
    agent_id: Option<String>,
    gate: Value,
    remembered: Mutex<Vec<Value>>,
    failure: Mutex<Option<String>>,
    host_calls: AtomicU64,
}

impl CallHost {
    fn new(link: Arc<HostLink>, handle: Handle, ctx: String, p: &Value) -> Self {
        Self {
            link,
            handle,
            ctx,
            thread_id: p.pointer("/call/threadId").and_then(Value::as_str).unwrap_or_default().to_string(),
            agent_id: p.get("agentId").and_then(Value::as_str).map(str::to_string),
            gate: p.get("gate").cloned().unwrap_or(Value::Null),
            remembered: Mutex::new(Vec::new()),
            failure: Mutex::new(None),
            host_calls: AtomicU64::new(0),
        }
    }

    fn failure(&self) -> Option<String> {
        lock(&self.failure).clone()
    }

    /// One host call, from the blocking thread of the call (see the module docs). Fails at once after a kept failure.
    fn port(&self, name: &str, args: Vec<Value>) -> Result<Value, String> {
        if let Some(failure) = self.failure() {
            return Err(failure);
        }
        self.host_calls.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let link = Arc::clone(&self.link);
        let call = HostCall::new(TOOLS_SCOPE, Some(&self.ctx), name, args);
        self.handle.spawn(async move {
            let _ = tx.send(link.call(call).await);
        });
        match rx.recv() {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => Err(error.message()),
            Err(_) => Err(HostError::Closed.message()),
        }
    }

    /// A port whose trait method cannot fail: a failure is kept (see the module docs).
    fn read(&self, name: &str, args: Vec<Value>) -> Option<Value> {
        match self.port(name, args) {
            Ok(value) => Some(value),
            Err(message) => {
                self.keep_failure(name, &message);
                None
            }
        }
    }

    fn keep_failure(&self, name: &str, message: &str) {
        let mut failure = lock(&self.failure);
        if failure.is_none() {
            *failure = Some(format!("The app could not answer the tool port {name}. {message}"));
        }
    }

    fn read_text(&self, name: &str, text: &str) -> String {
        match self.read(name, vec![json!(text)]) {
            Some(Value::String(text)) => text,
            Some(_) => {
                self.keep_failure(name, "The answer is not a text.");
                String::new()
            }
            None => String::new(),
        }
    }

    fn read_flag(&self, name: &str, args: Vec<Value>) -> Option<bool> {
        match self.read(name, args) {
            Some(Value::Bool(flag)) => Some(flag),
            Some(_) => {
                self.keep_failure(name, "The answer is not a boolean.");
                None
            }
            None => None,
        }
    }

    fn ids(&self, name: &str) -> BTreeSet<String> {
        match self.read(name, Vec::new()) {
            Some(Value::Array(ids)) if ids.iter().all(Value::is_string) => {
                ids.iter().filter_map(Value::as_str).map(str::to_string).collect()
            }
            Some(_) => {
                self.keep_failure(name, "The answer is not a list of ids.");
                BTreeSet::new()
            }
            None => BTreeSet::new(),
        }
    }

    fn agent_for(&self, thread_id: &str) -> Option<String> {
        if thread_id == self.thread_id {
            return self.agent_id.clone();
        }
        match self.read("conversation.agentForThread", vec![json!(thread_id)])? {
            Value::String(agent) => Some(agent),
            Value::Null => None,
            _ => {
                self.keep_failure("conversation.agentForThread", "The answer is not an agent id.");
                None
            }
        }
    }

    fn remember(&self, thread_id: &str, tool: &str, answer: &Value) {
        lock(&self.remembered).push(json!({ "threadId": thread_id, "tool": tool, "answer": answer }));
    }

    /// `{ok: true, value} | {ok: false, message}` of a tables port.
    fn check(&self, name: &str, args: Vec<Value>) -> Result<Check<Value>, String> {
        let answer = self.port(name, args)?;
        match answer.get("ok").and_then(Value::as_bool) {
            Some(true) => Ok(Check::Ok(answer.get("value").cloned().unwrap_or(Value::Null))),
            Some(false) => Ok(Check::Fail(answer.get("message").and_then(Value::as_str).unwrap_or_default().to_string())),
            None => Err(format!("The app answered {name} with an unreadable value.")),
        }
    }
}

impl NetRouterHost for CallHost {
    fn agent_for_thread(&self, thread_id: &str) -> Option<String> {
        self.agent_for(thread_id)
    }

    fn gate(&self) -> Gate {
        Gate::from_json(&self.gate)
    }

    fn redact_mcp(&self, text: &str) -> String {
        self.read_text("hooks.redactMcp", text)
    }

    fn remember_tool_failure(&self, thread_id: &str, tool: &str, answer: &Value) {
        self.remember(thread_id, tool, answer);
    }
}

/// The host of the sync router.
struct SyncHost(Arc<CallHost>);

impl RouterHost for SyncHost {
    fn agent_for_thread(&mut self, thread_id: &str) -> Option<String> {
        self.0.agent_for(thread_id)
    }

    fn gate(&self) -> Gate {
        Gate::from_json(&self.0.gate)
    }

    fn redact_mcp(&self, text: &str) -> String {
        self.0.read_text("hooks.redactMcp", text)
    }

    fn redact_mcp_for_agent(&self, text: &str) -> String {
        self.0.read_text("hooks.redactMcpForAgent", text)
    }

    fn redact_text(&self, text: &str) -> String {
        self.0.read_text("logging.redactText", text)
    }

    fn remember_tool_failure(&mut self, thread_id: &str, tool: &str, answer: &Value) {
        self.0.remember(thread_id, tool, answer);
    }
}

/// `velmToolRefusal` over the host. Without an answer it refuses.
struct HostGuard(Arc<CallHost>);

impl VelmGuard for HostGuard {
    fn turn_from_remote_member(&self, agent_id: &str, turn_id: &str) -> bool {
        self.0.read_flag("velm.fromRemoteMember", vec![json!(agent_id), json!(turn_id)]).unwrap_or(true)
    }

    fn visible_to_members(&self, agent_id: &str) -> bool {
        self.0.read_flag("velm.visibleToMembers", vec![json!(agent_id)]).unwrap_or(true)
    }

    fn external_or_channel(&self, agent_id: &str, thread_id: &str) -> bool {
        self.0.read_flag("velm.externalOrChannel", vec![json!(agent_id), json!(thread_id)]).unwrap_or(true)
    }
}

/// The sidebar layout store of the app.
struct HostSidebar(Arc<CallHost>);

impl AgentSidebar for HostSidebar {
    fn snapshot(&mut self) -> Value {
        self.0.read("sidebar.getSnapshot", Vec::new()).unwrap_or(Value::Null)
    }

    fn mutate(&mut self, action: &Value, known_ids: &BTreeSet<String>) -> Result<Value, String> {
        self.0.port("sidebar.mutate", vec![action.clone(), json!(known_ids)])
    }
}

/// The shared tables of the app.
struct HostTables(Arc<CallHost>);

impl AgentTables for HostTables {
    fn list(&mut self) -> Result<Check<Value>, String> {
        self.0.check("tables.list", Vec::new())
    }

    fn query(&mut self, sql: &str, params: &[Value]) -> Result<Check<Value>, String> {
        self.0.check("tables.query", vec![json!(sql), json!(params)])
    }

    fn execute(&mut self, agent_id: &str, sql: &str, params: &[Value]) -> Result<Check<Value>, String> {
        self.0.check("tables.execute", vec![json!(agent_id), json!(sql), json!(params)])
    }

    fn remove(&mut self, agent_id: &str, name: &str) -> Result<Check<Value>, String> {
        self.0.check("tables.remove", vec![json!(agent_id), json!(name)])
    }
}

#[cfg(test)]
mod tests {
    use super::super::HostSink;
    use super::*;
    use crate::provider_request::BoxFuture;
    use std::time::Duration;

    /// A host that answers each call with `answer(name, args)` and keeps `name args` of each.
    struct App {
        tx: tokio::sync::mpsc::UnboundedSender<Value>,
    }

    impl HostSink for App {
        fn emit(&self, _event: &'static str, payload: Value) -> BoxFuture<'static, bool> {
            let ok = self.tx.send(payload).is_ok();
            Box::pin(async move { ok })
        }
    }

    type Answer = fn(&str, &[Value]) -> Result<Value, String>;

    fn app(answer: Answer) -> (Arc<HostLink>, Arc<std::sync::Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
        let link = Arc::new(HostLink::default());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
        link.attach(Arc::new(App { tx }));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let task = {
            let (link, seen) = (Arc::clone(&link), Arc::clone(&seen));
            tokio::spawn(async move {
                while let Some(call) = rx.recv().await {
                    assert_eq!(call["scope"], "tools");
                    let name = call["name"].as_str().unwrap_or_default().to_string();
                    let args = call["args"].as_array().cloned().unwrap_or_default();
                    seen.lock().unwrap().push(format!("{name} {}", Value::Array(args.clone())));
                    link.reply(call["id"].as_u64().unwrap(), answer(&name, &args));
                }
            })
        };
        (link, seen, task)
    }

    fn params(tool: &str, arguments: Value, agent: Option<&str>) -> Value {
        json!({
            "id": format!("call-{tool}"),
            "call": { "threadId": "t1", "turnId": "u1", "callId": "c1", "namespace": "codebot", "tool": tool, "arguments": arguments },
            "agentId": agent,
            "gate": { "features": { "routines": true, "channels": true, "marketplace": true, "chatApps": true }, "browser": true },
            "sidebar": true,
            "tables": true,
        })
    }

    fn velm_off(link: Arc<HostLink>) -> Arc<ToolsEngine> {
        Arc::new(ToolsEngine::with_velm(link, false, Arc::new(|_: &str, _: &Value| json!(null))))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_list_names_the_sidebar_and_data_tools_and_velm_only_while_on() {
        let (link, _, task) = app(|_, _| Ok(Value::Null));
        let off = velm_off(Arc::clone(&link)).request("list", json!({})).await.unwrap();
        assert_eq!(
            off["tools"],
            json!([
                "list_sections",
                "create_section",
                "rename_section",
                "delete_section",
                "assign_agent_section",
                "list_tables",
                "query_data",
                "execute_data",
                "delete_table"
            ])
        );
        let on = Arc::new(ToolsEngine::with_velm(link, true, Arc::new(|_: &str, _: &Value| json!(null))));
        let listed = on.request("list", json!({})).await.unwrap();
        let tools: Vec<&str> = listed["tools"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(tools.starts_with(&codebot_velm_tools::TOOL_NAMES), "{tools:?}");
        assert_eq!(tools.len(), codebot_velm_tools::TOOL_NAMES.len() + 9);
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_data_tool_runs_on_the_app_tables_and_a_failure_is_remembered() {
        let (link, seen, task) = app(|name, args| match name {
            "tables.query" if args[0] == "SELECT 1" => Ok(json!({ "ok": true, "value": { "columns": ["1"], "rows": [[1]], "truncated": false } })),
            "tables.query" => Ok(json!({ "ok": false, "message": "no such table: nope" })),
            "tables.execute" => Err("AgentTablesError: disk full".to_string()),
            _ => Err(format!("no port {name}")),
        });
        let engine = velm_off(link);
        let read = engine.request("call", params("query_data", json!({ "sql": "SELECT 1" }), Some("a1"))).await.unwrap();
        assert_eq!(read["outcome"], "answer", "{read}");
        assert_eq!(read["answer"]["success"], true);
        assert_eq!(read["remembered"], json!([]));
        let failed = engine.request("call", params("query_data", json!({ "sql": "SELECT * FROM nope" }), Some("a1"))).await.unwrap();
        assert_eq!(failed["outcome"], "answer");
        assert_eq!(failed["answer"]["success"], false);
        assert_eq!(failed["remembered"], json!([{ "threadId": "t1", "tool": "query_data", "answer": failed["answer"] }]));
        let escaped = engine
            .request("call", params("execute_data", json!({ "sql": "INSERT INTO t VALUES (?)", "params": [1] }), Some("a1")))
            .await
            .unwrap();
        assert_eq!(escaped, json!({ "outcome": "error", "message": "AgentTablesError: disk full", "remembered": [], "hostCalls": 1 }));
        assert_eq!(
            *seen.lock().unwrap(),
            [
                r#"tables.query ["SELECT 1",[]]"#,
                r#"tables.query ["SELECT * FROM nope",[]]"#,
                r#"tables.execute ["a1","INSERT INTO t VALUES (?)",[1]]"#,
            ]
        );
        let stats = engine.request("stats", json!({})).await.unwrap();
        assert_eq!(stats["calls"], 3);
        assert_eq!(stats["answered"], 2);
        assert_eq!(stats["errors"], 1);
        assert_eq!(stats["hostCalls"], 3);
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tool_of_the_app_and_an_unknown_sender_go_their_ways() {
        let (link, seen, task) = app(|_, _| Ok(Value::Null));
        let engine = velm_off(link);
        let other = engine.request("call", params("send_message", json!({}), Some("a1"))).await.unwrap();
        assert_eq!(other, json!({ "outcome": "notHandled", "remembered": [], "hostCalls": 0 }));
        let unknown = engine.request("call", params("list_tables", json!({}), None)).await.unwrap();
        assert_eq!(unknown["outcome"], "error");
        assert_eq!(unknown["message"], "Error: The sending CodeBot agent is unknown.");
        assert!(seen.lock().unwrap().is_empty());
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_sidebar_change_reads_the_ids_then_writes_and_a_lost_read_stops_the_write() {
        let (link, seen, task) = app(|name, _| match name {
            "ids.agents" => Ok(json!(["a1", "a2"])),
            "ids.channels" => Ok(json!(["c1"])),
            "sidebar.mutate" => Ok(json!({ "sections": [{ "id": "s1", "name": "Team" }] })),
            _ => Err(format!("no port {name}")),
        });
        let engine = velm_off(Arc::clone(&link));
        let made = engine.request("call", params("create_section", json!({ "name": "Team" }), Some("a1"))).await.unwrap();
        assert_eq!(made["outcome"], "answer", "{made}");
        assert_eq!(made["answer"]["success"], true);
        assert_eq!(
            *seen.lock().unwrap(),
            [
                r#"ids.agents []"#,
                r#"ids.channels []"#,
                r#"sidebar.mutate [{"type":"create","name":"Team"},["a1","a2","c1"]]"#,
            ]
        );
        task.abort();

        let (link, seen, task) = app(|name, _| match name {
            "ids.agents" => Err("The app is busy.".to_string()),
            _ => Ok(json!({ "sections": [] })),
        });
        let engine = velm_off(link);
        let lost = engine.request("call", params("create_section", json!({ "name": "Team" }), Some("a1"))).await.unwrap();
        assert_eq!(
            lost,
            json!({
                "outcome": "error",
                "message": "Error: The app could not answer the tool port ids.agents. The app is busy.",
                "remembered": [],
                "hostCalls": 1,
            })
        );
        assert_eq!(*seen.lock().unwrap(), ["ids.agents []"]);
        let stats = engine.request("stats", json!({})).await.unwrap();
        assert_eq!(stats["portFailures"], 1);
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_velm_guard_asks_the_app_and_refuses_without_an_answer() {
        let ran = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let runner: VelmRun = {
            let ran = Arc::clone(&ran);
            Arc::new(move |tool: &str, _: &Value| {
                ran.lock().unwrap().push(tool.to_string());
                json!({ "success": true, "contentItems": [{ "type": "inputText", "text": "ok" }] })
            })
        };
        let tool = codebot_velm_tools::TOOL_NAMES[0];
        let (link, seen, task) = app(|_, _| Ok(json!(false)));
        let engine = Arc::new(ToolsEngine::with_velm(link, true, Arc::clone(&runner)));
        let done = engine.request("call", params(tool, json!({}), Some("a1"))).await.unwrap();
        assert_eq!(done["outcome"], "answer", "{done}");
        assert_eq!(done["answer"]["success"], true);
        assert_eq!(
            *seen.lock().unwrap(),
            [r#"velm.fromRemoteMember ["a1","u1"]"#, r#"velm.visibleToMembers ["a1"]"#, r#"velm.externalOrChannel ["a1","t1"]"#]
        );
        task.abort();

        let (link, _, task) = app(|name, _| if name == "velm.fromRemoteMember" { Err("gone".to_string()) } else { Ok(json!(false)) });
        let engine = Arc::new(ToolsEngine::with_velm(link, true, runner));
        let refused = engine.request("call", params(tool, json!({}), Some("a1"))).await.unwrap();
        assert_eq!(refused["outcome"], "error", "{refused}");
        assert_eq!(*ran.lock().unwrap(), [tool], "the tool ran only for the first call");
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancel_before_its_call_is_kept_and_an_unknown_id_is_not_running() {
        let (link, _, task) = app(|_, _| Ok(json!({ "ok": true, "value": [] })));
        let engine = velm_off(link);
        assert_eq!(engine.request("cancel", json!({ "id": "call-list_tables" })).await.unwrap(), json!(false));
        let listed = engine.request("call", params("list_tables", json!({}), Some("a1"))).await.unwrap();
        assert_eq!(listed["outcome"], "answer", "a tool that does not race the abort runs to its end: {listed}");
        assert!(lock(&engine.early_cancels).is_empty());
        let stats = engine.request("stats", json!({})).await.unwrap();
        assert_eq!(stats["running"], 0);
        assert!(engine.request("call", json!({ "id": "x" })).await.is_err());
        tokio::time::sleep(Duration::from_millis(1)).await;
        task.abort();
    }
}
