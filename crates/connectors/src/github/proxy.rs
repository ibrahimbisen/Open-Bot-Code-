use super::http;
use crate::effects::Pending;
use bytes::Bytes;
use http_body_util::channel::{Channel, Sender};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Body, Frame, Incoming, SizeHint};
use hyper::{Request, Response, StatusCode};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_util::sync::{CancellationToken, DropGuard};

const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const KEEP_ALIVE: Duration = Duration::from_secs(15);
const MAX_BATCH_SIZE: usize = 100;
pub const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 5] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05", "2024-10-07"];
const MCP_RESULT_TEXT_LIMIT: usize = 40_000;
const MISSING_PERMISSION: &str = "Resource not accessible by integration";
const REPOSITORY_CREATION_HINT: &str = "CodeBot cannot create repositories for this owner. GitHub needs the \"Administration: write\" permission of the CodeBotGit app on that account. An owner of the account installs CodeBotGit there, or approves its pending permission request, in GitHub settings: Applications > Installed GitHub Apps (for an organization, in the organization settings). Organization policy can also block repository creation. Tell the user this, and do not try another credential. The user can also create the repository on github.com.";
const MCP_RESULT_MORE: &str = "To read more, call the tool again with its pagination or filter arguments, such as a smaller page size or the next page. For a large file, clone the repository and read the file there.";
const INTERNAL_ERROR: &str = "Internal GitHub MCP proxy error.";

static NOT_FOUND_OR_REFUSED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u:\b)40[34](?-u:\b)|Not Found").expect("regex"));
static RATE_LIMIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)rate limit").expect("regex"));
static SAML_ENFORCEMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)SAML enforcement").expect("regex"));
static RESOURCE_REPOSITORY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^repo://([^/]+)/([^/]+)/").expect("regex"));

fn not_visible_hint(repository: &str) -> String {
    format!(
        "CodeBot cannot see {repository} on GitHub. It does not exist, or it is a private repository where the CodeBot GitHub App is not installed: GitHub then answers \"Not Found\", and git answers \"Write access to repository not granted\". Check the owner and the name. When they are correct, tell the user to add the repository in CodeBot: Marketplace > Apps > GitHub > Choose repositories."
    )
}

fn single_sign_on_hint(owner: &str) -> String {
    format!(
        "GitHub refused this request because the organization {owner} uses single sign-on (SAML), and the GitHub sign-in of CodeBot does not have single sign-on access to it. This happens when the user signed in to GitHub in CodeBot while their browser had no active single sign-on session for the organization. Repository permissions are not the cause, and the \"grant your OAuth token\" step in the GitHub message does not apply to CodeBot. Do not try another credential. Tell the user to: 1. Open https://github.com/orgs/{}/sso in their browser and complete the single sign-on. 2. In CodeBot, open Marketplace > Apps > GitHub and click \"Disconnect\". On the GitHub page that opens, revoke CodeBotGit. 3. Click \"Connect GitHub\" and enter the code in the same browser. Then try again.",
        super::encode_component(owner)
    )
}

/// `canRead(owner, repository, signal)`: whether the user may read the repository (`None`: not known).
pub type ReadCheck = Pending<Option<bool>>;
pub type CanRead = Arc<dyn Fn(String, String, CancellationToken) -> ReadCheck + Send + Sync>;

/// `botToken(owner, repository)`: the GitHub App token of the repository's installation, if any.
pub type BotToken = Arc<dyn Fn(&str, &str) -> Option<String> + Send + Sync>;

pub struct ProxyHooks {
    pub secret: Arc<dyn Fn() -> String + Send + Sync>,
    pub user_token: Arc<dyn Fn() -> Pending<Option<String>> + Send + Sync>,
    pub bot_token: BotToken,
    pub can_read: CanRead,
    pub refused: Arc<dyn Fn(&str) + Send + Sync>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpstreamError {
    Http { status: i64, message: String },
    Rpc { code: i64, message: String, data: Option<Value> },
    Failed(String),
}

impl UpstreamError {
    fn refused(&self) -> bool {
        matches!(self, Self::Http { status: 401, .. })
    }

    fn session_gone(&self) -> bool {
        matches!(self, Self::Http { status: 404, .. })
    }

    fn timed_out() -> Self {
        Self::Rpc { code: -32001, message: "MCP error -32001: Request timed out".to_owned(), data: Some(json!({ "timeout": UPSTREAM_TIMEOUT.as_millis() as u64 })) }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Http { message, .. } | Self::Rpc { message, .. } | Self::Failed(message) => message.clone(),
        }
    }

