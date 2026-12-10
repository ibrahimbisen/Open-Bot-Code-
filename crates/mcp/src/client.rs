//! The MCP client of `@modelcontextprotocol/sdk` 1.32.1 (`Protocol` of `shared/protocol.js` and `Client` of
//! `client/index.js`) for the calls that the app makes: `connect` (`initialize`, then `notifications/initialized`),
//! requests with their time limit and cancellation, `tools/call`, and `close`.
//!
//! Requests get ids 0, 1, 2, ... A request ends with the server's answer, with `MCP error -32001: Request timed out`
//! after its limit (60 seconds unless the call sets one), or when the caller's signal ends it; the last two send
//! `notifications/cancelled`. When the transport closes, every open request fails with
//! `MCP error -32000: Connection closed`. The server's `ping` is answered; other server requests get
//! `Method not found`.
use crate::schema::{self, Schema};
use crate::{BoxFuture, Failure};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// `DEFAULT_REQUEST_TIMEOUT_MSEC`.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_millis(60_000);

/// `LATEST_PROTOCOL_VERSION`.
pub const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";

/// `SUPPORTED_PROTOCOL_VERSIONS`.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 5] = [LATEST_PROTOCOL_VERSION, "2025-06-18", "2025-03-26", "2024-11-05", "2024-10-07"];

/// `ErrorCode.ConnectionClosed`.
pub const CONNECTION_CLOSED: i64 = -32000;
/// `ErrorCode.RequestTimeout`.
pub const REQUEST_TIMEOUT: i64 = -32001;
/// `ErrorCode.MethodNotFound`.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// `ErrorCode.UrlElicitationRequired`.
pub const URL_ELICITATION_REQUIRED: i64 = -32042;

/// What a transport reports (`onmessage`, `onerror`, `onclose`).
#[derive(Debug, Clone, PartialEq)]
pub enum TransportEvent {
    Message(Value),
    Error(Failure),
    Closed,
}

/// Where a transport sends its reports.
pub type Events = mpsc::UnboundedSender<TransportEvent>;

/// A transport (`Transport` of the SDK).
pub trait Transport: Send + Sync {
    /// `start()`: from here on the transport reports to `events`.
    fn start(&self, events: Events) -> BoxFuture<'_, Result<(), Failure>>;
    /// `send(message)`.
    fn send(&self, message: Value) -> BoxFuture<'_, Result<(), Failure>>;
    /// `close()`.
    fn close(&self) -> BoxFuture<'_, ()>;
    /// `setProtocolVersion(version)` (HTTP transports send it in each request).
    fn set_protocol_version(&self, _version: &str) {}
    /// `transport.sessionId !== undefined` (a reconnect skips `initialize`).
    fn has_session(&self) -> bool {
        false
    }
}

/// `McpError.fromError(code, message, data)`.
pub fn mcp_error_from(code: i64, message: &str, data: Option<Value>) -> Failure {
    let elicitations = code == URL_ELICITATION_REQUIRED
        && data.as_ref().and_then(|data| data.get("elicitations")).is_some_and(|value| !value.is_null() && value != &Value::Bool(false));
    let mut failure = Failure::mcp(code, message, data);
    if elicitations {
        failure.class = "UrlElicitationRequiredError";
    }
    failure
}

/// The options of one request.
#[derive(Debug, Clone, Default)]
pub struct RequestOptions {
    /// `timeout` (60 seconds when `None`).
    pub timeout: Option<Duration>,
    /// `signal`.
    pub signal: Option<CancellationToken>,
}

type Answer = Result<Value, Failure>;

struct State {
    transport: Option<Arc<dyn Transport>>,
    pending: HashMap<i64, oneshot::Sender<Answer>>,
}

struct Inner {
    client_info: Value,
    state: Mutex<State>,
    next_id: AtomicI64,
}

/// `Client` of the SDK (capabilities `{}`).
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

