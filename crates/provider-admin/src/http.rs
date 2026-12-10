//! The `fetch` of Electron main for the provider CLI downloads: no system proxy (Node's fetch reads none), up to 20
//! redirects, `User-Agent: node` unless the call sets one. Failures keep what the TypeScript code reads of them: an
//! abort, a timeout or the reason of a network failure. TLS is rustls on the ring provider with the platform's
//! certificate check, and the webpki roots (the Mozilla roots that Node bundles) when that check is not available.
use crate::failure::Failure;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Maps a request address (tests send the downloads to a local server).
pub type Rewrite = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// Why a request did not give a response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// The caller cancelled (`AbortError`).
    Aborted,
    /// The call's own time limit ended (`TimeoutError`).
    TimedOut,
    /// A network failure: `requestFailureReason` of the `TypeError: fetch failed`.
    Network(String),
}

impl FetchError {
    /// The failure that a step without its own mapping fails with (the raw `fetch` rejection).
    pub fn into_failure(self) -> Failure {
        match self {
            FetchError::Aborted => Failure::aborted(),
            FetchError::TimedOut => Failure::named("TimeoutError", "The operation was aborted due to timeout"),
            FetchError::Network(reason) => Failure::caused(
                "fetch failed",
                Failure { reference: Some("network/fetch".to_owned()), ..Failure::message(reason) },
            ),
        }
    }

    /// `requestFailure(url, error)` of the runtime manager.
    pub fn request_failure(self, url: &str) -> Failure {
        let reason = match self {
            FetchError::Aborted => return Failure::aborted(),
            FetchError::TimedOut => "The operation was aborted due to timeout".to_owned(),
            FetchError::Network(reason) => reason,
        };
        let mut failure = Failure::text_with("error.provider.requestFailed", &[("url", url.to_owned()), ("reason", reason)]);
        failure.reference = Some("network/fetch".to_owned());
        failure
    }
}

#[derive(Clone)]
pub struct HttpClient {
    client: reqwest::Client,
    rewrite: Option<Rewrite>,
}

/// One request.
#[derive(Default)]
pub struct Request {
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// `AbortSignal.timeout(ms)` of the call: the response and its body.
    pub timeout: Option<Duration>,
    /// The caller's `AbortSignal`.
    pub cancel: Option<CancellationToken>,
    /// `redirect: "manual"` (the sign-in replay reads the `Location` itself).
    pub manual_redirect: bool,
    /// `method` (`GET` when `None`).
    pub method: Option<String>,
    /// `body`.
    pub body: Option<Vec<u8>>,
}

pub struct Response {
    pub status: u16,
    pub headers: reqwest::header::HeaderMap,
    /// The address after redirects (`response.url`).
    pub url: String,
    inner: Option<reqwest::Response>,
    deadline: Option<tokio::time::Instant>,
    cancel: Option<CancellationToken>,
}

#[allow(deprecated)]
static TLS: LazyLock<rustls::ClientConfig> = LazyLock::new(|| {
    use rustls_platform_verifier::BuilderVerifierExt;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = || {
        rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
    };
    match builder().with_platform_verifier() {
        Ok(config) => config.with_no_client_auth(),
        Err(_) => {
            let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            builder().with_root_certificates(roots).with_no_client_auth()
        }
    }
});

static FOLLOWING: LazyLock<reqwest::Client> = LazyLock::new(|| build(reqwest::redirect::Policy::limited(20)));
static MANUAL: LazyLock<reqwest::Client> = LazyLock::new(|| build(reqwest::redirect::Policy::none()));

fn build(policy: reqwest::redirect::Policy) -> reqwest::Client {
    reqwest::Client::builder()
        .tls_backend_preconfigured(TLS.clone())
        .no_proxy()
        .redirect(policy)
        .user_agent("node")
        .build()
        .expect("HTTP client")
}

impl HttpClient {
    pub fn new(rewrite: Option<Rewrite>) -> Self {
        Self { client: FOLLOWING.clone(), rewrite }
    }

