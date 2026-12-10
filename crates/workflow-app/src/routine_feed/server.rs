//! `RoutineFeedServer` (src/main/routine-feed-server.ts): a calendar feed of the routines on `127.0.0.1`, at a secret
//! URL. The file `codebot-routine-feed-v1.json` keeps the token (encrypted with the app's secret cipher) and the port,
//! so the URL stays the same after a restart.
//!
//! Each token that the feed uses goes to the app's log redactor (`registerSecretValue(token)` of `#open`) through
//! [`FeedCipher::register_secret`] (RP-017).
use super::calendar::DocumentFailure;
use crate::fail::{Failure, Outcome, node_error_code};
use crate::files::{FileFailure, write_json_atomic};
use base64::Engine;
use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, HOST, ORIGIN};
use hyper::{Method, Request, Response, StatusCode};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::task::{JoinHandle, JoinSet};

/// The name of the feed file in the user data folder (`ROUTINE_FEED_FILE`).
pub const FEED_FILE: &str = "codebot-routine-feed-v1.json";
/// The longest wait for the headers of a request (Node's `headersTimeout`).
const HEADERS_TIMEOUT: Duration = Duration::from_secs(60);

/// The app's secret cipher (`SecretCipher`).
pub trait FeedCipher: Send + Sync {
    fn encrypt(&self, plain: &str) -> Outcome<Vec<u8>>;
    fn decrypt(&self, sealed: &[u8]) -> Outcome<String>;
    /// `registerSecretValue(token)`: the app's log redactor hides the token from now on. Default: nothing.
    fn register_secret(&self, _token: &str) {}
}

/// `document(agentId)`: the feed of one agent, or of every agent and open channel. Blocks: it runs on a blocking
/// thread.
pub type FeedDocument = Arc<dyn Fn(Option<String>) -> Result<String, DocumentFailure> + Send + Sync>;

struct Listening {
    port: u16,
    token: Arc<RwLock<Vec<u8>>>,
    task: JoinHandle<()>,
}

/// The feed server. Its operations hold one lock, as the semaphore of the TypeScript class.
pub struct RoutineFeedServer {
    path: PathBuf,
    cipher: Arc<dyn FeedCipher>,
    document: FeedDocument,
    runtime: tokio::runtime::Handle,
    state: tokio::sync::Mutex<Option<Listening>>,
}

/// Node's `Buffer.from(text, "base64")`: both alphabets, other characters are left out, `=` ends the data.
pub fn node_base64(text: &str) -> Vec<u8> {
    let mut sextets = Vec::with_capacity(text.len());
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        sextets.push(u32::from(value));
    }
    let mut out = Vec::with_capacity(sextets.len() * 3 / 4);
    for group in sextets.chunks(4) {
        let bits = group.iter().enumerate().fold(0u32, |bits, (index, value)| bits | value << (18 - 6 * index));
        let bytes = bits.to_be_bytes();
        let count = match group.len() {
            4 => 3,
            3 => 2,
            2 => 1,
            _ => 0,
        };
        out.extend_from_slice(&bytes[1..1 + count]);
    }
    out
}

/// The stored feed (`storedFeedSchema`): `{ version: 1, token: <non-empty string>, port: <integer 1..65535> }`.
fn decode_stored(value: &Value) -> Option<(&str, u16)> {
    let object = value.as_object()?;
    if object.get("version")?.as_f64()? != 1.0 {
        return None;
    }
    let token = object.get("token")?.as_str().filter(|token| !token.is_empty())?;
    let port = object.get("port")?.as_f64()?;
    if port.fract() != 0.0 || !(1.0..=65_535.0).contains(&port) {
        return None;
    }
    Some((token, port as u16))
}

fn listen_failure(error: &std::io::Error, port: u16) -> Failure {
    let (code, text) = node_error_code(error);
    Failure::with_reference(format!("listen {code}: {text} 127.0.0.1:{port}"), format!("errno/{code}"))
}

