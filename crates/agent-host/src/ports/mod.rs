//! The native host of the runtime engines' port calls: the port of `HostPortServer`
//! (`src/backend/agent/rust-host-ports.ts`) for an app with no TypeScript side.
//!
//! The engines of `codebot_runtime` (turn loop, drain scheduler, thread lifecycle, boot recovery, tool router) reach
//! the app through named port calls (`conversation.ensureSnapshot`, `mailbox.markTerminal`, ...; [`HostCall`]). In the
//! Electron app, `HostPortServer` answers them by a path into the dependency table of the TypeScript class (for the
//! `turns` scope, `TurnLifecycleOptions`). Here [`AgentPorts`] answers them in process ([`NativeHost`]), with the same
//! names, arguments, results and error texts, so the engines run unchanged.
//!
//! - Each part of the host registers its answers: [`AgentPorts::answer`] with the scope and the port name. A port that
//!   nobody answers fails with the TypeScript text "The app has no port <name>.".
//! - Request contexts: the caller of an engine request opens its context ([`AgentPorts::open`]) with the provider client
//!   that sent the event. `client.<method>` ports go to that client. A late call of an ended request is refused. With
//!   serial requests (the `turns` scope), a call of a request that nobody opened gets a context that lasts until a call
//!   of another request comes.
//! - Clients cross as `{ "$client": id, provider, readsHistory }` ([`AgentPorts::encode_client`],
//!   [`PortRequest::client_arg`]); errors as `{ "$error": text }`.
//! - Snapshots: [`snapshots`] (the merge of the engine's changes into the live snapshot).
//!
//! Owner: RT-WIRE3. The `threads` scope is REV-THREADS's ([`threads`]).
pub mod snapshots;
pub mod threads;

use codebot_runtime::agent_client::AgentClient;
use codebot_runtime::host_ports::{HostCall, NativeHost};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

/// A provider client as the engines and the host share it (`AgentClient` of `src/backend/agent-client.ts`).
pub type SharedClient = Arc<Mutex<Box<dyn AgentClient + Send>>>;

/// The answer of one port: the result, or the text of the error (what the TypeScript port throws or fails with).
pub type PortResult = Result<Value, String>;

/// One answer of a port.
pub type PortHandler = Arc<dyn Fn(&mut PortRequest<'_>) -> PortResult + Send + Sync>;

/// One engine event that needs no answer.
pub type EventHandler = Arc<dyn Fn(&Value) + Send + Sync>;

/// `ENDED_CONTEXT_LIMIT`.
const ENDED_CONTEXT_LIMIT: usize = 4096;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `ClientIds`: `c1`, `c2`, ... for each client, for as long as the client lives.
#[derive(Default)]
struct ClientIds {
    ids: HashMap<usize, String>,
    clients: HashMap<String, Weak<Mutex<Box<dyn AgentClient + Send>>>>,
    next: u64,
}

impl ClientIds {
    fn key(client: &SharedClient) -> usize {
        Arc::as_ptr(client).cast::<()>() as usize
    }

    fn id_of(&mut self, client: &SharedClient) -> String {
        let key = Self::key(client);
        if let Some(id) = self.ids.get(&key)
            && self.clients.get(id).and_then(Weak::upgrade).is_some_and(|known| Arc::ptr_eq(&known, client))
        {
            return id.clone();
        }
        self.next += 1;
        let id = format!("c{}", self.next);
        self.ids.insert(key, id.clone());
        self.clients.insert(id.clone(), Arc::downgrade(client));
        id
    }

    fn get(&mut self, id: &str) -> Option<SharedClient> {
        let client = self.clients.get(id).and_then(Weak::upgrade);
        if client.is_none() && self.clients.remove(id).is_some() {
            self.ids.retain(|_, known| known != id);
        }
        client
    }
}

/// `RequestContext`: the client of an engine request, and the live snapshots it already resolved (so the request keeps
/// writing into the same snapshot even when the app replaces its cached one meanwhile).
#[derive(Default, Clone)]
pub struct RequestContext {
    pub client: Option<SharedClient>,
    /// `snapshotKey` of a requested snapshot to the key of the live snapshot that answered it.
    pub pinned: HashMap<String, String>,
}

#[derive(Default)]
struct Contexts {
    open: HashMap<String, RequestContext>,
    ended: HashSet<String>,
    ended_order: VecDeque<String>,
    /// The context made for a call of a request that nobody opened (serial requests).
    implicit: Option<String>,
}

/// The port table of one scope (one `HostPortServer`).
#[derive(Default)]
struct Scope {
    handlers: HashMap<String, PortHandler>,
    serial: bool,
}

/// The native port host of the engines. One per [`crate::AgentHost`].
#[derive(Default)]
pub struct AgentPorts {
    scopes: RwLock<HashMap<&'static str, Scope>>,
    events: RwLock<HashMap<String, EventHandler>>,
    contexts: Mutex<HashMap<&'static str, Contexts>>,
    clients: Mutex<ClientIds>,
}

/// One port call being answered.
pub struct PortRequest<'a> {
    pub scope: &'static str,
    pub ctx: Option<&'a str>,
    pub name: &'a str,
    pub args: &'a [Value],
    /// The context of the request. A handler that changes `client` changes it for the rest of the request.
    pub context: RequestContext,
    ports: &'a AgentPorts,
}