    fn rpc_error(&self) -> Value {
        match self {
            Self::Http { status, message } => json!({ "code": status, "message": message }),
            Self::Rpc { code, message, data } => {
                let mut error = Map::new();
                error.insert("code".into(), json!(code));
                error.insert("message".into(), json!(message));
                if let Some(data) = data {
                    error.insert("data".into(), data.clone());
                }
                Value::Object(error)
            }
            Self::Failed(message) => json!({ "code": -32603, "message": message }),
        }
    }
}

struct Initialized {
    capabilities: Value,
    instructions: Option<String>,
}

struct Upstream {
    url: String,
    token: String,
    session: Mutex<Option<String>>,
    protocol: Mutex<Option<String>>,
    next_id: AtomicU64,
    ready: tokio::sync::OnceCell<Result<Arc<Initialized>, UpstreamError>>,
    closed: CancellationToken,
}

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn media_type(header: Option<&str>) -> String {
    header.unwrap_or_default().split(';').next().unwrap_or_default().trim().to_ascii_lowercase()
}

fn sse_messages(text: &str) -> Vec<Value> {
    let mut messages = Vec::new();
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    for block in normalized.split("\n\n") {
        let mut event: Option<&str> = None;
        let mut data: Vec<&str> = Vec::new();
        for line in block.split('\n') {
            if line.starts_with(':') {
                continue;
            }
            let (field, value) = match line.split_once(':') {
                Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
                None => (line, ""),
            };
            match field {
                "event" => event = Some(value),
                "data" => data.push(value),
                _ => {}
            }
        }
        if data.is_empty() || event.is_some_and(|event| !event.is_empty() && event != "message") {
            continue;
        }
        let joined = data.join("\n");
        if joined.is_empty() {
            continue;
        }
        if let Ok(message) = serde_json::from_str::<Value>(&joined) {
            messages.push(message);
        }
    }
    messages
}

impl Upstream {
    fn new(url: String, token: String) -> Self {
        Self {
            url,
            token,
            session: Mutex::new(None),
            protocol: Mutex::new(None),
            next_id: AtomicU64::new(0),
            ready: tokio::sync::OnceCell::new(),
            closed: CancellationToken::new(),
        }
    }

    fn headers(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let mut builder = builder;
        if let Some(session) = guard(&self.session).clone() {
            builder = builder.header("mcp-session-id", session);
        }
        if let Some(protocol) = guard(&self.protocol).clone() {
            builder = builder.header("mcp-protocol-version", protocol);
        }
        builder
            .header("Authorization", format!("Bearer {}", self.token))
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
    }

