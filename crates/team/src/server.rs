//! The socket of the Team API host: `createServer` + `listenLoopback` of `src/main/team-api-server.ts` and
//! `src/main/listen-loopback.ts`. It binds `127.0.0.1` (the preferred port first, else any free port), reads each
//! request with its body (up to [`BODY_LIMIT`] + 1 bytes, so a route that reads JSON can answer 413), and hands it to a
//! [`Handler`]. The routes live in the handler (`codebot_host::api_server`); this module never decides an answer.
//!
//! WebSocket upgrades are passed to the handler with `upgrade` set: it answers with a plain status (`401`, `404`,
//! `426`), as the TS `upgrade` listener writes `HTTP/1.1 <status>\r\nConnection: close` and destroys the socket.
use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderName, HeaderValue, Request, Response, StatusCode, header};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// `JSON_LIMIT` of the TS routes: a request body is read up to this size.
pub const BODY_LIMIT: usize = 1024 * 1024;
/// How long `stop` waits for the requests in flight before it drops their connections.
const STOP_GRACE: Duration = Duration::from_secs(5);

/// One request as `node:http` gives it to `#handle`.
#[derive(Debug, Clone, Default)]
pub struct HttpRequest {
    pub method: String,
    /// `request.url`: the path and the query.
    pub target: String,
    /// Header names in lower case; a repeated header is one entry with the values joined by `, ` (Node).
    pub headers: Vec<(String, String)>,
    /// The body; `None` when it is larger than [`BODY_LIMIT`] (`readBodyWithin` gives `null`).
    pub body: Option<Vec<u8>>,
    /// `request.socket.remoteAddress` (`127.0.0.1`, or `::ffff:127.0.0.1` in Node for a dual stack socket).
    pub remote_address: String,
    /// The request asks for a protocol upgrade (`server.on("upgrade")` in TS, not `#handle`).
    pub upgrade: bool,
}

impl HttpRequest {
    /// The first value of a header (`firstHeaderValue`), by lower case name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }
}

/// One answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// `response.writeHead(status); response.end()`.
    pub fn empty(status: u16) -> Self {
        Self { status, headers: Vec::new(), body: Vec::new() }
    }

    /// The answer of a refused upgrade: `HTTP/1.1 <status>` with `Connection: close` and no body.
    pub fn refused_upgrade(status: u16) -> Self {
        Self { status, headers: vec![("connection".into(), "close".into())], body: Vec::new() }
    }
}

pub type HandlerFuture = Pin<Box<dyn Future<Output = HttpResponse> + Send>>;

/// The routes of the host.
pub trait Handler: Send + Sync + 'static {
    fn handle(&self, request: HttpRequest) -> HandlerFuture;
}

/// A listening Team API socket.
pub struct LoopbackServer {
    port: u16,
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl LoopbackServer {
    /// `server.address().port`.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// `server.close()`: no new connections; the requests in flight end (at most [`STOP_GRACE`]), idle keep-alive
    /// connections are closed.
    pub async fn stop(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(mut task) = self.task.take()
            && tokio::time::timeout(STOP_GRACE, &mut task).await.is_err()
        {
            task.abort();
        }
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
    }
}

/// `listenLoopback(server, noPort, preferredPort)`: the preferred port when it is free, else a free port.
pub async fn listen_loopback(handler: Arc<dyn Handler>, preferred_port: Option<u16>) -> io::Result<LoopbackServer> {
    let listener = match preferred_port {
        Some(port) => match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
            Ok(listener) => listener,
            Err(_) => TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?,
        },
        None => TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?,
    };
    let port = listener.local_addr()?.port();
    let router = Router::new().fallback(serve).with_state(handler);
    let (shutdown, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        let service = router.into_make_service_with_connect_info::<SocketAddr>();
        let served = axum::serve(listener, service).with_graceful_shutdown(async move {
            let _ = stopped.await;
        });
        // A failed accept loop ends the server, as a Node server with no `error` listener closes.
        let _ = served.await;
    });
    Ok(LoopbackServer { port, shutdown: Some(shutdown), task: Some(task) })
}

async fn serve(
    State(handler): State<Arc<dyn Handler>>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    request: Request<Body>,
) -> Response<Body> {
    let (parts, body) = request.into_parts();
    let mut headers: Vec<(String, String)> = Vec::new();
    for (name, value) in &parts.headers {
        // Node reads header bytes as Latin-1.
        let text: String = value.as_bytes().iter().map(|byte| char::from(*byte)).collect();
        let key = name.as_str().to_string();
        match headers.iter_mut().find(|(existing, _)| *existing == key) {
            Some((_, joined)) => {
                joined.push_str(", ");
                joined.push_str(&text);
            }
            None => headers.push((key, text)),
        }
    }
    let upgrade = parts.headers.contains_key(header::UPGRADE);
    let body = if upgrade { Some(Vec::new()) } else { to_bytes(body, BODY_LIMIT).await.ok().map(|bytes| bytes.to_vec()) };
    let target = parts.uri.path_and_query().map_or_else(|| parts.uri.path().to_string(), |value| value.to_string());
    let request = HttpRequest {
        method: parts.method.as_str().to_string(),
        target,
        headers,
        body,
        remote_address: address.ip().to_string(),
        upgrade,
    };
    let answer = handler.handle(request).await;
    let mut response = Response::new(Body::from(answer.body));
    *response.status_mut() = StatusCode::from_u16(answer.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    for (name, value) in answer.headers {
        if let (Ok(name), Ok(value)) = (HeaderName::try_from(name), HeaderValue::try_from(value)) {
            response.headers_mut().append(name, value);
        }
    }
    response
}