impl PortRequest<'_> {
    /// Argument `index`, `null` when the engine sent fewer.
    pub fn arg(&self, index: usize) -> &Value {
        self.args.get(index).unwrap_or(&Value::Null)
    }

    /// A string argument.
    pub fn str_arg(&self, index: usize) -> Result<&str, String> {
        self.arg(index).as_str().ok_or_else(|| format!("The port {} needs a text argument {index}.", self.name))
    }

    /// A client argument (`{ "$client": id, ... }`): "The client <id> is gone." when it no longer lives.
    pub fn client_arg(&self, index: usize) -> Result<SharedClient, String> {
        self.ports
            .decode_client(self.arg(index))?
            .ok_or_else(|| format!("The port {} needs a client argument {index}.", self.name))
    }

    /// An error argument (`{ "$error": text }`): its text.
    pub fn error_arg(&self, index: usize) -> Option<&str> {
        error_text(self.arg(index))
    }

    /// A client as an answer: `{ "$client": id, provider, readsHistory }`. It becomes the client of the request.
    pub fn encode_client(&mut self, client: &SharedClient, provider: &str, reads_history: bool) -> Value {
        self.context.client = Some(Arc::clone(client));
        self.ports.encode_client(client, provider, reads_history)
    }

    /// The client of the request (`client.*` ports): "No client for <name>." when there is none.
    pub fn client(&self) -> Result<SharedClient, String> {
        self.context.client.clone().ok_or_else(|| format!("No client for {}.", self.name))
    }

    pub fn ports(&self) -> &AgentPorts {
        self.ports
    }
}

/// `{ "$error": text }` (and nothing else): the text.
pub fn error_text(value: &Value) -> Option<&str> {
    let record = value.as_object()?;
    if record.len() != 1 {
        return None;
    }
    record.get("$error")?.as_str()
}

/// `{ "$error": text }` of an error.
pub fn encode_error(text: &str) -> Value {
    json!({ "$error": text })
}

/// A client value: `$client`, with no other keys than `provider` and `readsHistory`.
fn client_id(value: &Value) -> Option<&str> {
    let record = value.as_object()?;
    let id = record.get("$client")?.as_str()?;
    record.keys().all(|key| key == "$client" || key == "provider" || key == "readsHistory").then_some(id)
}

impl AgentPorts {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Calls of `scope` keep one context per engine request that nobody opened, until a call of another request comes
    /// (`serialRequests` of `HostPortServer`: the `turns` scope).
    pub fn set_serial(&self, scope: &'static str) {
        self.scopes.write().unwrap_or_else(PoisonError::into_inner).entry(scope).or_default().serial = true;
    }

