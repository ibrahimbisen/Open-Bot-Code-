//! Client for the cua-driver daemon control socket (src/main/cua-driver-daemon-client.ts).
//! Protocol: one JSON object per line. Replies are `{"ok":true,"result":...}` or `{"ok":false,"error":"..."}`, in request order.

use serde_json::{Value, json};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

pub const REQUEST_TIMEOUT: Duration = Duration::from_millis(2_000);
pub const MAX_RESPONSE_BYTES: usize = 4_194_304;
pub const SESSION_ID: &str = "codebot-highlight";

#[derive(Debug, Error)]
pub enum DaemonError {
    #[error("The Computer Use driver is not running.")]
    NotRunning,
    #[error("The Computer Use driver did not answer in time.")]
    Timeout,
    #[error("The Computer Use driver closed the connection.")]
    Closed,
    #[error("The Computer Use driver answered with no JSON.")]
    NoJson,
    #[error("The Computer Use driver answered with more than this connection reads.")]
    TooLarge,
    #[error("The Computer Use driver refused a read: {0}")]
    Refused(String),
    #[error("{0}")]
    Io(String),
}

pub(crate) trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

type Conn = BufReader<Box<dyn Duplex>>;

pub struct DaemonClient {
    path: Box<dyn Fn() -> Option<String> + Send + Sync>,
    conn: Mutex<Option<Conn>>,
}

pub(crate) async fn open(path: &str) -> std::io::Result<Box<dyn Duplex>> {
    #[cfg(unix)]
    {
        Ok(Box::new(tokio::net::UnixStream::connect(path).await?))
    }
    #[cfg(windows)]
    {
        // ERROR_PIPE_BUSY (231): every instance of the pipe is taken for a moment (the tap or the driver is between two
        // clients). Wait and try again, as libuv does for Node's `net.connect` on a pipe.
        let mut attempts = 0;
        loop {
            match tokio::net::windows::named_pipe::ClientOptions::new().open(path) {
                Ok(client) => return Ok(Box::new(client)),
                Err(error) if error.raw_os_error() == Some(231) && attempts < 40 => {
                    attempts += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl DaemonClient {
    pub fn new(path: impl Fn() -> Option<String> + Send + Sync + 'static) -> Self {
        Self { path: Box::new(path), conn: Mutex::new(None) }
    }

    /// `list_windows` with `on_screen_only`; returns `result.structuredContent` or null.
    pub async fn list_windows(&self) -> Result<Value, DaemonError> {
        let result = self
            .request(json!({ "method": "call", "name": "list_windows", "args": { "on_screen_only": true }, "session_id": SESSION_ID, "client_kind": "cli" }))
            .await?;
        Ok(result.get("structuredContent").cloned().unwrap_or(Value::Null))
    }

    pub async fn sessions(&self) -> Result<Value, DaemonError> {
        self.request(json!({ "method": "sessions_list", "client_kind": "cli" })).await
    }

    /// Ends the highlight session (errors ignored) and always drops the connection.
    pub async fn close(&self) {
        if self.conn.lock().await.is_some() {
            let _ = self.request(json!({ "method": "session_end", "session_id": SESSION_ID, "client_kind": "cli" })).await;
        }
        *self.conn.lock().await = None;
    }

    pub async fn request(&self, payload: Value) -> Result<Value, DaemonError> {
        let mut guard = self.conn.lock().await;
        match tokio::time::timeout(REQUEST_TIMEOUT, self.exchange(&mut guard, &payload)).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => {
                // A refused read leaves the connection usable; every other failure drops it, like TS `#drop`.
                if !matches!(error, DaemonError::Refused(_) | DaemonError::NoJson) {
                    *guard = None;
                }
                Err(error)
            }
            Err(_) => {
                *guard = None;
                Err(DaemonError::Timeout)
            }
        }
    }

    async fn exchange(&self, slot: &mut Option<Conn>, payload: &Value) -> Result<Value, DaemonError> {
        if slot.is_none() {
            let path = (self.path)().ok_or(DaemonError::NotRunning)?;
            let stream = open(&path).await.map_err(|e| DaemonError::Io(e.to_string()))?;
            *slot = Some(BufReader::new(stream));
        }
        let conn = slot.as_mut().expect("just opened");
        let mut line = payload.to_string();
        line.push('\n');
        conn.get_mut().write_all(line.as_bytes()).await.map_err(|e| DaemonError::Io(e.to_string()))?;
        conn.get_mut().flush().await.map_err(|e| DaemonError::Io(e.to_string()))?;
        let mut reply = Vec::new();
        loop {
            let available = conn.fill_buf().await.map_err(|e| DaemonError::Io(e.to_string()))?;
            if available.is_empty() {
                return Err(DaemonError::Closed);
            }
            let (take, done) = match available.iter().position(|&b| b == b'\n') {
                Some(i) => (i + 1, true),
                None => (available.len(), false),
            };
            reply.extend_from_slice(&available[..take]);
            conn.consume(take);
            if reply.len() > MAX_RESPONSE_BYTES {
                return Err(DaemonError::TooLarge);
            }
            if done {
                break;
            }
        }
        let parsed: Value = serde_json::from_slice(&reply).map_err(|_| DaemonError::NoJson)?;
        if parsed.get("ok") != Some(&Value::Bool(true)) {
            let message = parsed.get("error").and_then(Value::as_str).unwrap_or("the request was refused");
            return Err(DaemonError::Refused(message.to_string()));
        }
        Ok(parsed.get("result").cloned().unwrap_or(Value::Null))
    }
}
