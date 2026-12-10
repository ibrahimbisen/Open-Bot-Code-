//! The `whatsapp:*` methods of the core: the Rust WhatsApp connector for the TypeScript messaging service
//! (`CODEBOT_RUST_WHATSAPP=1` with `CODEBOT_RUST_CORE=1`; the proxies are `src/main/rust-bridge/whatsapp-*.ts`).
//!
//! The TypeScript `MessagingService` and `WhatsAppConnect` keep their logic. They get a runtime whose device stores
//! and sessions live here (`whatsapp:store.*`, `whatsapp:session.*`), and a driver whose adapter and transport live
//! here (`whatsapp:conn.*`, the same operations and errors as `messaging:conn.*`).
//!
//! - `whatsapp:init {root}`: the folder of the stores (`<userData>/whatsapp`). Every other call needs it.
//! - `whatsapp:store.open {storeId, key, pairing}` → `{state, linked, me}`; `.promote`, `.close`, `.delete`
//!   `{storeId}`; `.closeAll {}`.
//! - `whatsapp:session.start {storeId, codeLink}`, `.stop`, `.logout`, `.pairingCode {phoneNumber}` → code,
//!   `.registered {numbers}` → JIDs or `null`, `.groups` → `[{id, subject}]`, `.send {jid, text}` → message id.
//! - `whatsapp:conn.open {connectionId, credentials}` → `{handle}`; `.identify`, `.call {op, args}`, `.start
//!   {identity, historyConnectionId}`, `.reconnect`, `.stop`, `.close` `{handle}`.
//! - `whatsapp:reply {askId, value}`: the answer to an ask (below).
//!
//! Events: [`HOST_EVENT`] `{type: "opened" | "session", storeId, state, qr, linked, me}` and `{type: "closed",
//! storeId}` mirror every open store; `{type: "ask", askId, question, ...}` asks the TypeScript `WhatsAppConnect`
//! for `rules {workspaceId}` or `pairing {workspaceId, senderId, name}` (answered with `whatsapp:reply` within
//! [`ASK_TIMEOUT`]). [`CONN_EVENT`] `{handle, connectionId, type: "state" | "message" | "action", ...}` are the
//! transport's reports, as `messaging:conn` events are.
//!
//! Tasks (pattern D7): the runtime owns the connection tasks; the host owns the event forwarder and the session
//! mirrors in its `JoinSet`. [`WhatsAppHost::shutdown`] closes everything and waits for them.
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use codebot_bridge::protocol::{code, RpcError};
use codebot_bridge::server::{EventSink as BridgeEvents, Registry};
use codebot_messaging::dispatch::MessagingError;
use codebot_messaging::history::MessagingHistoryStore;
use codebot_messaging::host::{adapter_call, adapter_error_data, HostEvent, ADAPTER_FAILED, UNKNOWN_HANDLE};
use codebot_messaging::types::{
    AdapterError, ConnectionIdentity, ConnectionState, InboundAction, InboundMessage, MessageTarget, MessagingAdapter,
    MessagingTransport, TransportSink,
};
use indexmap::{IndexMap, IndexSet};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::app::adapter::WhatsAppAdapter;
use crate::app::archive::WhatsAppHistory;
use crate::app::driver::create_transport_with;
use crate::app::number::{whatsapp_credentials, WhatsAppCredentials};
use crate::app::runtime::{no_rules, ConnectionHandle, RuntimeObserver, RuntimeOptions, WhatsAppPolicy, WhatsAppRuntime};
use crate::app::senders::{PairingRequested, SenderRules};
use crate::app::transport::WhatsAppTransport;
use crate::compose;
use crate::session::{Outgoing, SendError, SessionEvent, SessionState};
use crate::store::StoreError;

pub const HOST_EVENT: &str = "whatsapp:host";
pub const CONN_EVENT: &str = "whatsapp:conn";

