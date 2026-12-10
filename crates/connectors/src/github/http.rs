use crate::effects::Pending;
use serde_json::Value;
use std::io::ErrorKind;
use std::sync::Arc;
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

fn failure(error: ureq::Error) -> HttpError {
    match error {
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => HttpError::Offline,
        ureq::Error::Io(error) if offline_kind(error.kind()) => HttpError::Offline,
        ureq::Error::Timeout(_) => HttpError::Failed("The operation was aborted due to timeout".to_owned()),
        other => HttpError::Failed(other.to_string()),
    }
}

fn send_blocking(request: &HttpRequest) -> Result<HttpResponse, HttpError> {
    let agent: ureq::Agent =
        ureq::Agent::config_builder().http_status_as_error(false).proxy(None).timeout_global(Some(request.timeout)).build().into();
    let mut builder = ureq::http::Request::builder().method(request.method).uri(&request.url);
    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }
    let built = builder.body(request.body.clone().unwrap_or_default()).map_err(|error| HttpError::Failed(error.to_string()))?;
    let mut response = agent.run(built).map_err(failure)?;
    let status = response.status().as_u16();
    let body = response.body_mut().with_config().limit(MAX_ANSWER_BYTES).read_to_vec().map_err(failure)?;
    Ok(HttpResponse { status, body })
}

impl Http for SystemHttp {
    fn send(&self, request: HttpRequest, cancel: CancellationToken) -> Pending<Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(HttpError::Aborted);
            }
            let work = tokio::task::spawn_blocking(move || send_blocking(&request));
            tokio::select! {
                answer = work => answer.unwrap_or_else(|error| Err(HttpError::Failed(error.to_string()))),
                () = cancel.cancelled() => Err(HttpError::Aborted),
            }
        })
    }
}
