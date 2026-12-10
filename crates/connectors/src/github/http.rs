use crate::effects::Pending;
use serde_json::Value;
use std::io::ErrorKind;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_ANSWER_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub timeout: Duration,
}

impl HttpRequest {
    pub fn new(method: &'static str, url: impl Into<String>) -> Self {
        Self { method, url: url.into(), headers: Vec::new(), body: None, timeout: REQUEST_TIMEOUT }
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    Offline,
    Failed(String),
    Aborted,
}

pub trait Http: Send + Sync {
    fn send(&self, request: HttpRequest, cancel: CancellationToken) -> Pending<Result<HttpResponse, HttpError>>;
}

pub type SharedHttp = Arc<dyn Http>;

pub struct SystemHttp;

#[allow(deprecated)]
static TLS: LazyLock<rustls::ClientConfig> = LazyLock::new(|| {
    use rustls_platform_verifier::BuilderVerifierExt;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = || rustls::ClientConfig::builder_with_provider(Arc::clone(&provider)).with_safe_default_protocol_versions().expect("TLS versions");
    match builder().with_platform_verifier() {
        Ok(config) => config.with_no_client_auth(),
        Err(_) => {
            let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            builder().with_root_certificates(roots).with_no_client_auth()
        }
    }
});

static FETCH: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .tls_backend_preconfigured(TLS.clone())
        .no_proxy()
        .redirect(reqwest::redirect::Policy::limited(20))
        .user_agent("node")
        .build()
        .expect("HTTP client")
});

static MCP: LazyLock<reqwest::Client> = LazyLock::new(|| {
    let same_origin = reqwest::redirect::Policy::custom(|attempt| {
        let origin = |url: &url::Url| (url.scheme().to_owned(), url.host_str().map(str::to_owned), url.port_or_known_default());
        let first = attempt.previous().first().map(origin);
        if attempt.previous().len() > 20 || first.is_some_and(|first| first != origin(attempt.url())) { attempt.stop() } else { attempt.follow() }
    });
    reqwest::Client::builder().tls_backend_preconfigured(TLS.clone()).no_proxy().redirect(same_origin).user_agent("node").build().expect("HTTP client")
});

pub fn mcp_client() -> reqwest::Client {
    MCP.clone()
}

pub fn innermost(error: &(dyn std::error::Error + 'static)) -> String {
    let mut current: &(dyn std::error::Error + 'static) = error;
    while let Some(source) = current.source() {
        current = source;
    }
    current.to_string()
}

fn offline_kind(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::TimedOut
            | ErrorKind::NetworkUnreachable
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkDown
            | ErrorKind::NotConnected
    )
}

fn offline(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(error) = current {
        if let Some(io) = error.downcast_ref::<std::io::Error>()
            && offline_kind(io.kind())
        {
            return true;
        }
        let text = error.to_string();
        if text.contains("dns error") || text.contains("failed to lookup address") || text.contains("Connection refused") {
            return true;
        }
        current = error.source();
    }
    false
}

fn failure(error: &reqwest::Error) -> HttpError {
    if error.is_timeout() {
        return HttpError::Failed("The operation was aborted due to timeout".to_owned());
    }
    if offline(error) {
        return HttpError::Offline;
    }
    HttpError::Failed(innermost(error))
}

async fn send(request: HttpRequest) -> Result<HttpResponse, HttpError> {
    let method = reqwest::Method::from_bytes(request.method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut builder = FETCH.request(method, &request.url).timeout(request.timeout);
    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }
    if let Some(body) = request.body {
        builder = builder.body(body);
    }
    let response = builder.send().await.map_err(|error| failure(&error))?;
    let status = response.status().as_u16();
    let body = response.bytes().await.map_err(|error| failure(&error))?;
    if body.len() as u64 > MAX_ANSWER_BYTES {
        return Err(HttpError::Failed("The answer is too large.".to_owned()));
    }
    Ok(HttpResponse { status, body: body.to_vec() })
}

impl Http for SystemHttp {
    fn send(&self, request: HttpRequest, cancel: CancellationToken) -> Pending<Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(HttpError::Aborted);
            }
            tokio::select! {
                answer = send(request) => answer,
                () = cancel.cancelled() => Err(HttpError::Aborted),
            }
        })
    }
}