    /// Answer port `name` of `scope` with `handler`. A later answer for the same name replaces the earlier one.
    pub fn answer(
        &self,
        scope: &'static str,
        name: &str,
        handler: impl Fn(&mut PortRequest<'_>) -> PortResult + Send + Sync + 'static,
    ) {
        self.scopes
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(scope)
            .or_default()
            .handlers
            .insert(name.to_string(), Arc::new(handler));
    }

    /// Run `handler` for engine event `event` (see [`NativeHost::notify`]).
    pub fn on_event(&self, event: &str, handler: impl Fn(&Value) + Send + Sync + 'static) {
        self.events.write().unwrap_or_else(PoisonError::into_inner).insert(event.to_string(), Arc::new(handler));
    }

    /// The ports that `scope` answers, sorted (for coverage checks).
    pub fn answered(&self, scope: &str) -> Vec<String> {
        let scopes = self.scopes.read().unwrap_or_else(PoisonError::into_inner);
        let mut names: Vec<String> =
            scopes.get(scope).map(|known| known.handlers.keys().cloned().collect()).unwrap_or_default();
        names.sort();
        names
    }

    /// `open(ctx, client)`: the context of an engine request, before the request is sent. Call [`AgentPorts::close`]
    /// when the request has ended.
    pub fn open(&self, scope: &'static str, ctx: &str, client: Option<SharedClient>) {
        let mut contexts = lock(&self.contexts);
        let scope_contexts = contexts.entry(scope).or_default();
        scope_contexts.open.insert(ctx.to_string(), RequestContext { client, pinned: HashMap::new() });
    }

    /// The end of an engine request: its later port calls are refused.
    pub fn close(&self, scope: &'static str, ctx: &str) {
        let mut contexts = lock(&self.contexts);
        let scope_contexts = contexts.entry(scope).or_default();
        scope_contexts.open.remove(ctx);
        if scope_contexts.ended.insert(ctx.to_string()) {
            scope_contexts.ended_order.push_back(ctx.to_string());
        }
        if scope_contexts.ended.len() > ENDED_CONTEXT_LIMIT
            && let Some(oldest) = scope_contexts.ended_order.pop_front()
        {
            scope_contexts.ended.remove(&oldest);
        }
    }

    /// A client as the engines know it: `{ "$client": id, provider, readsHistory }`.
    pub fn encode_client(&self, client: &SharedClient, provider: &str, reads_history: bool) -> Value {
        let id = lock(&self.clients).id_of(client);
        json!({ "$client": id, "provider": provider, "readsHistory": reads_history })
    }

    /// The client of a `$client` value: `Ok(None)` when `value` is no client value.
    pub fn decode_client(&self, value: &Value) -> Result<Option<SharedClient>, String> {
        let Some(id) = client_id(value) else { return Ok(None) };
        lock(&self.clients).get(id).map(Some).ok_or_else(|| format!("The client {id} is gone."))
    }

    /// The client of the id that an engine reply names.
    pub fn client_of_id(&self, id: &str) -> Option<SharedClient> {
        lock(&self.clients).get(id)
    }

    /// `#requestContext(ctx)`, after the ended-request check of `handle`.
    fn take_context(
        &self,
        scope: &'static str,
        ctx: Option<&str>,
        serial: bool,
        name: &str,
    ) -> Result<RequestContext, String> {
        let mut contexts = lock(&self.contexts);
        let scope_contexts = contexts.entry(scope).or_default();
        if let Some(ctx) = ctx
            && scope_contexts.ended.contains(ctx)
        {
            return Err(format!("The engine request {ctx} has ended, so the app refuses its late port call {name}."));
        }
        if serial
            && let Some(implicit) = scope_contexts.implicit.clone()
            && Some(implicit.as_str()) != ctx
        {
            scope_contexts.open.remove(&implicit);
            scope_contexts.implicit = None;
        }
        if let Some(ctx) = ctx
            && let Some(known) = scope_contexts.open.get(ctx)
        {
            return Ok(known.clone());
        }
        let context = RequestContext::default();
        if serial && let Some(ctx) = ctx {
            scope_contexts.open.insert(ctx.to_string(), context.clone());
            scope_contexts.implicit = Some(ctx.to_string());
        }
        Ok(context)
    }

    /// Keeps what a handler changed in the context (its client, its pinned snapshots) for the rest of the request.
    fn store_context(&self, scope: &'static str, ctx: Option<&str>, context: RequestContext) {
        let Some(ctx) = ctx else { return };
        let mut contexts = lock(&self.contexts);
        if let Some(known) = contexts.entry(scope).or_default().open.get_mut(ctx) {
            *known = context;
        }
    }

    /// `handle(call)`.
    pub fn handle(&self, call: &HostCall) -> PortResult {
        let (handler, serial) = {
            let scopes = self.scopes.read().unwrap_or_else(PoisonError::into_inner);
            let scope = scopes.get(call.scope);
            (scope.and_then(|known| known.handlers.get(&call.name).cloned()), scope.is_some_and(|known| known.serial))
        };
        let context = self.take_context(call.scope, call.ctx.as_deref(), serial, &call.name)?;
        let Some(handler) = handler else {
            return Err(no_port(&call.name));
        };
        let mut request =
            PortRequest { scope: call.scope, ctx: call.ctx.as_deref(), name: &call.name, args: &call.args, context, ports: self };
        let answer = handler(&mut request);
        let context = request.context;
        self.store_context(call.scope, call.ctx.as_deref(), context);
        answer
    }
}

/// The text of a port that the app does not have (`Bad port name` for a name with no path).
fn no_port(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((path, method)) if !path.is_empty() && !method.is_empty() => format!("The app has no port {name}."),
        _ => format!("Bad port name {name}."),
    }
}