fn text_response(status: StatusCode, body: &'static str) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from_static(body.as_bytes())));
    *response.status_mut() = status;
    response.headers_mut().insert(CONTENT_TYPE, "text/plain; charset=utf-8".parse().expect("a valid header"));
    response
}

/// The token of a feed path (`FEED_PATH`: `/routines/<token>.ics`).
fn feed_token(path: &str) -> Option<&str> {
    let token = path.strip_prefix("/routines/")?.strip_suffix(".ics")?;
    let valid = !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    valid.then_some(token)
}

struct Handler {
    port: u16,
    token: Arc<RwLock<Vec<u8>>>,
    document: FeedDocument,
}

impl Handler {
    fn authorized(&self, candidate: &str) -> bool {
        let token = self.token.read().unwrap_or_else(PoisonError::into_inner);
        let value = candidate.as_bytes();
        !token.is_empty() && value.len() == token.len() && bool::from(value.ct_eq(&token))
    }

    /// `#handle(request, response)`.
    async fn handle(self: Arc<Self>, request: Request<Incoming>) -> Result<Response<Full<Bytes>>, std::convert::Infallible> {
        let host = request.headers().get(HOST).and_then(|host| host.to_str().ok());
        let allowed = host == Some(format!("127.0.0.1:{}", self.port).as_str()) || host == Some(format!("localhost:{}", self.port).as_str());
        let origin = request.headers().get(ORIGIN).is_some_and(|origin| !origin.is_empty());
        if !allowed || origin {
            return Ok(text_response(StatusCode::FORBIDDEN, "Forbidden"));
        }
        if request.method() != Method::GET && request.method() != Method::HEAD {
            return Ok(text_response(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"));
        }
        let base = url::Url::parse("http://127.0.0.1").expect("a valid address");
        let Ok(address) = url::Url::options().base_url(Some(&base)).parse(&request.uri().to_string()) else {
            tracing::warn!("A routine feed request failed: its address is not valid.");
            return Ok(text_response(StatusCode::INTERNAL_SERVER_ERROR, "Internal error"));
        };
        let authorized = feed_token(address.path()).is_some_and(|token| self.authorized(token));
        if !authorized {
            return Ok(text_response(StatusCode::NOT_FOUND, "Not found"));
        }
        let agent = address.query_pairs().find(|(key, _)| key == "agent").map(|(_, value)| value.into_owned());
        let document = Arc::clone(&self.document);
        let made = tokio::task::spawn_blocking(move || document(agent)).await;
        let body = match made {
            Ok(Ok(body)) => body,
            Ok(Err(DocumentFailure::AgentNotFound)) => return Ok(text_response(StatusCode::NOT_FOUND, "Not found")),
            Ok(Err(DocumentFailure::Failed(failure))) => {
                tracing::warn!(message = %failure.message, "A routine feed request failed.");
                return Ok(text_response(StatusCode::INTERNAL_SERVER_ERROR, "Internal error"));
            }
            Err(error) => {
                tracing::warn!(%error, "A routine feed request failed.");
                return Ok(text_response(StatusCode::INTERNAL_SERVER_ERROR, "Internal error"));
            }
        };
        let body = Bytes::from(body);
        let length = body.len();
        let mut response = Response::new(Full::new(body));
        let headers = response.headers_mut();
        headers.insert(CONTENT_TYPE, "text/calendar; charset=utf-8".parse().expect("a valid header"));
        headers.insert(CONTENT_LENGTH, length.into());
        headers.insert(CACHE_CONTROL, "no-store".parse().expect("a valid header"));
        Ok(response)
    }
}

/// Accepts connections until the task stops; the connections stop with it (`closeAllConnections`).
async fn serve(listener: TcpListener, handler: Arc<Handler>) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let handler = Arc::clone(&handler);
                    connections.spawn(async move {
                        let service = hyper::service::service_fn(move |request| Arc::clone(&handler).handle(request));
                        let served = hyper::server::conn::http1::Builder::new()
                            .timer(hyper_util::rt::TokioTimer::new())
                            .header_read_timeout(HEADERS_TIMEOUT)
                            .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
                            .await;
                        if let Err(error) = served {
                            tracing::debug!(%error, "a routine feed connection ended");
                        }
                    });
                }
                Err(error) => {
                    tracing::debug!(%error, "the routine feed did not accept a connection");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Outcome<T> {
    tokio::task::spawn_blocking(work).await.map_err(|error| Failure::text(error.to_string()))
}

impl RoutineFeedServer {
    /// Must be called inside a tokio runtime. `path`: the feed file.
    pub fn new(path: PathBuf, cipher: Arc<dyn FeedCipher>, document: FeedDocument) -> Arc<Self> {
        Arc::new(Self {
            path,
            cipher,
            document,
            runtime: tokio::runtime::Handle::current(),
            state: tokio::sync::Mutex::new(None),
        })
    }

    /// `#status()`: `RoutineFeed` (`{ url }`).
    fn status_of(listening: Option<&Listening>) -> Value {
        match listening {
            Some(listening) => {
                let token = listening.token.read().unwrap_or_else(PoisonError::into_inner);
                if token.is_empty() {
                    return json!({ "url": null });
                }
                let token = String::from_utf8_lossy(&token);
                json!({ "url": format!("http://127.0.0.1:{}/routines/{token}.ics", listening.port) })
            }
            None => json!({ "url": null }),
        }
    }

    /// `#read()`: the stored token and port, none without a file.
    async fn read(&self) -> Outcome<Option<(String, u16)>> {
        let path = self.path.clone();
        let cipher = Arc::clone(&self.cipher);
        blocking(move || {
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(Failure::from(FileFailure::new(error, "open", &path))),
            };
            let text = String::from_utf8_lossy(&bytes);
            let value: Value = serde_json::from_str(&text).map_err(|error| Failure::text(error.to_string()))?;
            let (token, port) = decode_stored(&value).ok_or_else(|| Failure::text("The routine feed file is not valid."))?;
            Ok(Some((cipher.decrypt(&node_base64(token))?, port)))
        })
        .await?
    }

    /// `#write(token, port)`.
    async fn write(&self, token: String, port: u16) -> Outcome<()> {
        let path = self.path.clone();
        let cipher = Arc::clone(&self.cipher);
        blocking(move || {
            let sealed = base64::engine::general_purpose::STANDARD.encode(cipher.encrypt(&token)?);
            if let Some(folder) = path.parent().filter(|folder| !folder.as_os_str().is_empty()) {
                let mut builder = std::fs::DirBuilder::new();
                builder.recursive(true);
                #[cfg(unix)]
                std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
                builder.create(folder).map_err(|error| FileFailure::new(error, "mkdir", folder))?;
            }
            write_json_atomic(&path, &json!({ "version": 1, "token": sealed, "port": port }))?;
            Ok(())
        })
        .await?
    }

    /// `#open(token, port)`: listens when not yet listening (on a free port when `port` is taken), then uses `token`.
    async fn open(&self, state: &mut Option<Listening>, token: &str, port: u16) -> Outcome<()> {
        self.cipher.register_secret(token);
        if state.is_none() {
            let listener = match TcpListener::bind(("127.0.0.1", port)).await {
                Ok(listener) => listener,
                Err(_) if port != 0 => {
                    tracing::warn!("Port {port} of the routine feed is not free. The feed gets a new URL.");
                    TcpListener::bind(("127.0.0.1", 0)).await.map_err(|error| listen_failure(&error, 0))?
                }
                Err(error) => return Err(listen_failure(&error, port)),
            };
            let bound = listener
                .local_addr()
                .map_err(|_| Failure::text("Unable to bind the routine feed."))?
                .port();
            let token = Arc::new(RwLock::new(Vec::new()));
            let handler = Arc::new(Handler { port: bound, token: Arc::clone(&token), document: Arc::clone(&self.document) });
            let task = self.runtime.spawn(serve(listener, handler));
            *state = Some(Listening { port: bound, token, task });
        }
        if let Some(listening) = state.as_ref() {
            *listening.token.write().unwrap_or_else(PoisonError::into_inner) = token.as_bytes().to_vec();
        }
        Ok(())
    }

    /// `#close()`: no more requests; open connections end now.
    async fn close(state: &mut Option<Listening>) {
        if let Some(listening) = state.take() {
            listening.token.write().unwrap_or_else(PoisonError::into_inner).clear();
            listening.task.abort();
            let _ = listening.task.await;
        }
    }

    /// `start()`: opens the stored feed. Failures are logged; the feed stays off.
    pub async fn start(&self) {
        let mut state = self.state.lock().await;
        let (token, port) = match self.read().await {
            Ok(Some(stored)) => stored,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(message = %error.message, "The routine feed could not be read. It stays off.");
                return;
            }
        };
        if let Err(error) = self.open(&mut state, &token, port).await {
            tracing::warn!(message = %error.message, "The routine feed could not open.");
            return;
        }
        let bound = state.as_ref().map_or(0, |listening| listening.port);
        if bound == port {
            return;
        }
        if let Err(error) = self.write(token, bound).await {
            tracing::warn!(message = %error.message, "The new routine feed port could not be saved.");
        }
    }