impl Client {
    /// `new Client({ name, version }, { capabilities: {} })`.
    pub fn new(name: &str, version: &str) -> Self {
        Self {
            inner: Arc::new(Inner {
                client_info: json!({ "name": name, "version": version }),
                state: Mutex::new(State { transport: None, pending: HashMap::new() }),
                next_id: AtomicI64::new(0),
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn transport(&self) -> Option<Arc<dyn Transport>> {
        self.state().transport.clone()
    }

    /// `connect(transport, { signal })`: starts the transport, then `initialize` (closing the client when it fails).
    pub async fn connect(&self, transport: Arc<dyn Transport>, signal: Option<CancellationToken>) -> Result<(), Failure> {
        {
            let mut state = self.state();
            if state.transport.is_some() {
                return Err(Failure::error(
                    "Already connected to a transport. Call close() before connecting to a new transport, or use a separate Protocol instance per connection.",
                ));
            }
            state.transport = Some(Arc::clone(&transport));
        }
        let (events, receiver) = mpsc::unbounded_channel();
        tokio::spawn(route(Arc::downgrade(&self.inner), Arc::clone(&transport), receiver));
        transport.start(events).await?;
        if transport.has_session() {
            return Ok(());
        }
        let initialized = async {
            let params = json!({
                "protocolVersion": LATEST_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": self.inner.client_info,
            });
            let options = RequestOptions { timeout: None, signal };
            let result = self.request("initialize", Some(params), &schema::initialize_result(), options).await?;
            let version = result.get("protocolVersion").and_then(Value::as_str).unwrap_or_default().to_owned();
            if !SUPPORTED_PROTOCOL_VERSIONS.contains(&version.as_str()) {
                return Err(Failure::error(format!("Server's protocol version is not supported: {version}")));
            }
            transport.set_protocol_version(&version);
            self.notification("notifications/initialized", None).await
        };
        match initialized.await {
            Ok(()) => Ok(()),
            Err(failure) => {
                let client = self.clone();
                tokio::spawn(async move { client.close().await });
                Err(failure)
            }
        }
    }

    /// `notification({ method, params })`.
    pub async fn notification(&self, method: &str, params: Option<Value>) -> Result<(), Failure> {
        let Some(transport) = self.transport() else {
            return Err(Failure::error("Not connected"));
        };
        let mut message = json!({ "method": method, "jsonrpc": "2.0" });
        if let Some(params) = params {
            message["params"] = params;
        }
        transport.send(message).await
    }

    /// `request({ method, params }, schema, options)`: the parsed result.
    pub async fn request(&self, method: &str, params: Option<Value>, schema: &Schema, options: RequestOptions) -> Result<Value, Failure> {
        let Some(transport) = self.transport() else {
            return Err(Failure::error("Not connected"));
        };
        if options.signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
            return Err(Failure::aborted());
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let mut message = json!({ "method": method });
        if let Some(params) = params {
            message["params"] = params;
        }
        message["jsonrpc"] = json!("2.0");
        message["id"] = json!(id);
        let (sender, mut receiver) = oneshot::channel();
        self.state().pending.insert(id, sender);
        let timeout = options.timeout.unwrap_or(DEFAULT_REQUEST_TIMEOUT);
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        let cancelled = async {
            match &options.signal {
                Some(token) => token.cancelled().await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(cancelled);
        let send = transport.send(message);
        tokio::pin!(send);
        let mut sent = false;
        loop {
            tokio::select! {
                biased;
                answer = &mut receiver => {
                    return match answer {
                        Ok(Ok(result)) => schema::check(schema, &result),
                        Ok(Err(failure)) => Err(failure),
                        Err(_) => Err(Failure::mcp(CONNECTION_CLOSED, "Connection closed", None)),
                    };
                }
                result = &mut send, if !sent => {
                    sent = true;
                    result?;
                }
                () = &mut deadline => {
                    let reason = Failure::mcp(REQUEST_TIMEOUT, "Request timed out", Some(json!({ "timeout": timeout.as_millis() as u64 })));
                    return Err(self.cancel(&transport, id, reason).await);
                }
                () = &mut cancelled => {
                    let reason = Failure::aborted();
                    return Err(self.cancel(&transport, id, reason).await);
                }
            }
        }
    }

    /// `cancel(reason)` of a request: forgets it, tells the server, and gives the failure.
    async fn cancel(&self, transport: &Arc<dyn Transport>, id: i64, reason: Failure) -> Failure {
        self.state().pending.remove(&id);
        let note = json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": { "requestId": id, "reason": reason.to_js_string() },
        });
        let transport = Arc::clone(transport);
        tokio::spawn(async move {
            let _ = transport.send(note).await;
        });
        if reason.is("McpError") { reason } else { Failure::mcp(REQUEST_TIMEOUT, &reason.to_js_string(), None) }
    }

    /// `callTool({ name, arguments }, CallToolResultSchema, options)`.
    pub async fn call_tool(&self, name: &str, arguments: &Value, options: RequestOptions) -> Result<Value, Failure> {
        let params = json!({ "name": name, "arguments": arguments });
        self.request("tools/call", Some(params), &schema::call_tool_result(), options).await
    }

    /// `close()`: closes the transport.
    pub async fn close(&self) {
        if let Some(transport) = self.transport() {
            transport.close().await;
        }
    }
}

/// The message loop of a connection (`transport.onmessage`, `onclose`).
async fn route(inner: std::sync::Weak<Inner>, transport: Arc<dyn Transport>, mut events: mpsc::UnboundedReceiver<TransportEvent>) {
    while let Some(event) = events.recv().await {
        let Some(inner) = inner.upgrade() else { return };
        match event {
            TransportEvent::Error(_) => {}
            TransportEvent::Closed => {
                let pending = {
                    let mut state = inner.state.lock().unwrap_or_else(PoisonError::into_inner);
                    if state.transport.as_ref().is_some_and(|current| Arc::ptr_eq(current, &transport)) {
                        state.transport = None;
                    }
                    std::mem::take(&mut state.pending)
                };
                for (_, sender) in pending {
                    let _ = sender.send(Err(Failure::mcp(CONNECTION_CLOSED, "Connection closed", None)));
                }
                return;
            }
            TransportEvent::Message(message) => on_message(&inner, &transport, message),
        }
    }
}

/// `Number(id)` of a response id.
fn response_id(id: Option<&Value>) -> Option<i64> {
    match id? {
        Value::Number(number) => number.as_i64().or_else(|| number.as_f64().filter(|n| n.fract() == 0.0).map(|n| n as i64)),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn on_message(inner: &Inner, transport: &Arc<dyn Transport>, message: Value) {
    let has_method = message.get("method").is_some_and(Value::is_string);
    let is_response = !has_method && (message.get("result").is_some() || message.get("error").is_some());
    if is_response {
        let Some(id) = response_id(message.get("id")) else { return };
        let sender = inner.state.lock().unwrap_or_else(PoisonError::into_inner).pending.remove(&id);
        let Some(sender) = sender else { return };
        let answer = match message.get("error") {
            Some(error) => Err(mcp_error_from(
                error.get("code").and_then(Value::as_f64).unwrap_or(0.0) as i64,
                error.get("message").and_then(Value::as_str).unwrap_or_default(),
                error.get("data").cloned(),
            )),
            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        };
        let _ = sender.send(answer);
        return;
    }
    let Some(id) = message.get("id").cloned().filter(|_| has_method) else { return };
    let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
    let reply = if method == "ping" {
        json!({ "result": {}, "jsonrpc": "2.0", "id": id })
    } else {
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": METHOD_NOT_FOUND, "message": "Method not found" } })
    };
    let transport = Arc::clone(transport);
    tokio::spawn(async move {
        let _ = transport.send(reply).await;
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The server of a [`Scripted`] transport: the answer to each message, if any.
    pub type Answerer = Box<dyn Fn(&Value) -> Option<Value> + Send + Sync>;

    /// A transport whose server answers from a function.
    pub struct Scripted {
        pub events: Mutex<Option<Events>>,
        pub sent: Mutex<Vec<Value>>,
        pub answer: Answerer,
    }

    impl Transport for Scripted {
        fn start(&self, events: Events) -> BoxFuture<'_, Result<(), Failure>> {
            *self.events.lock().expect("events") = Some(events);
            Box::pin(async { Ok(()) })
        }

        fn send(&self, message: Value) -> BoxFuture<'_, Result<(), Failure>> {
            self.sent.lock().expect("sent").push(message.clone());
            if let Some(reply) = (self.answer)(&message)
                && let Some(events) = self.events.lock().expect("events").as_ref()
            {
                let _ = events.send(TransportEvent::Message(reply));
            }
            Box::pin(async { Ok(()) })
        }

        fn close(&self) -> BoxFuture<'_, ()> {
            if let Some(events) = self.events.lock().expect("events").take() {
                let _ = events.send(TransportEvent::Closed);
            }
            Box::pin(async {})
        }
    }

    fn server(message: &Value) -> Option<Value> {
        let id = message.get("id")?.clone();
        match message["method"].as_str()? {
            "initialize" => Some(json!({ "jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": { "name": "s", "version": "1" } } })),
            "tools/call" => Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32602, "message": "Bad" } })),
            _ => None,
        }
    }