    async fn post(&self, message: &Value, cancel: &CancellationToken) -> Result<Option<reqwest::Response>, UpstreamError> {
        let request = self.headers(http::mcp_client().post(&self.url)).body(message.to_string());
        let response = tokio::select! {
            sent = request.send() => sent.map_err(|error| UpstreamError::Failed(http::innermost(&error)))?,
            () = cancel.cancelled() => return Err(UpstreamError::Failed("This operation was aborted".to_owned())),
            () = self.closed.cancelled() => return Err(UpstreamError::Failed("Connection closed".to_owned())),
        };
        if let Some(session) = response.headers().get("mcp-session-id").and_then(|value| value.to_str().ok()).filter(|value| !value.is_empty()) {
            *guard(&self.session) = Some(session.to_owned());
        }
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(UpstreamError::Http { status: i64::from(status.as_u16()), message: format!("Streamable HTTP error: Error POSTing to endpoint: {text}") });
        }
        if status.as_u16() == 202 {
            return Ok(None);
        }
        Ok(Some(response))
    }

    async fn request(&self, method: &str, params: Option<Value>, cancel: &CancellationToken) -> Result<Value, UpstreamError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let mut message = Map::new();
        message.insert("method".into(), json!(method));
        if let Some(params) = params {
            message.insert("params".into(), params);
        }
        message.insert("jsonrpc".into(), json!("2.0"));
        message.insert("id".into(), json!(id));
        let exchange = async {
            let Some(mut response) = self.post(&Value::Object(message), cancel).await? else {
                return Err(UpstreamError::timed_out());
            };
            let kind = media_type(response.headers().get("content-type").and_then(|value| value.to_str().ok()));
            let content_type = response.headers().get("content-type").and_then(|value| value.to_str().ok()).map(str::to_owned);
            let answered = |messages: Vec<Value>| messages.into_iter().find(|message| message.get("id").and_then(Value::as_u64) == Some(id) && (message.get("result").is_some() || message.get("error").is_some()));
            match kind.as_str() {
                "text/event-stream" => {
                    let mut buffer = String::new();
                    loop {
                        let chunk = tokio::select! {
                            chunk = response.chunk() => chunk.map_err(|error| UpstreamError::Failed(http::innermost(&error)))?,
                            () = cancel.cancelled() => return Err(UpstreamError::Failed("This operation was aborted".to_owned())),
                            () = self.closed.cancelled() => return Err(UpstreamError::Failed("Connection closed".to_owned())),
                        };
                        let Some(chunk) = chunk else {
                            return Err(UpstreamError::timed_out());
                        };
                        buffer.push_str(&String::from_utf8_lossy(&chunk));
                        let normalized = buffer.replace("\r\n", "\n");
                        if let Some(end) = normalized.rfind("\n\n") {
                            let complete = &normalized[..end + 2];
                            if let Some(found) = answered(sse_messages(complete)) {
                                return Ok(found);
                            }
                            buffer = normalized[end + 2..].to_owned();
                        }
                    }
                }
                "application/json" => {
                    let bytes = response.bytes().await.map_err(|error| UpstreamError::Failed(http::innermost(&error)))?;
                    let data: Value = serde_json::from_slice(&bytes).map_err(|error| UpstreamError::Failed(error.to_string()))?;
                    let messages = match data {
                        Value::Array(items) => items,
                        other => vec![other],
                    };
                    answered(messages).ok_or_else(UpstreamError::timed_out)
                }
                _ => Err(UpstreamError::Http { status: -1, message: format!("Streamable HTTP error: Unexpected content type: {}", content_type.unwrap_or_else(|| "null".to_owned())) }),
            }
        };
        let answer = tokio::time::timeout(UPSTREAM_TIMEOUT, exchange).await.map_err(|_| UpstreamError::timed_out())??;
        if let Some(error) = answer.get("error") {
            let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32603);
            let text = error.get("message").and_then(Value::as_str).unwrap_or_default();
            return Err(UpstreamError::Rpc { code, message: format!("MCP error {code}: {text}"), data: error.get("data").cloned() });
        }
        Ok(answer.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn notify(&self, method: &str) -> Result<(), UpstreamError> {
        let message = json!({ "method": method, "jsonrpc": "2.0" });
        if let Some(response) = self.post(&message, &CancellationToken::new()).await? {
            drop(response);
        }
        Ok(())
    }

    async fn connect(&self) -> Result<Arc<Initialized>, UpstreamError> {
        let params = json!({
            "protocolVersion": LATEST_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "codebot-github-proxy", "version": "1.0.0" },
        });
        let result = self.request("initialize", Some(params), &CancellationToken::new()).await?;
        let (Some(version), Some(capabilities)) = (result.get("protocolVersion").and_then(Value::as_str), result.get("capabilities").filter(|value| value.is_object()))
        else {
            return Err(UpstreamError::Failed(format!("Server sent invalid initialize result: {result}")));
        };
        if !SUPPORTED_PROTOCOL_VERSIONS.contains(&version) {
            return Err(UpstreamError::Failed(format!("Server's protocol version is not supported: {version}")));
        }
        *guard(&self.protocol) = Some(version.to_owned());
        let initialized = Initialized {
            capabilities: capabilities.clone(),
            instructions: result.get("instructions").and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_owned),
        };
        self.notify("notifications/initialized").await?;
        Ok(Arc::new(initialized))
    }

    async fn ready(&self) -> Result<Arc<Initialized>, UpstreamError> {
        self.ready.get_or_init(|| self.connect()).await.clone()
    }

    fn close(&self) {
        self.closed.cancel();
    }
}

struct Server {
    listener: tokio::task::JoinHandle<()>,
    stop: CancellationToken,
    connections: Arc<tokio::sync::Mutex<tokio::task::JoinSet<()>>>,
}

pub struct GitHubMcpProxy {
    upstream_url: String,
    hooks: ProxyHooks,
    upstreams: Mutex<HashMap<String, Arc<Upstream>>>,
    port: Mutex<Option<u16>>,
    server: Mutex<Option<Server>>,
    me: Weak<GitHubMcpProxy>,
}

type ProxyBody = BoxBody<Bytes, Infallible>;

