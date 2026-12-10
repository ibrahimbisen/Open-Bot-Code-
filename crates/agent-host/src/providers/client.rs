//! The provider clients of the runtime: one async interface ([`RuntimeClient`]) over the clients of `codebot-providers`,
//! the handle that the runtime keeps per client ([`ClientHandle`]: TS compares client objects, here the handle's id),
//! and the sync `AgentClient` of the turn engine ([`SharedClient`]) on the same client and the same ordered events.
use async_trait::async_trait;
use codebot_runtime::agent_client::{self as engine, Capabilities, ClientEvent, Notification, RequestId, ServerRequest};
use serde_json::Value;
use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::mpsc;

/// One item of a client's ordered stream (`notification`, `request`, `diagnostic`, `exit` listeners of TS).
#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeEvent {
    Notification { method: String, params: Value },
    Request { id: Value, method: String, params: Value },
    RequestCancelled { id: Value },
    Diagnostic { message: String, during_stop: bool, stderr: bool },
    Exit { message: String, detail: Option<String> },
}

/// A failed client call, with what the TS error classes tell apart.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientFailure {
    /// `RequestTimeoutError(providerName, method)`.
    Timeout { provider_name: String, method: String },
    /// A JSON-RPC error answer.
    Rpc { code: i64, message: String, data: Option<Value> },
    /// Any other failure (`Error` with this message).
    Other(String),
}

impl ClientFailure {
    pub fn message(&self) -> String {
        match self {
            ClientFailure::Timeout { provider_name, method } => format!("{provider_name} request timed out: {method}"),
            ClientFailure::Rpc { message, .. } | ClientFailure::Other(message) => message.clone(),
        }
    }

    pub fn is_timeout(&self) -> bool {
        matches!(self, ClientFailure::Timeout { .. })
    }
}

/// A running provider client, as the provider runtime drives it.
#[async_trait]
pub trait RuntimeClient: Send + Sync {
    fn provider(&self) -> &str;
    fn capabilities(&self) -> Capabilities;
    fn running(&self) -> bool;
    fn start(&self) -> Result<(), String>;
    async fn request(&self, method: &str, params: Value, timeout: Option<Duration>) -> Result<Value, ClientFailure>;
    fn notify(&self, method: &str, params: Option<Value>);
    fn respond(&self, id: &Value, result: Value);
    fn respond_error(&self, id: &Value, code: i64, message: &str, data: Option<Value>);
    async fn stop(&self);
    /// The event stream; the runtime takes it once, when it binds the client.
    fn take_events(&self) -> Option<mpsc::UnboundedReceiver<RuntimeEvent>>;
    /// `canReleaseProcess?()`: `None` when the client has no such member.
    fn can_release_process(&self) -> Option<bool> {
        None
    }
    /// `runsBackgroundWork?()`.
    fn runs_background_work(&self) -> Option<bool> {
        None
    }
    /// `imageInput?(externalThreadId)`.
    fn image_input(&self, _external_thread_id: &str) -> Option<bool> {
        None
    }
}

/// The sync client of the turn engine (`crates/runtime/src/agent_client.rs`).
pub type SharedClient = Arc<Mutex<Box<dyn engine::AgentClient + Send>>>;

/// The runtime's handle of one client.
pub struct ClientHandle {
    pub id: u64,
    pub client: Arc<dyn RuntimeClient>,
    queue: Arc<Mutex<VecDeque<ClientEvent>>>,
    shared: SharedClient,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ClientHandle {
    pub fn new(client: Arc<dyn RuntimeClient>) -> Arc<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let queue: Arc<Mutex<VecDeque<ClientEvent>>> = Arc::default();
        let adapter = EngineClient {
            capabilities: client.capabilities(),
            client: Arc::clone(&client),
            queue: Arc::clone(&queue),
            handle: tokio::runtime::Handle::try_current().ok(),
        };
        Arc::new(Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            client,
            queue,
            shared: Arc::new(Mutex::new(Box::new(adapter))),
        })
    }

    pub fn provider(&self) -> &str {
        self.client.provider()
    }

    /// The engine's client: the same client, its events in provider order.
    pub fn shared(&self) -> SharedClient {
        Arc::clone(&self.shared)
    }

    /// Hands one event to the engine's stream (the `hooks.bindClient` listeners come first in TS).
    pub fn forward(&self, event: &RuntimeEvent) {
        let item = match event {
            RuntimeEvent::Notification { method, params } => {
                ClientEvent::Notification(Notification { method: method.clone(), params: params.clone() })
            }
            RuntimeEvent::Request { id, method, params } => ClientEvent::Request(ServerRequest {
                method: method.clone(),
                id: request_id(id),
                params: params.clone(),
                detach_after_ms: None,
                subagent: false,
                answer_before_ms: None,
            }),
            RuntimeEvent::RequestCancelled { .. } => return,
            RuntimeEvent::Diagnostic { message, during_stop, stderr } => ClientEvent::Diagnostic {
                message: message.clone(),
                origin: Some(engine::DiagnosticOrigin { during_stop: *during_stop, stderr: *stderr }),
            },
            RuntimeEvent::Exit { message, .. } => ClientEvent::Exit { error: message.clone() },
        };
        lock(&self.queue).push_back(item);
    }
}