    /// `status()`.
    pub async fn status(&self) -> Value {
        Self::status_of(self.state.lock().await.as_ref())
    }

    /// `create()`: a new secret URL (the port stays). Runs to its end even when the caller stops waiting.
    pub async fn create(self: &Arc<Self>) -> Outcome<Value> {
        let server = Arc::clone(self);
        self.runtime
            .spawn(async move { server.create_now().await })
            .await
            .map_err(|error| Failure::text(error.to_string()))?
    }

    async fn create_now(&self) -> Outcome<Value> {
        let mut state = self.state.lock().await;
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|error| Failure::text(error.to_string()))?;
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random);
        let stored = self.read().await;
        let port = match state.as_ref() {
            Some(listening) => listening.port,
            None => stored.ok().flatten().map_or(0, |(_, port)| port),
        };
        let previous = state.as_ref().map(|listening| listening.token.read().unwrap_or_else(PoisonError::into_inner).clone());
        self.open(&mut state, &token, port).await?;
        let bound = state.as_ref().map_or(0, |listening| listening.port);
        if let Err(error) = self.write(token, bound).await {
            match previous {
                Some(previous) => {
                    if let Some(listening) = state.as_ref() {
                        *listening.token.write().unwrap_or_else(PoisonError::into_inner) = previous;
                    }
                }
                None => Self::close(&mut state).await,
            }
            return Err(error);
        }
        tracing::info!("The routine feed has a new URL.");
        Ok(Self::status_of(state.as_ref()))
    }

    /// `remove()`: the file goes, the server stops.
    pub async fn remove(self: &Arc<Self>) -> Outcome<Value> {
        let server = Arc::clone(self);
        self.runtime
            .spawn(async move { server.remove_now().await })
            .await
            .map_err(|error| Failure::text(error.to_string()))?
    }

    async fn remove_now(&self) -> Outcome<Value> {
        let mut state = self.state.lock().await;
        let path = self.path.clone();
        blocking(move || remove_file(&path)).await??;
        Self::close(&mut state).await;
        tracing::info!("The routine feed is off.");
        Ok(Self::status_of(state.as_ref()))
    }

    /// `stop()`.
    pub async fn stop(&self) {
        Self::close(&mut *self.state.lock().await).await;
    }
}