    /// `fetch(url, init)`: the response once its headers came.
    pub async fn fetch(&self, request: Request) -> Result<Response, FetchError> {
        let target = self.rewrite.as_ref().map_or_else(|| request.url.clone(), |rewrite| rewrite(&request.url));
        let client = if request.manual_redirect { MANUAL.clone() } else { self.client.clone() };
        let method = request.method.as_deref().and_then(|method| reqwest::Method::from_bytes(method.as_bytes()).ok()).unwrap_or(reqwest::Method::GET);
        let mut builder = client.request(method, &target);
        if let Some(body) = &request.body {
            builder = builder.body(body.clone());
        }
        for (name, value) in &request.headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        let deadline = request.timeout.map(|timeout| tokio::time::Instant::now() + timeout);
        let send = builder.send();
        let cancelled = async {
            match &request.cancel {
                Some(token) => token.cancelled().await,
                None => std::future::pending().await,
            }
        };
        let timed_out = async {
            match deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };
        let response = tokio::select! {
            result = send => result.map_err(|error| network_error(&error, &target))?,
            () = cancelled => return Err(FetchError::Aborted),
            () = timed_out => return Err(FetchError::TimedOut),
        };
        Ok(Response {
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            url: response.url().to_string(),
            inner: Some(response),
            deadline,
            cancel: request.cancel,
        })
    }
}

fn network_error(error: &reqwest::Error, url: &str) -> FetchError {
    if error.is_timeout() {
        return FetchError::TimedOut;
    }
    let parsed = url::Url::parse(url).ok();
    let host = parsed.as_ref().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default();
    let port = parsed.as_ref().and_then(url::Url::port_or_known_default).unwrap_or_default();
    let text = format!("{error:?}");
    let reason = if error.is_connect() {
        if text.contains("dns error") || text.contains("failed to lookup") || text.contains("nodename nor servname") {
            format!("getaddrinfo ENOTFOUND {host}")
        } else if text.contains("Connection refused") || text.contains("ConnectionRefused") {
            format!("connect ECONNREFUSED {}:{port}", host.trim_start_matches('[').trim_end_matches(']'))
        } else if text.contains("timed out") {
            format!("connect ETIMEDOUT {host}:{port}")
        } else if text.contains("certificate") || text.contains("Certificate") {
            "unable to verify the first certificate".to_owned()
        } else {
            format!("connect ECONNRESET {host}:{port}")
        }
    } else if error.is_redirect() {
        "redirect count exceeded".to_owned()
    } else {
        "other side closed".to_owned()
    };
    FetchError::Network(reason)
}

impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// `response.headers.get(name)`.
    pub fn header(&self, name: &str) -> Option<String> {
        let values: Vec<String> = self
            .headers
            .get_all(name)
            .iter()
            .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
            .collect();
        if values.is_empty() { None } else { Some(values.join(", ")) }
    }

    /// The next body chunk; `None` at the end. `stall` limits the wait for this chunk.
    pub async fn chunk(&mut self, stall: Option<Duration>) -> Result<Option<bytes::Bytes>, ChunkError> {
        let Some(inner) = self.inner.as_mut() else { return Ok(None) };
        let deadline = self.deadline;
        let cancel = self.cancel.clone();
        let read = inner.chunk();
        let cancelled = async {
            match &cancel {
                Some(token) => token.cancelled().await,
                None => std::future::pending().await,
            }
        };
        let timed_out = async {
            match deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };
        let stalled = async {
            match stall {
                Some(stall) => tokio::time::sleep(stall).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            result = read => result.map_err(|_| ChunkError::Fetch(FetchError::Network("terminated".to_owned()))),
            () = cancelled => Err(ChunkError::Fetch(FetchError::Aborted)),
            () = timed_out => Err(ChunkError::Fetch(FetchError::TimedOut)),
            () = stalled => Err(ChunkError::Stalled),
        }
    }

    /// `response.body?.cancel()`.
    pub fn cancel_body(&mut self) {
        self.inner = None;
    }
}

/// Why reading a body chunk failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChunkError {
    Fetch(FetchError),
    /// No data came within the stall limit.
    Stalled,
}

const MAX_METADATA_BYTES: usize = 4 * 1024 * 1024;

/// `readLimitedBody(response, tooLargeMessage)`: at most 4 MiB; `None` for a response without a body (Node gives no
/// body only for status 204, 205 and 304 or a HEAD request).
pub async fn read_limited_body(response: &mut Response, too_large: &str) -> Result<Option<Vec<u8>>, Failure> {
    let declared = response.header("content-length").and_then(|value| js_number(&value)).unwrap_or(0.0);
    if declared > MAX_METADATA_BYTES as f64 {
        response.cancel_body();
        return Err(Failure::message(too_large));
    }
    if matches!(response.status, 204 | 205 | 304) {
        return Ok(None);
    }
    let mut value = Vec::new();
    loop {
        match response.chunk(None).await {
            Ok(Some(chunk)) => {
                if value.len() + chunk.len() > MAX_METADATA_BYTES {
                    response.cancel_body();
                    return Err(Failure::message(too_large));
                }
                value.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(ChunkError::Fetch(error)) => return Err(error.into_failure()),
            Err(ChunkError::Stalled) => return Err(Failure::text("error.provider.downloadStalled")),
        }
    }
    response.cancel_body();
    Ok(Some(value))
}

/// JavaScript `Number(text)` of a header value; `None` for `NaN`.
pub fn js_number(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(0.0);
    }
    trimmed.parse::<f64>().ok()
}