fn full(status: StatusCode, headers: &[(&str, &str)], body: impl Into<Bytes>) -> Response<ProxyBody> {
    let mut builder = Response::builder().status(status);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder.body(Full::new(body.into()).boxed()).unwrap_or_else(|_| Response::new(Full::new(Bytes::new()).boxed()))
}

fn json_response(status: StatusCode, value: &Value) -> Response<ProxyBody> {
    full(status, &[("content-type", "application/json")], value.to_string())
}

fn rpc_failure(status: StatusCode, code: i64, message: &str) -> Response<ProxyBody> {
    full(status, &[("Content-Type", "application/json")], json!({ "jsonrpc": "2.0", "error": { "code": code, "message": message }, "id": null }).to_string())
}

fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    left.len() == right.len() && bool::from(left.ct_eq(right))
}

fn is_request_id(value: &Value) -> bool {
    value.is_string() || value.as_i64().is_some() || value.as_u64().is_some()
}

fn only_keys(map: &Map<String, Value>, allowed: &[&str]) -> bool {
    map.keys().all(|key| allowed.contains(&key.as_str()))
}

fn valid_message(value: &Value) -> bool {
    let Some(map) = value.as_object() else { return false };
    if map.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return false;
    }
    let params_ok = map.get("params").is_none_or(Value::is_object);
    let method = map.get("method").is_some_and(Value::is_string);
    let id = map.get("id");
    if method && id.is_some_and(is_request_id) && params_ok && only_keys(map, &["jsonrpc", "id", "method", "params"]) {
        return true;
    }
    if method && id.is_none() && params_ok && only_keys(map, &["jsonrpc", "method", "params"]) {
        return true;
    }
    if id.is_some_and(is_request_id) && map.get("result").is_some_and(Value::is_object) && only_keys(map, &["jsonrpc", "id", "result"]) {
        return true;
    }
    if let Some(error) = map.get("error").and_then(Value::as_object) {
        return id.is_none_or(is_request_id)
            && error.get("code").and_then(Value::as_i64).is_some()
            && error.get("message").is_some_and(Value::is_string)
            && only_keys(map, &["jsonrpc", "id", "error"]);
    }
    false
}

fn is_request(message: &Value) -> bool {
    message.get("method").is_some() && message.get("id").is_some()
}