/// `rm(path, { force: true })`.
fn remove_file(path: &Path) -> Outcome<()> {
    // `validateRmOptions`: a directory without `recursive` is refused before anything is removed.
    if std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(Failure::with_reference(
            format!("Path is a directory: rm returned EISDIR (is a directory) {}", path.display()),
            "errno/ERR_FS_EISDIR",
        ));
    }
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(FileFailure::new(error, "rm", path).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_read_as_node_reads_it() {
        assert_eq!(node_base64("aGVsbG8="), b"hello");
        assert_eq!(node_base64("aGVsbG8"), b"hello");
        assert_eq!(node_base64("aGV s\nbG8=ignored"), b"hello");
        assert_eq!(node_base64("-_-_"), base64::engine::general_purpose::STANDARD.decode("+/+/").unwrap());
        assert_eq!(node_base64("a"), b"");
    }

    #[test]
    fn the_stored_feed_keeps_the_schema() {
        assert_eq!(decode_stored(&json!({ "version": 1, "token": "x", "port": 8080 })), Some(("x", 8080)));
        assert_eq!(decode_stored(&json!({ "version": 1.0, "token": "x", "port": 8080.0, "more": true })), Some(("x", 8080)));
        assert_eq!(decode_stored(&json!({ "version": 2, "token": "x", "port": 8080 })), None);
        assert_eq!(decode_stored(&json!({ "version": 1, "token": "", "port": 8080 })), None);
        assert_eq!(decode_stored(&json!({ "version": 1, "token": "x", "port": 0 })), None);
        assert_eq!(decode_stored(&json!({ "version": 1, "token": "x", "port": 65_536 })), None);
        assert_eq!(decode_stored(&json!({ "version": 1, "token": "x", "port": 80.5 })), None);
        assert_eq!(decode_stored(&json!([1])), None);
    }

    /// RP-017: `#open` gives each token it uses to `registerSecretValue`, on create and on start.
    #[tokio::test]
    async fn every_token_in_use_goes_to_the_redactor() {
        struct Plain(std::sync::Mutex<Vec<String>>);
        impl FeedCipher for Plain {
            fn encrypt(&self, plain: &str) -> Outcome<Vec<u8>> {
                Ok(plain.as_bytes().to_vec())
            }
            fn decrypt(&self, sealed: &[u8]) -> Outcome<String> {
                Ok(String::from_utf8_lossy(sealed).into_owned())
            }
            fn register_secret(&self, token: &str) {
                self.0.lock().unwrap().push(token.to_owned());
            }
        }
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(FEED_FILE);
        let document: FeedDocument = Arc::new(|_| Ok(String::new()));
        let cipher = Arc::new(Plain(std::sync::Mutex::new(Vec::new())));
        let server = RoutineFeedServer::new(path.clone(), Arc::clone(&cipher) as _, Arc::clone(&document));
        let url = server.create().await.unwrap()["url"].as_str().unwrap().to_owned();
        let token = url.rsplit_once("/routines/").unwrap().1.strip_suffix(".ics").unwrap().to_owned();
        assert_eq!(*cipher.0.lock().unwrap(), vec![token.clone()]);
        server.stop().await;
        let restarted = Arc::new(Plain(std::sync::Mutex::new(Vec::new())));
        let again = RoutineFeedServer::new(path, Arc::clone(&restarted) as _, document);
        again.start().await;
        assert_eq!(*restarted.0.lock().unwrap(), vec![token]);
        again.stop().await;
    }

    #[test]
    fn feed_paths_need_a_plain_token() {
        assert_eq!(feed_token("/routines/abc_-9.ics"), Some("abc_-9"));
        assert_eq!(feed_token("/routines/.ics"), None);
        assert_eq!(feed_token("/routines/a%20b.ics"), None);
        assert_eq!(feed_token("/routines/abc.ics/"), None);
        assert_eq!(feed_token("/other/abc.ics"), None);
    }
}