fn request_id(id: &Value) -> RequestId {
    match id {
        Value::Number(number) if number.is_i64() => RequestId::Num(number.as_i64().unwrap_or_default()),
        Value::String(text) => RequestId::Str(text.clone()),
        other => RequestId::Str(other.to_string()),
    }
}

fn request_id_value(id: &RequestId) -> Value {
    match id {
        RequestId::Num(number) => Value::from(*number),
        RequestId::Str(text) => Value::from(text.clone()),
    }
}

fn block_on<F: Future>(handle: Option<&tokio::runtime::Handle>, work: F) -> F::Output {
    let current = tokio::runtime::Handle::try_current().ok();
    match (handle, current) {
        (_, Some(current)) => tokio::task::block_in_place(|| current.block_on(work)),
        (Some(handle), None) => handle.block_on(work),
        (None, None) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime for a client call")
            .block_on(work),
    }
}

struct EngineClient {
    capabilities: Capabilities,
    client: Arc<dyn RuntimeClient>,
    queue: Arc<Mutex<VecDeque<ClientEvent>>>,
    handle: Option<tokio::runtime::Handle>,
}

fn engine_error(provider: &str, failure: ClientFailure) -> engine::ClientError {
    match failure {
        ClientFailure::Timeout { method, .. } => engine::ClientError::Timeout { provider: provider.to_string(), method },
        ClientFailure::Rpc { code, message, .. } => engine::ClientError::Rpc(code, message),
        ClientFailure::Other(message) => engine::ClientError::Other(message),
    }
}

impl engine::AgentClient for EngineClient {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    fn running(&self) -> bool {
        self.client.running()
    }

    fn start(&mut self) {
        let _ = self.client.start();
    }

    fn stop(&mut self) -> Result<(), engine::ClientError> {
        let client = Arc::clone(&self.client);
        block_on(self.handle.as_ref(), async move { client.stop().await });
        Ok(())
    }

    fn request(&mut self, method: &str, params: Value, timeout_ms: Option<u64>) -> Result<Value, engine::ClientError> {
        let client = Arc::clone(&self.client);
        let method_name = method.to_string();
        let result = block_on(self.handle.as_ref(), async move {
            client.request(&method_name, params, timeout_ms.map(Duration::from_millis)).await
        });
        result.map_err(|failure| engine_error(self.client.provider(), failure))
    }

    fn notify(&mut self, method: &str, params: Option<Value>) {
        self.client.notify(method, params);
    }

    fn respond(&mut self, id: &RequestId, result: Value) {
        self.client.respond(&request_id_value(id), result);
    }

    fn respond_error(&mut self, id: &RequestId, error: engine::RpcError) {
        self.client.respond_error(&request_id_value(id), error.code, &error.message, error.data);
    }

    fn next_event(&mut self) -> Option<ClientEvent> {
        lock(&self.queue).pop_front()
    }

    fn can_release_process(&self) -> bool {
        self.client.can_release_process().unwrap_or(false)
    }

    fn runs_background_work(&self) -> bool {
        self.client.runs_background_work().unwrap_or(false)
    }

    fn image_input(&self, external_thread_id: &str) -> bool {
        self.client.image_input(external_thread_id).unwrap_or(false)
    }
}

/// [`RuntimeClient`] on the Rust Codex client (`codebot_providers::codex::CodexClient`).
pub struct CodexRuntimeClient {
    client: codebot_providers::codex::CodexClient,
    events: Mutex<Option<mpsc::UnboundedReceiver<codebot_providers::codex::Event>>>,
    stopping: Arc<std::sync::atomic::AtomicBool>,
}

impl CodexRuntimeClient {
    pub fn new(config: codebot_providers::codex::CodexConfig) -> Self {
        let (client, events) = codebot_providers::codex::CodexClient::new(config);
        Self { client, events: Mutex::new(Some(events)), stopping: Arc::default() }
    }
}

fn codex_failure(error: codebot_providers::codex::ClientError) -> ClientFailure {
    use codebot_providers::codex::ClientError as Codex;
    use codebot_providers::rpc::RpcError;
    match error {
        Codex::Rpc(RpcError::Timeout { method, .. }) => ClientFailure::Timeout { provider_name: "Codex".into(), method },
        Codex::Rpc(RpcError::Remote { code, message, data }) => ClientFailure::Rpc { code, message, data },
        other => ClientFailure::Other(other.to_string()),
    }
}