#[cfg(test)]
pub mod mock {
    //! A local HTTP server for tests: each request gets the answer of a handler.
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[derive(Clone, Debug)]
    pub struct Seen {
        pub method: String,
        pub path: String,
        pub headers: Vec<(String, String)>,
        pub body: String,
    }

    impl Seen {
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
        }
    }

    /// One answer: status, headers and body chunks (each chunk is written, then the server waits `pause`).
    pub struct Answer {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub chunks: Vec<Vec<u8>>,
        pub pause: std::time::Duration,
        /// Stop after the chunks without ending the body (the client sees a stall).
        pub hang: bool,
    }

    impl Answer {
        pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
            Self { status, headers: Vec::new(), chunks: vec![body.into()], pause: std::time::Duration::ZERO, hang: false }
        }
        pub fn header(mut self, name: &str, value: &str) -> Self {
            self.headers.push((name.to_owned(), value.to_owned()));
            self
        }
    }

    pub type Handler = Arc<dyn Fn(&Seen) -> Answer + Send + Sync>;

    pub struct Server {
        pub port: u16,
        pub seen: Arc<Mutex<Vec<Seen>>>,
    }

    impl Server {
        pub async fn start(handler: Handler) -> Server {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let log = seen.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else { return };
                    let handler = handler.clone();
                    let log = log.clone();
                    tokio::spawn(async move {
                        let mut buffer = Vec::new();
                        let mut chunk = [0u8; 4096];
                        while !buffer.windows(4).any(|w| w == b"\r\n\r\n") {
                            match socket.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                            }
                        }
                        let end = buffer.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(0) + 4;
                        let text = String::from_utf8_lossy(&buffer[..end]).into_owned();
                        let mut lines = text.split("\r\n");
                        let first = lines.next().unwrap_or_default().to_owned();
                        let method = first.split(' ').next().unwrap_or_default().to_owned();
                        let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
                        let headers: Vec<(String, String)> = lines
                            .take_while(|line| !line.is_empty())
                            .filter_map(|line| line.split_once(':').map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())))
                            .collect();
                        let length = headers
                            .iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                            .and_then(|(_, v)| v.parse::<usize>().ok())
                            .unwrap_or(0);
                        let mut body = buffer[end..].to_vec();
                        while body.len() < length {
                            match socket.read(&mut chunk).await {
                                Ok(0) | Err(_) => break,
                                Ok(n) => body.extend_from_slice(&chunk[..n]),
                            }
                        }
                        let body = String::from_utf8_lossy(&body).into_owned();
                        let request = Seen { method, path, headers, body };
                        log.lock().unwrap().push(request.clone());
                        let answer = handler(&request);
                        let length: usize = answer.chunks.iter().map(Vec::len).sum();
                        let mut head = format!("HTTP/1.1 {} X\r\nconnection: close\r\n", answer.status);
                        let has_length = answer.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-length"));
                        for (name, value) in &answer.headers {
                            head.push_str(&format!("{name}: {value}\r\n"));
                        }
                        if !has_length && !answer.hang {
                            head.push_str(&format!("content-length: {length}\r\n"));
                        }
                        head.push_str("\r\n");
                        if socket.write_all(head.as_bytes()).await.is_err() {
                            return;
                        }
                        for part in &answer.chunks {
                            if socket.write_all(part).await.is_err() {
                                return;
                            }
                            let _ = socket.flush().await;
                            if !answer.pause.is_zero() {
                                tokio::time::sleep(answer.pause).await;
                            }
                        }
                        if answer.hang {
                            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                        }
                        let _ = socket.shutdown().await;
                    });
                }
            });
            Server { port, seen }
        }

        /// Sends every `https://host/path` to this server as `/host/path`.
        pub fn rewrite(&self) -> super::Rewrite {
            let port = self.port;
            std::sync::Arc::new(move |url: &str| {
                let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
                format!("http://127.0.0.1:{port}/{rest}")
            })
        }

        pub fn requests(&self) -> Vec<Seen> {
            self.seen.lock().unwrap().clone()
        }
    }
}