/// A store or session call failed. `data.code` says why: `not_ready` (no `whatsapp:init`), `other_root`,
/// `unreadable` (the key does not open the store), `locked`, `not_open` (the store is not open), `not_connected`,
/// `refused` (with `data.reason`), `failed`.
pub const WHATSAPP_FAILED: i64 = -32020;

/// How long an ask waits for the TypeScript answer before the last known answer is used.
pub const ASK_TIMEOUT: Duration = Duration::from_secs(5);
/// How long `shutdown` waits for the host's tasks.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

pub const METHODS: &[&str] = &[
    "whatsapp:init",
    "whatsapp:reply",
    "whatsapp:store.open",
    "whatsapp:store.promote",
    "whatsapp:store.close",
    "whatsapp:store.delete",
    "whatsapp:store.closeAll",
    "whatsapp:session.start",
    "whatsapp:session.stop",
    "whatsapp:session.logout",
    "whatsapp:session.pairingCode",
    "whatsapp:session.registered",
    "whatsapp:session.groups",
    "whatsapp:session.send",
    "whatsapp:conn.open",
    "whatsapp:conn.identify",
    "whatsapp:conn.call",
    "whatsapp:conn.start",
    "whatsapp:conn.reconnect",
    "whatsapp:conn.stop",
    "whatsapp:conn.close",
];

/// Makes the runtime's options for a folder (the app's: [`RuntimeOptions::app`]; tests dial a local server).
pub type OptionsFactory = Arc<dyn Fn(PathBuf) -> RuntimeOptions + Send + Sync>;

fn failed(reason: &str, message: impl Into<String>) -> RpcError {
    let mut error = RpcError::new(WHATSAPP_FAILED, message);
    error.data = Some(json!({ "code": reason }));
    error
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(code::INVALID_PARAMS, message)
}

fn arg<T: DeserializeOwned>(params: &Value, name: &str) -> Result<T, RpcError> {
    serde_json::from_value(params.get(name).cloned().unwrap_or(Value::Null))
        .map_err(|error| invalid(format!("Parameter {name}: {error}")))
}

fn opt_arg<T: DeserializeOwned>(params: &Value, name: &str) -> Result<Option<T>, RpcError> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => arg(params, name).map(Some),
    }
}

/// `MessagingError` (of `adapter_call`) as a JSON-RPC error: same code, text and data.
fn rpc(error: MessagingError) -> RpcError {
    let mut rpc = RpcError::new(error.code, error.message);
    rpc.data = error.data;
    rpc
}

fn adapter_failed(error: &AdapterError) -> RpcError {
    let mut rpc = RpcError::new(ADAPTER_FAILED, error.to_string());
    rpc.data = Some(adapter_error_data(error));
    rpc
}

fn unknown_handle() -> RpcError {
    RpcError::new(UNKNOWN_HANDLE, "This WhatsApp connection is closed.")
}

fn store_failed(error: &StoreError) -> RpcError {
    match error {
        StoreError::Unreadable => failed("unreadable", error.to_string()),
        StoreError::Locked => failed("locked", error.to_string()),
        _ => failed("failed", error.to_string()),
    }
}

fn session_failed(error: SendError) -> RpcError {
    match error {
        SendError::NotConnected => failed("not_connected", "WhatsApp is not connected."),
        SendError::Refused(reason) => {
            let mut rpc = failed("refused", format!("WhatsApp refused the request: {reason}"));
            rpc.data = Some(json!({ "code": "refused", "reason": reason }));
            rpc
        }
        other => failed("failed", format!("{other:?}")),
    }
}

/// The TypeScript name of a session state (`WhatsAppSessionState`).
pub fn state_name(state: SessionState) -> &'static str {
    match state {
        SessionState::Connecting => "connecting",
        SessionState::Open => "open",
        SessionState::Reconnecting => "reconnecting",
        SessionState::Failing => "failing",
        SessionState::LoggedOut => "logged_out",
        SessionState::Replaced => "replaced",
        SessionState::Unreachable => "unreachable",
        SessionState::Stopped => "stopped",
    }
}