#[async_trait]
impl RuntimeClient for CodexRuntimeClient {
    fn provider(&self) -> &str {
        "codex"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            provider: "codex".into(),
            context_compaction: Some(engine::ContextCompaction::Events),
            turn_context: true,
            ..Capabilities::default()
        }
    }

    fn running(&self) -> bool {
        self.client.running()
    }

    fn start(&self) -> Result<(), String> {
        self.stopping.store(false, Ordering::SeqCst);
        self.client.start().map_err(|error| error.to_string())
    }

    async fn request(&self, method: &str, params: Value, timeout: Option<Duration>) -> Result<Value, ClientFailure> {
        match timeout {
            Some(timeout) => self.client.request_with_timeout(method, params, timeout).await,
            None => self.client.request(method, params).await,
        }
        .map_err(codex_failure)
    }

    fn notify(&self, method: &str, params: Option<Value>) {
        let _ = self.client.notify(method, params.unwrap_or(Value::Null));
    }

    fn respond(&self, id: &Value, result: Value) {
        let _ = self.client.respond(&id_text(id), result);
    }

    fn respond_error(&self, id: &Value, code: i64, message: &str, _data: Option<Value>) {
        let _ = self.client.respond_error(&id_text(id), code, message);
    }

    async fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.client.stop().await;
    }

    fn image_input(&self, _external_thread_id: &str) -> Option<bool> {
        Some(true)
    }

    fn take_events(&self) -> Option<mpsc::UnboundedReceiver<RuntimeEvent>> {
        let mut source = lock(&self.events).take()?;
        let stopping = Arc::clone(&self.stopping);
        let (sender, receiver) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            use codebot_providers::codex::Event;
            while let Some(event) = source.recv().await {
                let mapped = match event {
                    Event::Notification { method, params } => RuntimeEvent::Notification { method, params },
                    Event::Request { id, method, params, .. } => RuntimeEvent::Request { id: Value::from(id), method, params },
                    Event::Diagnostic(message) => {
                        RuntimeEvent::Diagnostic { message, during_stop: stopping.load(Ordering::SeqCst), stderr: true }
                    }
                    Event::Exit { message, detail } => RuntimeEvent::Exit { message, detail },
                };
                if sender.send(mapped).is_err() {
                    break;
                }
            }
        });
        Some(receiver)
    }
}

fn id_text(id: &Value) -> String {
    match id {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
pub mod fake {
    //! A scripted client for the runtime's tests: it answers requests from a script and lets the test send events.
    use super::*;

    pub type Answer = Box<dyn Fn(&str, &Value) -> Option<Result<Value, ClientFailure>> + Send + Sync>;

    pub struct FakeClient {
        pub provider: String,
        pub answer: Answer,
        pub calls: Mutex<Vec<(String, Value, Option<u64>)>>,
        pub notes: Mutex<Vec<String>>,
        running: std::sync::atomic::AtomicBool,
        sender: mpsc::UnboundedSender<RuntimeEvent>,
        receiver: Mutex<Option<mpsc::UnboundedReceiver<RuntimeEvent>>>,
    }

    impl FakeClient {
        pub fn new(provider: &str, answer: Answer) -> Arc<Self> {
            let (sender, receiver) = mpsc::unbounded_channel();
            Arc::new(Self {
                provider: provider.to_string(),
                answer,
                calls: Mutex::default(),
                notes: Mutex::default(),
                running: Default::default(),
                sender,
                receiver: Mutex::new(Some(receiver)),
            })
        }

        pub fn send(&self, event: RuntimeEvent) {
            if matches!(event, RuntimeEvent::Exit { .. }) {
                self.running.store(false, Ordering::SeqCst);
            }
            let _ = self.sender.send(event);
        }
    }

    #[async_trait]
    impl RuntimeClient for FakeClient {
        fn provider(&self) -> &str {
            &self.provider
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { provider: self.provider.clone(), ..Capabilities::default() }
        }
        fn running(&self) -> bool {
            self.running.load(Ordering::SeqCst)
        }
        fn start(&self) -> Result<(), String> {
            lock(&self.notes).push("start".into());
            self.running.store(true, Ordering::SeqCst);
            Ok(())
        }
        async fn request(&self, method: &str, params: Value, timeout: Option<Duration>) -> Result<Value, ClientFailure> {
            lock(&self.calls).push((method.to_string(), params.clone(), timeout.map(|t| t.as_millis() as u64)));
            match (self.answer)(method, &params) {
                Some(answer) => answer,
                None => {
                    tokio::time::sleep(timeout.unwrap_or(Duration::from_secs(3600))).await;
                    Err(ClientFailure::Timeout { provider_name: self.provider.clone(), method: method.to_string() })
                }
            }
        }
        fn notify(&self, method: &str, _params: Option<Value>) {
            lock(&self.notes).push(format!("notify {method}"));
        }
        fn respond(&self, _id: &Value, _result: Value) {}
        fn respond_error(&self, _id: &Value, _code: i64, _message: &str, _data: Option<Value>) {}
        async fn stop(&self) {
            lock(&self.notes).push("stop".into());
            self.running.store(false, Ordering::SeqCst);
        }
        fn take_events(&self) -> Option<mpsc::UnboundedReceiver<RuntimeEvent>> {
            lock(&self.receiver).take()
        }
    }
}