    #[tokio::test]
    async fn connects_calls_and_times_out() {
        let transport = Arc::new(Scripted { events: Mutex::new(None), sent: Mutex::new(Vec::new()), answer: Box::new(server) });
        let client = Client::new("codebot-probe", "1");
        client.connect(Arc::clone(&transport) as Arc<dyn Transport>, None).await.expect("connected");
        let failure = client.call_tool("x", &json!({}), RequestOptions::default()).await.expect_err("refused");
        assert_eq!(failure.message, "MCP error -32602: Bad");
        let options = RequestOptions { timeout: Some(Duration::from_millis(20)), signal: None };
        let failure = client.request("tools/list", None, &schema::listed_tools_page(), options).await.expect_err("late");
        assert_eq!(failure.message, "MCP error -32001: Request timed out");
        tokio::time::sleep(Duration::from_millis(20)).await;
        let sent = transport.sent.lock().expect("sent").clone();
        assert_eq!(sent[0]["id"], 0);
        assert_eq!(sent[1], json!({ "method": "notifications/initialized", "jsonrpc": "2.0" }));
        assert_eq!(sent[4]["params"], json!({ "requestId": 2, "reason": "McpError: MCP error -32001: Request timed out" }));
        let pending = {
            let client = client.clone();
            tokio::spawn(async move { client.request("tools/list", None, &schema::listed_tools_page(), RequestOptions::default()).await })
        };
        tokio::time::sleep(Duration::from_millis(10)).await;
        client.close().await;
        let failure = pending.await.expect("joined").expect_err("closed");
        assert_eq!(failure.message, "MCP error -32000: Connection closed");
    }
}