/// `{state, linked, me}` of a store: what the TypeScript proxy reads synchronously.
fn store_view(handle: &ConnectionHandle) -> Map<String, Value> {
    let creds = handle.store.creds();
    let me = creds.me.as_ref().map(|me| json!({ "id": me.id, "name": me.name, "lid": me.lid }));
    let mut view = Map::new();
    view.insert("state".into(), json!(state_name(handle.session.state())));
    view.insert("linked".into(), json!(handle.store.linked()));
    view.insert("me".into(), me.unwrap_or(Value::Null));
    view
}

fn send_event(events: &mpsc::Sender<HostEvent>, name: &'static str, payload: Map<String, Value>) {
    // Bounded: a full queue drops the event rather than block a connection (as `messaging:conn` events).
    if events.try_send(HostEvent { name, payload: Value::Object(payload) }).is_err() {
        tracing::warn!("A WhatsApp event was dropped: the event queue is full or closed.");
    }
}

/// The asks waiting for the TypeScript answer.
struct Asks {
    events: mpsc::Sender<HostEvent>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    next: AtomicU64,
    closed: AtomicBool,
}

impl Asks {
    fn pending(&self) -> MutexGuard<'_, HashMap<u64, oneshot::Sender<Value>>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The answer, or `None` when the app does not answer within [`ASK_TIMEOUT`].
    async fn ask(&self, question: &str, fields: &[(&str, &str)]) -> Option<Value> {
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        let ask_id = self.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.pending().insert(ask_id, sender);
        let mut payload = Map::new();
        payload.insert("type".into(), json!("ask"));
        payload.insert("askId".into(), json!(ask_id));
        payload.insert("question".into(), json!(question));
        for (name, value) in fields {
            payload.insert((*name).into(), json!(value));
        }
        send_event(&self.events, HOST_EVENT, payload);
        let answer = tokio::time::timeout(ASK_TIMEOUT, receiver).await;
        self.pending().remove(&ask_id);
        answer.ok().and_then(Result::ok)
    }

    fn reply(&self, ask_id: u64, value: Value) -> bool {
        match self.pending().remove(&ask_id) {
            Some(waiter) => waiter.send(value).is_ok(),
            None => false,
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.pending().clear();
    }
}

/// The `rules` answer: `WhatsAppSenderRules` with its `Map` and `Set`s as arrays.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RulesAnswer {
    own_number: bool,
    #[serde(default)]
    contacts: Vec<(String, String)>,
    #[serde(default)]
    groups: Vec<String>,
    #[serde(default)]
    read_only: Vec<String>,
}

impl From<RulesAnswer> for SenderRules {
    fn from(answer: RulesAnswer) -> Self {
        SenderRules {
            own_number: answer.own_number,
            contacts: answer.contacts.into_iter().collect::<IndexMap<_, _>>(),
            groups: answer.groups.into_iter().collect::<IndexSet<_>>(),
            read_only: answer.read_only.into_iter().collect(),
        }
    }
}

#[derive(Deserialize)]
struct PairingAnswer {
    code: String,
    created: bool,
}

/// The policy of the TypeScript `WhatsAppConnect`, asked over the bridge. A rules answer is kept for the synchronous
/// reads (`known_rules`) and for an ask that gets no answer.
pub struct BridgePolicy {
    asks: Asks,
    known: Mutex<HashMap<String, SenderRules>>,
    /// The history connection of a number (`policy.history(workspaceId).connectionId`, sent with `conn.start`).
    histories: Mutex<HashMap<String, String>>,
    history: Option<Arc<dyn MessagingHistoryStore>>,
}