impl NativeHost for AgentPorts {
    fn call(&self, call: &HostCall) -> Result<Value, String> {
        let answer = self.handle(call);
        if let Err(message) = &answer
            && message.starts_with("The app has no port ")
        {
            tracing::error!(scope = call.scope, name = %call.name, "The Tauri app has no answer for an engine port.");
        }
        answer
    }

    fn notify(&self, event: &'static str, payload: &Value) -> bool {
        let handler = self.events.read().unwrap_or_else(PoisonError::into_inner).get(event).cloned();
        match handler {
            Some(handler) => handler(payload),
            None => tracing::warn!(event, "No part of the agent host takes this engine event."),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codebot_runtime::agent_client::{Capabilities, ClientError, ClientEvent, RequestId, RpcError};

    struct FakeClient(Capabilities);
    impl AgentClient for FakeClient {
        fn capabilities(&self) -> &Capabilities {
            &self.0
        }
        fn running(&self) -> bool {
            true
        }
        fn start(&mut self) {}
        fn stop(&mut self) -> Result<(), ClientError> {
            Ok(())
        }
        fn request(&mut self, method: &str, _params: Value, _timeout_ms: Option<u64>) -> Result<Value, ClientError> {
            Ok(json!({ "method": method }))
        }
        fn notify(&mut self, _method: &str, _params: Option<Value>) {}
        fn respond(&mut self, _id: &RequestId, _result: Value) {}
        fn respond_error(&mut self, _id: &RequestId, _error: RpcError) {}
        fn next_event(&mut self) -> Option<ClientEvent> {
            None
        }
    }

    fn client() -> SharedClient {
        Arc::new(Mutex::new(Box::new(FakeClient(Capabilities::default()))))
    }

    fn call(scope: &'static str, ctx: Option<&str>, name: &str, args: Vec<Value>) -> HostCall {
        HostCall::new(scope, ctx, name, args)
    }

    #[test]
    fn answers_registered_ports_and_refuses_unknown_ones_with_the_app_text() {
        let ports = AgentPorts::new();
        ports.answer("turns", "store.get", |request| Ok(json!({ "id": request.str_arg(0)? })));
        assert_eq!(ports.handle(&call("turns", None, "store.get", vec![json!("a1")])), Ok(json!({ "id": "a1" })));
        assert_eq!(ports.handle(&call("turns", None, "store.nope", vec![])), Err("The app has no port store.nope.".into()));
        assert_eq!(ports.handle(&call("turns", None, "nodot", vec![])), Err("Bad port name nodot.".into()));
        assert_eq!(
            ports.handle(&call("drain", None, "store.get", vec![json!("a1")])),
            Err("The app has no port store.get.".into()),
            "each scope has its own table"
        );
        assert_eq!(ports.answered("turns"), ["store.get"]);
    }

    #[test]
    fn passes_clients_by_id_both_ways_and_sends_client_ports_to_the_requests_client() {
        let ports = AgentPorts::new();
        let first = client();
        let second = client();
        assert_eq!(
            ports.encode_client(&first, "codex", true),
            json!({ "$client": "c1", "provider": "codex", "readsHistory": true })
        );
        assert_eq!(ports.encode_client(&first, "codex", true)["$client"], "c1");
        assert_eq!(ports.encode_client(&second, "claude", false)["$client"], "c2");
        let back = ports.decode_client(&json!({ "$client": "c1" })).unwrap().unwrap();
        assert!(Arc::ptr_eq(&back, &first));
        assert!(ports.decode_client(&json!({ "$client": "c1", "other": 1 })).unwrap().is_none());
        ports.answer("turns", "client.request", |request| {
            let client = request.client()?;
            let mut client = lock(&client);
            client.request(request.str_arg(0)?, Value::Null, None).map_err(|error| format!("{error:?}"))
        });
        ports.open("turns", "n1", Some(second.clone()));
        assert_eq!(
            ports.handle(&call("turns", Some("n1"), "client.request", vec![json!("turn/start")])),
            Ok(json!({ "method": "turn/start" }))
        );
        assert_eq!(
            ports.handle(&call("turns", Some("n2"), "client.request", vec![json!("x")])),
            Err("No client for client.request.".into())
        );
        drop(back);
        drop(first);
        assert_eq!(
            ports.decode_client(&json!({ "$client": "c1" })).map(|found| found.is_some()),
            Err("The client c1 is gone.".into())
        );
    }

    #[test]
    fn a_handler_that_answers_a_client_makes_it_the_requests_client() {
        let ports = AgentPorts::new();
        let kept = client();
        let answer = kept.clone();
        ports.answer("turns", "providers.clientForAgent", move |request| Ok(request.encode_client(&answer, "codex", true)));
        ports.answer("turns", "client.running", |request| Ok(json!(lock(&request.client()?).running())));
        ports.open("turns", "r1", None);
        assert_eq!(
            ports.handle(&call("turns", Some("r1"), "providers.clientForAgent", vec![json!({ "id": "a" })])),
            Ok(json!({ "$client": "c1", "provider": "codex", "readsHistory": true }))
        );
        assert_eq!(ports.handle(&call("turns", Some("r1"), "client.running", vec![])), Ok(json!(true)));
        drop(kept);
    }

    #[test]
    fn refuses_every_late_port_call_of_an_ended_engine_request_and_serves_others() {
        let ports = AgentPorts::new();
        ports.answer("turns", "x.y", |_| Ok(json!(1)));
        ports.open("turns", "r1", None);
        assert_eq!(ports.handle(&call("turns", Some("r1"), "x.y", vec![])), Ok(json!(1)));
        ports.close("turns", "r1");
        assert_eq!(
            ports.handle(&call("turns", Some("r1"), "x.y", vec![])),
            Err("The engine request r1 has ended, so the app refuses its late port call x.y.".into())
        );
        assert_eq!(ports.handle(&call("turns", Some("r2"), "x.y", vec![])), Ok(json!(1)));
        assert_eq!(ports.handle(&call("turns", None, "x.y", vec![])), Ok(json!(1)));
    }

    #[test]
    fn serial_requests_keep_one_context_until_a_call_of_another_request_comes() {
        let ports = AgentPorts::new();
        ports.set_serial("turns");
        let kept = client();
        let answer = kept.clone();
        ports.answer("turns", "providers.clientForAgent", move |request| Ok(request.encode_client(&answer, "codex", false)));
        ports.answer("turns", "client.running", |request| Ok(json!(lock(&request.client()?).running())));
        ports.handle(&call("turns", Some("t1"), "providers.clientForAgent", vec![])).unwrap();
        assert_eq!(ports.handle(&call("turns", Some("t1"), "client.running", vec![])), Ok(json!(true)));
        assert_eq!(
            ports.handle(&call("turns", Some("t2"), "client.running", vec![])),
            Err("No client for client.running.".into())
        );
        assert_eq!(
            ports.handle(&call("turns", Some("t1"), "client.running", vec![])),
            Err("No client for client.running.".into()),
            "the context of t1 ended when t2 came"
        );
        drop(kept);
    }

    #[test]
    fn errors_cross_as_error_values() {
        assert_eq!(error_text(&encode_error("boom")), Some("boom"));
        assert_eq!(error_text(&json!({ "$error": "boom", "x": 1 })), None);
    }

    #[test]
    fn engine_events_go_to_their_handler() {
        let ports = AgentPorts::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        ports.on_event("runtime:turns.changed", move |payload| lock(&sink).push(payload.clone()));
        assert!(ports.notify("runtime:turns.changed", &json!({ "cause": "timer" })));
        assert!(ports.notify("runtime:unknown", &json!(1)));
        assert_eq!(*lock(&seen), vec![json!({ "cause": "timer" })]);
    }
}