fn is_initialize(message: &Value) -> bool {
    if message.get("method").and_then(Value::as_str) != Some("initialize") || message.get("id").is_none() {
        return false;
    }
    let Some(params) = message.get("params") else { return false };
    let client = params.get("clientInfo");
    params.get("protocolVersion").is_some_and(Value::is_string)
        && params.get("capabilities").is_some_and(Value::is_object)
        && client.and_then(|client| client.get("name")).is_some_and(Value::is_string)
        && client.and_then(|client| client.get("version")).is_some_and(Value::is_string)
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn cut_model_text(text: &str, limit: usize, more: &str) -> Option<(String, String)> {
    let length = utf16_len(text);
    if length <= limit {
        return None;
    }
    let units: Vec<u16> = text.encode_utf16().take(limit).collect();
    let end = if units.last().is_some_and(|unit| (0xd800..=0xdbff).contains(unit)) { limit - 1 } else { limit };
    let kept = String::from_utf16_lossy(&units[..end]);
    Some((kept, format!("[CodeBot cut this result: you got the first {end} of {length} characters. {more}]")))
}

fn error_texts(result: &Value) -> Vec<String> {
    if result.get("isError") != Some(&Value::Bool(true)) {
        return Vec::new();
    }
    result.get("content").and_then(Value::as_array).map(|items| items.iter().filter_map(|item| item.get("text").and_then(Value::as_str).map(str::to_owned)).collect()).unwrap_or_default()
}

fn add_hint(result: &mut Value, hint: &str) {
    if let Some(content) = result.get_mut("content").and_then(Value::as_array_mut) {
        content.push(json!({ "type": "text", "text": hint }));
    }
}

fn add_repository_creation_hint(result: &mut Value) {
    if error_texts(result).iter().any(|text| text.contains(MISSING_PERMISSION)) {
        add_hint(result, REPOSITORY_CREATION_HINT);
    }
}

fn is_not_found_or_refused(result: &Value) -> bool {
    let texts = error_texts(result);
    texts.iter().any(|text| NOT_FOUND_OR_REFUSED.is_match(text)) && !texts.iter().any(|text| RATE_LIMIT.is_match(text))
}

fn is_single_sign_on_refused(result: &Value) -> bool {
    error_texts(result).iter().any(|text| SAML_ENFORCEMENT.is_match(text))
}

fn bound_text_content(result: &mut Value) {
    let Some(content) = result.get_mut("content").and_then(Value::as_array_mut) else { return };
    for item in content {
        let Some(map) = item.as_object_mut() else { continue };
        if map.get("type").and_then(Value::as_str) != Some("text") {
            continue;
        }
        let Some(text) = map.get("text").and_then(Value::as_str) else { continue };
        if let Some((kept, note)) = cut_model_text(text, MCP_RESULT_TEXT_LIMIT, MCP_RESULT_MORE) {
            map.insert("text".into(), json!(format!("{kept}\n{note}")));
        }
    }
}

fn model_visible(tool: &Value) -> bool {
    let visibility = tool.get("_meta").and_then(|meta| meta.get("ui")).filter(|ui| ui.is_object()).and_then(|ui| ui.get("visibility"));
    match visibility.and_then(Value::as_array) {
        Some(list) => list.iter().any(|item| item.as_str() == Some("model")),
        None => true,
    }
}

fn result_message(id: &Value, result: Value) -> Value {
    let mut message = Map::new();
    message.insert("result".into(), result);
    message.insert("jsonrpc".into(), json!("2.0"));
    message.insert("id".into(), id.clone());
    Value::Object(message)
}

fn error_message(id: &Value, error: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

struct SseBody {
    inner: Channel<Bytes>,
    _done: DropGuard,
}

impl Body for SseBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        Pin::new(&mut self.inner).poll_frame(context)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl GitHubMcpProxy {
    pub fn new(upstream_url: String, hooks: ProxyHooks) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            upstream_url,
            hooks,
            upstreams: Mutex::new(HashMap::new()),
            port: Mutex::new(None),
            server: Mutex::new(None),
            me: me.clone(),
        })
    }

    pub fn port(&self) -> Option<u16> {
        *guard(&self.port)
    }

    pub fn url(&self) -> Option<String> {
        self.port().map(|port| format!("http://127.0.0.1:{port}/mcp"))
    }

    pub async fn start(&self, preferred: Option<u16>) -> Result<u16, String> {
        if let Some(port) = self.port() {
            return Ok(port);
        }
        let listener = match TcpListener::bind(("127.0.0.1", preferred.unwrap_or(0))).await {
            Ok(listener) => listener,
            Err(error) if preferred.is_none() => return Err(error.to_string()),
            Err(_) => TcpListener::bind(("127.0.0.1", 0)).await.map_err(|error| error.to_string())?,
        };
        let port = listener.local_addr().map_err(|error| error.to_string())?.port();
        let stop = CancellationToken::new();
        let connections = Arc::new(tokio::sync::Mutex::new(tokio::task::JoinSet::new()));
        let me = self.me.clone();
        let (accepting, tracked) = (stop.clone(), Arc::clone(&connections));
        let task = tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    accepted = listener.accept() => accepted,
                    () = accepting.cancelled() => return,
                };
                let Ok((stream, _)) = accepted else { continue };
                let Some(proxy) = me.upgrade() else { return };
                let closing = accepting.clone();
                tracked.lock().await.spawn(async move {
                    let service = hyper::service::service_fn(move |request| {
                        let proxy = Arc::clone(&proxy);
                        async move { Ok::<_, Infallible>(proxy.handle(request).await) }
                    });
                    let connection = hyper::server::conn::http1::Builder::new().timer(hyper_util::rt::TokioTimer::new()).serve_connection(hyper_util::rt::TokioIo::new(stream), service);
                    tokio::pin!(connection);
                    tokio::select! {
                        _ = connection.as_mut() => {}
                        () = closing.cancelled() => {
                            connection.as_mut().graceful_shutdown();
                            let _ = connection.await;
                        }
                    }
                });
            }
        });
        *guard(&self.server) = Some(Server { listener: task, stop, connections });
        *guard(&self.port) = Some(port);
        Ok(port)
    }

    pub async fn retain(&self, tokens: &HashSet<String>) {
        let removed: Vec<Arc<Upstream>> = {
            let mut upstreams = guard(&self.upstreams);
            let gone: Vec<String> = upstreams.keys().filter(|token| !tokens.contains(*token)).cloned().collect();
            gone.into_iter().filter_map(|token| upstreams.remove(&token)).collect()
        };
        for upstream in removed {
            upstream.close();
        }
    }

    pub async fn stop(&self) {
        self.retain(&HashSet::new()).await;
        let server = guard(&self.server).take();
        *guard(&self.port) = None;
        if let Some(server) = server {
            server.stop.cancel();
            let _ = server.listener.await;
            let mut connections = server.connections.lock().await;
            while connections.join_next().await.is_some() {}
        }
    }

    fn drop_upstream(&self, token: &str, upstream: &Arc<Upstream>) {
        let mut upstreams = guard(&self.upstreams);
        if upstreams.get(token).is_some_and(|known| Arc::ptr_eq(known, upstream)) {
            upstreams.remove(token);
            upstream.close();
        }
    }

    async fn upstream(&self, token: &str) -> Result<(Arc<Upstream>, Arc<Initialized>), UpstreamError> {
        let upstream = Arc::clone(guard(&self.upstreams).entry(token.to_owned()).or_insert_with(|| Arc::new(Upstream::new(self.upstream_url.clone(), token.to_owned()))));
        match upstream.ready().await {
            Ok(initialized) => Ok((upstream, initialized)),
            Err(error) => {
                self.drop_upstream(token, &upstream);
                if error.refused() {
                    (self.hooks.refused)(token);
                }
                Err(error)
            }
        }
    }

    async fn call(&self, token: &str, method: &str, params: Option<Value>, cancel: &CancellationToken) -> Result<Value, UpstreamError> {
        let (upstream, _) = self.upstream(token).await?;
        match upstream.request(method, params.clone(), cancel).await {
            Ok(result) => Ok(result),
            Err(error) => {
                if error.refused() {
                    (self.hooks.refused)(token);
                }
                if !error.session_gone() {
                    return Err(error);
                }
                self.drop_upstream(token, &upstream);
                let (replacement, _) = self.upstream(token).await?;
                replacement.request(method, params, cancel).await
            }
        }
    }

    fn authorized(&self, request: &Request<Incoming>) -> bool {
        let Some(header) = request.headers().get("authorization").and_then(|value| value.to_str().ok()) else {
            return false;
        };
        let Some(candidate) = header.strip_prefix("Bearer ") else {
            return false;
        };
        constant_time_equal(candidate.as_bytes(), (self.hooks.secret)().as_bytes())
    }

    async fn handle(self: Arc<Self>, request: Request<Incoming>) -> Response<ProxyBody> {
        if !self.authorized(&request) {
            return json_response(StatusCode::UNAUTHORIZED, &json!({ "error": "unauthorized" }));
        }
        if request.method() != hyper::Method::POST {
            return full(StatusCode::METHOD_NOT_ALLOWED, &[("allow", "POST")], Bytes::new());
        }
        let Some(user_token) = (self.hooks.user_token)().await else {
            return json_response(StatusCode::SERVICE_UNAVAILABLE, &json!({ "error": "github_not_connected" }));
        };
        let initialized = match self.upstream(&user_token).await {
            Ok((_, initialized)) => initialized,
            Err(error) => {
                tracing::warn!(target: "github-mcp-proxy", cause = %crate::redact::redact_text(&error.message()), "GitHub's MCP server could not be reached.");
                return json_response(StatusCode::BAD_GATEWAY, &json!({ "error": "github_unreachable" }));
            }
        };
        let header = |name: &str| request.headers().get(name).and_then(|value| value.to_str().ok()).map(str::to_owned);
        let accept = header("accept");
        let content_type = header("content-type");
        let protocol = header("mcp-protocol-version");
        let body = match Limited::new(request.into_body(), MAX_BODY_BYTES).collect().await {
            Ok(collected) => collected.to_bytes(),
            Err(_) => return rpc_failure(StatusCode::INTERNAL_SERVER_ERROR, -32603, INTERNAL_ERROR),
        };
        let parsed: Option<Vec<Value>> = if body.is_empty() {
            None
        } else {
            let Ok(value) = serde_json::from_slice::<Value>(&body) else {
                return rpc_failure(StatusCode::INTERNAL_SERVER_ERROR, -32603, INTERNAL_ERROR);
            };
            let messages = match value {
                Value::Array(items) => items,
                other => vec![other],
            };
            if !messages.iter().all(valid_message) {
                return rpc_failure(StatusCode::INTERNAL_SERVER_ERROR, -32603, INTERNAL_ERROR);
            }
            Some(messages)
        };
        let accepts = accept.as_deref().is_some_and(|accept| accept.contains("application/json") && accept.contains("text/event-stream"));
        if !accepts {
            return rpc_failure(StatusCode::NOT_ACCEPTABLE, -32000, "Not Acceptable: Client must accept both application/json and text/event-stream");
        }
        if media_type(content_type.as_deref()) != "application/json" {
            return rpc_failure(StatusCode::UNSUPPORTED_MEDIA_TYPE, -32000, "Unsupported Media Type: Content-Type must be application/json");
        }
        let Some(messages) = parsed else {
            return rpc_failure(StatusCode::BAD_REQUEST, -32700, "Parse error: Invalid JSON");
        };
        if messages.len() > MAX_BATCH_SIZE {
            return rpc_failure(StatusCode::BAD_REQUEST, -32600, &format!("Invalid Request: Batch must not exceed {MAX_BATCH_SIZE} messages"));
        }
        let initializing = messages.iter().any(is_initialize);
        if initializing && messages.len() > 1 {
            return rpc_failure(StatusCode::BAD_REQUEST, -32600, "Invalid Request: Only one initialization request is allowed");
        }
        if !initializing
            && let Some(version) = protocol.as_deref()
            && !SUPPORTED_PROTOCOL_VERSIONS.contains(&version)
        {
            return rpc_failure(
                StatusCode::BAD_REQUEST,
                -32000,
                &format!("Bad Request: Unsupported protocol version: {version} (supported versions: {})", SUPPORTED_PROTOCOL_VERSIONS.join(", ")),
            );
        }
        let requests: Vec<Value> = messages.into_iter().filter(is_request).collect();
        if requests.is_empty() {
            return full(StatusCode::ACCEPTED, &[], Bytes::new());
        }
        let cancel = CancellationToken::new();
        let (sender, channel) = Channel::<Bytes>::new(16);
        let body = SseBody { inner: channel, _done: cancel.clone().drop_guard() };
        tokio::spawn(Arc::clone(&self).answer(requests, user_token, initialized, cancel, sender));
        Response::builder()
            .status(StatusCode::OK)
            .header("Content-Type", "text/event-stream")
            .header("Cache-Control", "no-cache, no-transform")
            .header("Connection", "keep-alive")
            .header("X-Accel-Buffering", "no")
            .body(body.boxed())
            .unwrap_or_else(|_| Response::new(Full::new(Bytes::new()).boxed()))
    }

    async fn answer(self: Arc<Self>, requests: Vec<Value>, user_token: String, initialized: Arc<Initialized>, cancel: CancellationToken, mut sender: Sender<Bytes>) {
        let (answers, mut answered) = tokio::sync::mpsc::unbounded_channel::<Value>();
        let expected = requests.len();
        for request in requests {
            let proxy = Arc::clone(&self);
            let (answers, token, initialized, cancel) = (answers.clone(), user_token.clone(), Arc::clone(&initialized), cancel.clone());
            tokio::spawn(async move {
                let id = request.get("id").cloned().unwrap_or(Value::Null);
                let reply = tokio::select! {
                    reply = proxy.dispatch(&request, &token, &initialized, &cancel) => reply,
                    () = cancel.cancelled() => return,
                };
                let message = match reply {
                    Ok(result) => result_message(&id, result),
                    Err(error) => error_message(&id, error),
                };
                let _ = answers.send(message);
            });
        }
        drop(answers);
        let mut sent = 0;
        let mut keep_alive = tokio::time::interval_at(tokio::time::Instant::now() + KEEP_ALIVE, KEEP_ALIVE);
        while sent < expected {
            tokio::select! {
                message = answered.recv() => {
                    let Some(message) = message else { break };
                    sent += 1;
                    if sender.send_data(Bytes::from(format!("event: message\ndata: {message}\n\n"))).await.is_err() {
                        cancel.cancel();
                        return;
                    }
                }
                _ = keep_alive.tick() => {
                    if sender.send_data(Bytes::from_static(b": keepalive\n\n")).await.is_err() {
                        cancel.cancel();
                        return;
                    }
                }
                () = cancel.cancelled() => return,
            }
        }
    }

    async fn dispatch(&self, request: &Value, user_token: &str, initialized: &Initialized, cancel: &CancellationToken) -> Result<Value, Value> {
        let method = request.get("method").and_then(Value::as_str).unwrap_or_default();
        let params = request.get("params").cloned();
        let has = |name: &str| initialized.capabilities.get(name).is_some_and(|value| !value.is_null() && value != &Value::Bool(false));
        let forward = |token: String, method: &'static str, params: Option<Value>| async move { self.call(&token, method, params, cancel).await.map_err(|error| error.rpc_error()) };
        match method {
            "initialize" => {
                let requested = params.as_ref().and_then(|params| params.get("protocolVersion")).and_then(Value::as_str).unwrap_or_default();
                let version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) { requested } else { LATEST_PROTOCOL_VERSION };
                let mut capabilities = Map::new();
                capabilities.insert("tools".into(), json!({}));
                if has("prompts") {
                    capabilities.insert("prompts".into(), json!({}));
                }
                if has("resources") {
                    capabilities.insert("resources".into(), json!({}));
                }
                let mut result = Map::new();
                result.insert("protocolVersion".into(), json!(version));
                result.insert("capabilities".into(), Value::Object(capabilities));
                result.insert("serverInfo".into(), json!({ "name": "github", "version": "1.0.0" }));
                if let Some(instructions) = &initialized.instructions {
                    result.insert("instructions".into(), json!(instructions));
                }
                Ok(Value::Object(result))
            }
            "ping" => Ok(json!({})),
            "tools/list" => {
                let mut result = forward(user_token.to_owned(), "tools/list", params).await?;
                if let Some(tools) = result.get_mut("tools").and_then(Value::as_array_mut) {
                    tools.retain(model_visible);
                }
                Ok(result)
            }
            "tools/call" => self.call_tool(params, user_token, cancel).await,
            "prompts/list" if has("prompts") => forward(user_token.to_owned(), "prompts/list", params).await,
            "prompts/get" if has("prompts") => forward(user_token.to_owned(), "prompts/get", params).await,
            "resources/list" if has("resources") => forward(user_token.to_owned(), "resources/list", params).await,
            "resources/templates/list" if has("resources") => forward(user_token.to_owned(), "resources/templates/list", params).await,
            "resources/read" if has("resources") => {
                let uri = params.as_ref().and_then(|params| params.get("uri")).and_then(Value::as_str).unwrap_or_default().to_owned();
                let token = RESOURCE_REPOSITORY
                    .captures(&uri)
                    .and_then(|found| (self.hooks.bot_token)(found.get(1).map_or("", |part| part.as_str()), found.get(2).map_or("", |part| part.as_str())))
                    .unwrap_or_else(|| user_token.to_owned());
                forward(token, "resources/read", params).await
            }
            _ => Err(json!({ "code": -32601, "message": "Method not found" })),
        }
    }

    async fn call_tool(&self, params: Option<Value>, user_token: &str, cancel: &CancellationToken) -> Result<Value, Value> {
        if params.as_ref().and_then(|params| params.get("name")).and_then(Value::as_str).is_none() {
            return Err(json!({ "code": -32602, "message": "MCP error -32602: Invalid tools/call request: the tool name is missing" }));
        }
        let arguments = params.as_ref().and_then(|params| params.get("arguments")).filter(|value| value.is_object());
        let owner = arguments.and_then(|arguments| arguments.get("owner")).and_then(Value::as_str).map(str::to_owned);
        let name = arguments.and_then(|arguments| arguments.get("repo")).and_then(Value::as_str).map(str::to_owned);
        let pair = owner.as_deref().zip(name.as_deref()).filter(|(owner, name)| !owner.is_empty() && !name.is_empty());
        let token = pair.and_then(|(owner, name)| (self.hooks.bot_token)(owner, name)).filter(|token| !token.is_empty()).unwrap_or_else(|| user_token.to_owned());
        let tool = params.as_ref().and_then(|params| params.get("name")).and_then(Value::as_str).unwrap_or_default().to_owned();
        let mut result = self.call(&token, "tools/call", params, cancel).await.map_err(|error| error.rpc_error())?;
        if tool == "create_repository" {
            add_repository_creation_hint(&mut result);
        }
        let single_sign_on = owner.is_some() && is_single_sign_on_refused(&result);
        if single_sign_on {
            add_hint(&mut result, &single_sign_on_hint(owner.as_deref().unwrap_or_default()));
        }
        if !single_sign_on
            && token == user_token
            && let Some((owner, name)) = pair
            && is_not_found_or_refused(&result)
            && (self.hooks.can_read)(owner.to_owned(), name.to_owned(), cancel.clone()).await == Some(false)
        {
            add_hint(&mut result, &not_visible_hint(&format!("{owner}/{name}")));
        }
        bound_text_content(&mut result);
        Ok(result)
    }
}