impl BridgePolicy {
    fn known(&self) -> MutexGuard<'_, HashMap<String, SenderRules>> {
        self.known.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn histories(&self) -> MutexGuard<'_, HashMap<String, String>> {
        self.histories.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[async_trait]
impl WhatsAppPolicy for BridgePolicy {
    async fn rules(&self, workspace_id: &str) -> SenderRules {
        let answer = self.asks.ask("rules", &[("workspaceId", workspace_id)]).await;
        match answer.and_then(|value| serde_json::from_value::<RulesAnswer>(value).ok()) {
            Some(answer) => {
                let rules = SenderRules::from(answer);
                self.known().insert(workspace_id.to_string(), rules.clone());
                rules
            }
            None => self.known_rules(workspace_id),
        }
    }

    fn known_rules(&self, workspace_id: &str) -> SenderRules {
        self.known().get(workspace_id).cloned().unwrap_or_else(no_rules)
    }

    async fn pairing(&self, workspace_id: &str, sender_id: &str, name: &str) -> Option<PairingRequested> {
        let fields = [("workspaceId", workspace_id), ("senderId", sender_id), ("name", name)];
        let answer = self.asks.ask("pairing", &fields).await?;
        let answer: PairingAnswer = serde_json::from_value(answer).ok()?;
        Some(PairingRequested { code: answer.code, created: answer.created })
    }

    fn history(&self, workspace_id: &str) -> Option<WhatsAppHistory> {
        let connection_id = self.histories().get(workspace_id).cloned()?;
        let store = Arc::clone(self.history.as_ref()?);
        Some(WhatsAppHistory { connection_id, store })
    }
}

/// The task set of the host (D7: owned, cancelled and joined at shutdown).
#[derive(Default)]
struct Tasks {
    set: Mutex<JoinSet<()>>,
    cancel: CancellationToken,
}

impl Tasks {
    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let cancel = self.cancel.clone();
        let mut set = self.set.lock().unwrap_or_else(|e| e.into_inner());
        while set.try_join_next().is_some() {}
        set.spawn(async move {
            tokio::select! {
                _ = cancel.cancelled() => {}
                _ = task => {}
            }
        });
    }

    async fn shutdown(&self) {
        self.cancel.cancel();
        let mut set = std::mem::take(&mut *self.set.lock().unwrap_or_else(|e| e.into_inner()));
        if tokio::time::timeout(SHUTDOWN_GRACE, async { while set.join_next().await.is_some() {} }).await.is_err() {
            set.abort_all();
            while set.join_next().await.is_some() {}
        }
    }
}

/// Mirrors the state, QR code, link and identity of every open store as [`HOST_EVENT`] events.
struct Mirror {
    events: mpsc::Sender<HostEvent>,
    tasks: Arc<Tasks>,
}

impl Mirror {
    fn event(kind: &str, handle: &ConnectionHandle) -> Map<String, Value> {
        let mut payload = store_view(handle);
        payload.insert("type".into(), json!(kind));
        payload.insert("storeId".into(), json!(handle.store_id));
        payload
    }
}

impl RuntimeObserver for Mirror {
    /// `{type: "opened", storeId, state, linked, me}`, then one `{type: "session", storeId, state, linked, me}` per
    /// state change (the state of the change, not a later one) and `{type: "session", storeId, qr, linked, me}` per
    /// QR code, until the store closes.
    fn opened(&self, handle: &Arc<ConnectionHandle>) {
        let mut status = handle.session.subscribe_status();
        send_event(&self.events, HOST_EVENT, Self::event("opened", handle));
        let (events, handle, ended) = (self.events.clone(), Arc::clone(handle), handle.child_token());
        self.tasks.spawn(async move {
            loop {
                // The close cancels first and stops the session after: its last `stopped` is not sent after the
                // `closed` event (a later open of the same store would get it).
                let event = tokio::select! {
                    biased;
                    _ = ended.cancelled() => return,
                    event = status.recv() => event,
                };
                let mut payload = Self::event("session", &handle);
                match event {
                    Some(SessionEvent::State(state)) => {
                        payload.insert("state".into(), json!(state_name(state)));
                    }
                    Some(SessionEvent::Qr(qr)) => {
                        payload.remove("state");
                        payload.insert("qr".into(), json!(qr));
                    }
                    Some(_) => continue,
                    None => return,
                }
                send_event(&events, HOST_EVENT, payload);
            }
        });
    }

    fn closed(&self, store_id: &str) {
        let mut payload = Map::new();
        payload.insert("type".into(), json!("closed"));
        payload.insert("storeId".into(), json!(store_id));
        send_event(&self.events, HOST_EVENT, payload);
    }
}

/// Sends the transport's reports as [`CONN_EVENT`] events.
struct ConnSink {
    events: mpsc::Sender<HostEvent>,
    handle: u64,
    connection_id: String,
}

impl ConnSink {
    fn send(&self, kind: &str, fields: &[(&str, Value)]) {
        let mut payload: Map<String, Value> = fields.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect();
        payload.insert("handle".into(), json!(self.handle));
        payload.insert("connectionId".into(), json!(self.connection_id));
        payload.insert("type".into(), json!(kind));
        send_event(&self.events, CONN_EVENT, payload);
    }
}

impl TransportSink for ConnSink {
    fn state(&self, state: ConnectionState, retry_at: Option<String>) {
        match retry_at {
            Some(at) => self.send("state", &[("state", json!(state)), ("retryAt", json!(at))]),
            None => self.send("state", &[("state", json!(state))]),
        }
    }

    fn message(&self, message: InboundMessage) {
        self.send("message", &[("message", json!(message))]);
    }

    fn action(&self, action: InboundAction) {
        self.send("action", &[("action", json!(action))]);
    }
}

struct Conn {
    connection_id: String,
    credentials: WhatsAppCredentials,
    adapter: Arc<WhatsAppAdapter>,
    transport: Option<Arc<WhatsAppTransport>>,
    /// Held by `conn.start`, `conn.stop`, `conn.close` and the shutdown for their whole run: calls run side by side,
    /// and one transport must not start after another call stopped or replaced it.
    lifecycle: Arc<tokio::sync::Mutex<()>>,
}

/// The first handle or ask id of this process: random (in steps of 2^20, below 2^52 so JavaScript reads it
/// exactly), so the ids of a core that started again do not repeat the last one's. The app may still send an old id
/// after a restart; it then names nothing instead of another connection.
fn first_id() -> u64 {
    (u64::from(rand::random::<u32>()) << 20) + 1
}

/// The `whatsapp:*` methods.
pub struct WhatsAppHost {
    events: mpsc::Sender<HostEvent>,
    options: OptionsFactory,
    policy: Arc<BridgePolicy>,
    runtime: Mutex<Option<Arc<WhatsAppRuntime>>>,
    conns: Mutex<HashMap<u64, Conn>>,
    next: AtomicU64,
    tasks: Arc<Tasks>,
}

/// The app's host: WhatsApp's servers, and the history store of the messaging host (`codebot.db`; `None` keeps no
/// history). Register it with [`register`].
pub fn app_host(history: Option<Arc<dyn MessagingHistoryStore>>) -> (Arc<WhatsAppHost>, mpsc::Receiver<HostEvent>) {
    let (events, receiver) = mpsc::channel(1024);
    (Arc::new(WhatsAppHost::new(events, history, Arc::new(RuntimeOptions::app))), receiver)
}

/// Registers every name of [`METHODS`] and forwards the host's events to the client that called last (the sidecar
/// has one), as the core does for `messaging:*`. Call [`WhatsAppHost::shutdown`] at exit.
pub fn register(registry: &mut Registry, host: Arc<WhatsAppHost>, mut events: mpsc::Receiver<HostEvent>) {
    let target: Arc<Mutex<Option<BridgeEvents>>> = Arc::default();
    let forward = Arc::clone(&target);
    host.tasks.spawn(async move {
        while let Some(event) = events.recv().await {
            let sink = forward.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(sink) = sink {
                sink.emit(event.name, event.payload).await;
            }
        }
    });
    for method in METHODS {
        let host = Arc::clone(&host);
        let target = Arc::clone(&target);
        registry.register(method, move |call| {
            let host = Arc::clone(&host);
            let target = Arc::clone(&target);
            async move {
                *target.lock().unwrap_or_else(|e| e.into_inner()) = Some(call.events.clone());
                host.call(&call.method, call.params).await
            }
        });
    }
}

impl WhatsAppHost {
    pub fn new(
        events: mpsc::Sender<HostEvent>,
        history: Option<Arc<dyn MessagingHistoryStore>>,
        options: OptionsFactory,
    ) -> Self {
        let policy = Arc::new(BridgePolicy {
            asks: Asks {
                events: events.clone(),
                pending: Mutex::default(),
                next: AtomicU64::new(first_id()),
                closed: AtomicBool::new(false),
            },
            known: Mutex::default(),
            histories: Mutex::default(),
            history,
        });
        WhatsAppHost {
            events,
            options,
            policy,
            runtime: Mutex::new(None),
            conns: Mutex::default(),
            next: AtomicU64::new(first_id()),
            tasks: Arc::new(Tasks::default()),
        }
    }

    fn conns(&self) -> MutexGuard<'_, HashMap<u64, Conn>> {
        self.conns.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The runtime (after `whatsapp:init`).
    pub fn runtime(&self) -> Result<Arc<WhatsAppRuntime>, RpcError> {
        self.runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| failed("not_ready", "The WhatsApp runtime has no folder yet (whatsapp:init)."))
    }

    fn open_handle(&self, params: &Value) -> Result<Arc<ConnectionHandle>, RpcError> {
        let store_id: String = arg(params, "storeId")?;
        self.runtime()?.get(&store_id).ok_or_else(|| failed("not_open", "This WhatsApp store is not open."))
    }

    fn conn<T>(&self, params: &Value, read: impl FnOnce(&Conn) -> T) -> Result<T, RpcError> {
        let handle: u64 = arg(params, "handle")?;
        self.conns().get(&handle).map(read).ok_or_else(unknown_handle)
    }

    /// Waits for the other start, stop or close of the connection, then holds its turn.
    async fn lifecycle(&self, handle: u64) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        let lifecycle = self.conns().get(&handle).map(|conn| Arc::clone(&conn.lifecycle))?;
        Some(lifecycle.lock_owned().await)
    }

    /// One `whatsapp:*` call. The session and adapter calls are boxed: their futures are large, and this one stays
    /// small wherever it is awaited.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            "whatsapp:init" => self.init(&params),
            "whatsapp:reply" => {
                let ask_id: u64 = arg(&params, "askId")?;
                let value = params.get("value").cloned().unwrap_or(Value::Null);
                Ok(json!(self.policy.asks.reply(ask_id, value)))
            }
            "whatsapp:store.open" => self.store_open(&params),
            "whatsapp:store.promote" => {
                self.runtime()?.promote(&arg::<String>(&params, "storeId")?);
                Ok(Value::Null)
            }
            "whatsapp:store.close" => {
                self.runtime()?.close(&arg::<String>(&params, "storeId")?);
                Ok(Value::Null)
            }
            "whatsapp:store.delete" => {
                self.runtime()?.delete(&arg::<String>(&params, "storeId")?);
                Ok(Value::Null)
            }
            "whatsapp:store.closeAll" => {
                if let Ok(runtime) = self.runtime() {
                    runtime.close_all();
                }
                Ok(Value::Null)
            }
            "whatsapp:session.start" => {
                let code_link = opt_arg::<bool>(&params, "codeLink")?.unwrap_or(false);
                self.open_handle(&params)?.session.start(code_link);
                Ok(Value::Null)
            }
            "whatsapp:session.stop" => {
                self.open_handle(&params)?.session.stop();
                Ok(Value::Null)
            }
            "whatsapp:session.logout" => {
                let handle = self.open_handle(&params)?;
                Box::pin(handle.session.logout()).await;
                Ok(Value::Null)
            }
            "whatsapp:session.pairingCode" => {
                let phone: String = arg(&params, "phoneNumber")?;
                let handle = self.open_handle(&params)?;
                let code = Box::pin(handle.session.request_pairing_code(&phone)).await;
                code.map(|code| json!(code)).map_err(session_failed)
            }
            "whatsapp:session.registered" => {
                let numbers: Vec<String> = arg(&params, "numbers")?;
                let handle = self.open_handle(&params)?;
                let jids = Box::pin(handle.session.registered(&numbers)).await;
                jids.map(|jids| json!(jids)).map_err(session_failed)
            }
            "whatsapp:session.groups" => {
                let handle = self.open_handle(&params)?;
                let groups = Box::pin(handle.session.groups()).await.map_err(session_failed)?;
                for group in &groups {
                    handle.chats.remember_group(&group.id, Some(&group.subject));
                }
                let list: Vec<Value> =
                    groups.iter().map(|group| json!({ "id": group.id, "subject": group.subject })).collect();
                Ok(Value::Array(list))
            }
            "whatsapp:session.send" => {
                let (jid, text): (String, String) = (arg(&params, "jid")?, arg(&params, "text")?);
                let handle = self.open_handle(&params)?;
                let sent = Box::pin(handle.session.send(&jid, Outgoing::new(compose::text(&text, &[])))).await;
                sent.map(|sent| json!(sent.id)).map_err(session_failed)
            }
            "whatsapp:conn.open" => self.conn_open(&params),
            "whatsapp:conn.identify" => {
                let adapter = self.conn(&params, |conn| Arc::clone(&conn.adapter))?;
                adapter.identify().await.map(|identity| json!(identity)).map_err(|error| adapter_failed(&error))
            }
            "whatsapp:conn.call" => {
                let adapter = self.conn(&params, |conn| Arc::clone(&conn.adapter))?;
                let op: String = arg(&params, "op")?;
                let args = params.get("args").cloned().unwrap_or_else(|| json!({}));
                if op == "rememberPost" {
                    let target: MessageTarget = arg(&args, "target")?;
                    adapter.remember_post(&target, &arg::<String>(&args, "postId")?, &arg::<String>(&args, "text")?);
                    return Ok(Value::Null);
                }
                Box::pin(adapter_call(adapter.as_ref() as &dyn MessagingAdapter, &op, &args)).await.map_err(rpc)
            }
            "whatsapp:conn.start" => Box::pin(self.conn_start(&params)).await,
            "whatsapp:conn.reconnect" => {
                if let Some(transport) = self.conn(&params, |conn| conn.transport.clone())? {
                    transport.reconnect();
                }
                Ok(Value::Null)
            }
            "whatsapp:conn.stop" => {
                let handle: u64 = arg(&params, "handle")?;
                let Some(_turn) = self.lifecycle(handle).await else {
                    return Err(unknown_handle());
                };
                let transport = self.conns().get_mut(&handle).and_then(|conn| conn.transport.take());
                if let Some(transport) = transport {
                    transport.stop().await;
                }
                Ok(Value::Null)
            }
            "whatsapp:conn.close" => {
                let handle: u64 = arg(&params, "handle")?;
                let Some(_turn) = self.lifecycle(handle).await else {
                    return Ok(Value::Null);
                };
                let conn = self.conns().remove(&handle);
                if let Some(transport) = conn.and_then(|conn| conn.transport) {
                    transport.stop().await;
                }
                Ok(Value::Null)
            }
            other => Err(RpcError::new(code::METHOD_NOT_FOUND, format!("Unknown method {other}"))),
        }
    }

    fn init(&self, params: &Value) -> Result<Value, RpcError> {
        let root = PathBuf::from(arg::<String>(params, "root")?);
        let mut slot = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(runtime) = slot.as_ref() {
            return if runtime.root() == root {
                Ok(Value::Null)
            } else {
                Err(failed("other_root", "The WhatsApp runtime already uses another folder."))
            };
        }
        let runtime = WhatsAppRuntime::new((self.options)(root));
        runtime.set_policy(Arc::clone(&self.policy) as Arc<dyn WhatsAppPolicy>);
        runtime.set_observer(Arc::new(Mirror { events: self.events.clone(), tasks: Arc::clone(&self.tasks) }));
        *slot = Some(runtime);
        Ok(Value::Null)
    }

    fn store_open(&self, params: &Value) -> Result<Value, RpcError> {
        let store_id: String = arg(params, "storeId")?;
        let key = B64.decode(arg::<String>(params, "key")?).map_err(|_| invalid("Parameter key: not base64"))?;
        let pairing = opt_arg::<bool>(params, "pairing")?.unwrap_or(false);
        let handle = self.runtime()?.open(&store_id, &key, pairing).map_err(|error| store_failed(&error))?;
        Ok(Value::Object(store_view(&handle)))
    }

    fn conn_open(&self, params: &Value) -> Result<Value, RpcError> {
        let connection_id: String = arg(params, "connectionId")?;
        let values: HashMap<String, String> = opt_arg(params, "credentials")?.unwrap_or_default();
        let credentials = whatsapp_credentials(&values);
        let adapter = Arc::new(WhatsAppAdapter::new(self.runtime()?, credentials.clone()));
        let handle = self.next.fetch_add(1, Ordering::Relaxed);
        let lifecycle = Arc::default();
        self.conns().insert(handle, Conn { connection_id, credentials, adapter, transport: None, lifecycle });
        Ok(json!({ "handle": handle }))
    }

    /// `conn.start`: a new transport for the connection (one that runs is stopped first).
    async fn conn_start(&self, params: &Value) -> Result<Value, RpcError> {
        let handle: u64 = arg(params, "handle")?;
        let identity: ConnectionIdentity = arg(params, "identity")?;
        let history: Option<String> = opt_arg(params, "historyConnectionId")?;
        let Some(_turn) = self.lifecycle(handle).await else {
            return Err(unknown_handle());
        };
        let (connection_id, credentials, old) = {
            let mut conns = self.conns();
            let conn = conns.get_mut(&handle).ok_or_else(unknown_handle)?;
            (conn.connection_id.clone(), conn.credentials.clone(), conn.transport.take())
        };
        if let Some(old) = old {
            old.stop().await;
        }
        {
            let mut histories = self.policy.histories();
            match history {
                Some(connection_id) => histories.insert(identity.workspace_id.clone(), connection_id),
                None => histories.remove(&identity.workspace_id),
            };
        }
        let runtime = self.runtime()?;
        let history = self.policy.history(&identity.workspace_id);
        let transport = create_transport_with(&runtime, &credentials, &identity, history)
            .map_err(|error| adapter_failed(&error))?;
        let sink = Arc::new(ConnSink { events: self.events.clone(), handle, connection_id });
        let attached = match self.conns().get_mut(&handle) {
            Some(conn) => {
                conn.transport = Some(Arc::clone(&transport));
                true
            }
            None => false,
        };
        if !attached {
            // Closed by the shutdown while the transport was made (`conn.close` waits for this turn).
            transport.stop().await;
            return Err(unknown_handle());
        }
        transport.start(sink);
        Ok(Value::Null)
    }

    /// Closes the connections and the runtime and waits for every task (the app quits).
    pub async fn shutdown(&self) {
        self.policy.asks.close();
        let conns: Vec<Conn> = self.conns().drain().map(|(_, conn)| conn).collect();
        for conn in conns {
            // A start that runs attached its transport already, or finds the connection gone.
            let _turn = conn.lifecycle.lock().await;
            if let Some(transport) = conn.transport {
                transport.stop().await;
            }
        }
        let runtime = self.runtime.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(runtime) = runtime {
            runtime.shutdown().await;
        }
        self.tasks.shutdown().await;
    }
}
