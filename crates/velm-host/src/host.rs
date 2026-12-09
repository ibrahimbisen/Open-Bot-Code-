//! The `velm:*` methods on top of the supervisor, and the `velm:*` events.
//!
//! Renderer methods (same names as the app's IPC channels, see [`RENDERER_METHODS`]):
//!
//! | Method | Params | Result |
//! | --- | --- | --- |
//! | `velm:status` | - | [`status_json`] |
//! | `velm:connect-info` | - | `{url, origin, port, token, generation, version}`; starts velmd when needed |
//! | `velm:restart` | - | status after the new start (or after `wait_ready`) |
//! | `velm:list-boards` | - | `[{id, title, items, modified}]` |
//! | `velm:open-board` | `{id}` | `{id, title, path}`; also the event `velm:open-requested` |
//! | `velm:new-board` | `{title?}` | `{id, title, path}`; also the event `velm:open-requested` |
//! | `velm:take-pending-open` | - | `{id, title}` or `null` |
//! | `velm:flush-done` | `{id, unsaved}` | `{accepted}`; the page's answer to `velm:flush-requested` |
//!
//! Main-process methods (never the renderer): `velm:configure {userData?, resourcesPath?, appOrigins?}` (folders and
//! origins, while stopped), `velm:start` (ask for velmd without waiting), `velm:stop {flush?}` (stop and wait; the
//! app calls it before it quits, so the page can push its edits first).
//!
//! Events: `velm:changed` (the status, after every change; the token is never in it), `velm:open-requested`
//! (`{id, title}`) and `velm:flush-requested` (`{id}`). A board open request is also kept for 60 s for a renderer that
//! was not listening yet (`velm:take-pending-open` takes it).
//!
//! The flush (Velm's `docs/embed/protocol.md`, "Lifecycle" 6): before velmd is stopped or restarted on request, the
//! host sends `velm:flush-requested {id}`; the renderer posts `velm:flush` to the Velm iframe, waits for
//! `velm:flushed` and calls `velm:flush-done {id, unsaved}`. velmd stops after that answer, or after
//! `Timing::flush_wait` (7 s) without one. A crash or a hang restarts at once: a page cannot reach that velmd anyway.
//!
//! `path` is the board's start page relative to the root of the Velm web bundle (`boards.html?board=<id>`); the
//! renderer adds its own base (`/velm/`) and `embed=1` (protocol.md, "The start URL").
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::error::{Code, Problem};
use crate::http::{self, HttpError};
use crate::settings::{Configure, Settings};
use crate::supervisor::{Connection, Snapshot, State, Supervisor};

/// Methods the renderer may call.
pub const RENDERER_METHODS: &[&str] = &[
    "velm:status",
    "velm:connect-info",
    "velm:restart",
    "velm:list-boards",
    "velm:open-board",
    "velm:new-board",
    "velm:take-pending-open",
    "velm:flush-done",
];

/// Methods only the main process calls (folders, process control).
pub const MAIN_METHODS: &[&str] = &["velm:configure", "velm:start", "velm:stop"];

/// Every method, renderer ones first.
pub const METHODS: &[&str] = &[
    "velm:status",
    "velm:connect-info",
    "velm:restart",
    "velm:list-boards",
    "velm:open-board",
    "velm:new-board",
    "velm:take-pending-open",
    "velm:flush-done",
    "velm:configure",
    "velm:start",
    "velm:stop",
];

/// Event names.
pub const EVENT_CHANGED: &str = "velm:changed";
pub const EVENT_OPEN_REQUESTED: &str = "velm:open-requested";
pub const EVENT_FLUSH_REQUESTED: &str = "velm:flush-requested";

/// How a flush before a stop ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flush {
    /// velmd was not ready, so there was nothing a page could push.
    NotRunning,
    /// The page pushed every edit.
    Saved,
    /// The page answered, but some edits were not acknowledged by velmd.
    Unsaved,
    /// No answer within `Timing::flush_wait` (no page open, or it hangs).
    NoAnswer,
}

/// The title of a board made without one (the desktop app's own default).
pub const DEFAULT_BOARD_TITLE: &str = "Untitled board";

/// How long an open request waits for a renderer to take it.
const PENDING_OPEN_LIFETIME: Duration = Duration::from_secs(60);

/// An event for the app (`name`, JSON payload).
#[derive(Clone, Debug, PartialEq)]
pub struct HostEvent {
    pub name: &'static str,
    pub payload: Value,
}

struct PendingOpen {
    id: String,
    title: String,
    at: Instant,
}

pub struct VelmHost {
    supervisor: Supervisor,
    settings: Settings,
    events: mpsc::Sender<HostEvent>,
    pending: Mutex<Option<PendingOpen>>,
    forwarder: Mutex<Option<JoinHandle<()>>>,
    /// Flush requests that wait for the page's answer, by id.
    flushes: Mutex<HashMap<u64, oneshot::Sender<bool>>>,
    next_flush: AtomicU64,
}

impl VelmHost {
    /// Starts the supervisor (velmd itself starts on the first call that needs it, or `velm:start`) and the task
    /// that turns state changes into `velm:changed` events. Must be called inside a tokio runtime.
    pub fn new(settings: Settings, events: mpsc::Sender<HostEvent>) -> Arc<Self> {
        let supervisor = Supervisor::spawn(settings.clone());
        let mut changes = supervisor.subscribe();
        let sender = events.clone();
        let forwarder = tokio::spawn(async move {
            let mut last: Option<Value> = None;
            while changes.changed().await.is_ok() {
                let status = status_json(&changes.borrow_and_update().clone());
                if last.as_ref() != Some(&status) {
                    last = Some(status.clone());
                    if sender
                        .send(HostEvent {
                            name: EVENT_CHANGED,
                            payload: status,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        });
        Arc::new(Self {
            supervisor,
            settings,
            events,
            pending: Mutex::new(None),
            forwarder: Mutex::new(Some(forwarder)),
            flushes: Mutex::new(HashMap::new()),
            next_flush: AtomicU64::new(0),
        })
    }

    /// From the process environment (`CODEBOT_VELM` and the other variables of [`crate::settings`]).
    pub fn from_env(events: mpsc::Sender<HostEvent>) -> Arc<Self> {
        Self::new(Settings::from_env(), events)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.supervisor.snapshot()
    }

    /// The ready velmd's address and token, for code in the same process (the agent tools, `codebot-velm-tools`).
    /// `None` while velmd is not ready. A restart changes the port and the token, so read it for every use.
    pub fn connection(&self) -> Option<Connection> {
        let snapshot = self.supervisor.snapshot();
        if snapshot.state == State::Ready {
            snapshot.connection
        } else {
            None
        }
    }

    /// Like [`Self::connection`], but starts velmd when needed and waits for it (as `velm:connect-info` does).
    pub async fn connect(&self) -> Result<Connection, Problem> {
        self.supervisor.ensure_ready(self.settings.timing.wait_ready).await
    }

    /// The Velm web bundle the app serves under its own origin (`/velm/`), when one was found.
    pub fn web_dir(&self) -> Option<PathBuf> {
        self.supervisor.snapshot().web.map(|found| found.path)
    }

    /// For the shell: the same as `velm:configure`.
    pub async fn configure(&self, update: Configure) -> Result<(), Problem> {
        self.supervisor.configure(update).await
    }

    /// Runs one method.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, Problem> {
        let timing = &self.settings.timing;
        match method {
            "velm:status" => Ok(status_json(&self.supervisor.snapshot())),
            "velm:connect-info" => {
                let connection = self.supervisor.ensure_ready(timing.wait_ready).await?;
                Ok(connect_info(&connection))
            }
            "velm:restart" => {
                if refusal(&self.supervisor.snapshot()).is_some() {
                    // Off or unsupported: nothing to restart; the status says why.
                    return Ok(status_json(&self.supervisor.snapshot()));
                }
                self.flush_pages("restart").await;
                Ok(status_json(&self.supervisor.restart(timing.wait_ready).await?))
            }
            "velm:list-boards" => self.list_boards().await.map(Value::Array),
            "velm:open-board" => self.open_board(&params).await,
            "velm:new-board" => self.new_board(&params).await,
            "velm:take-pending-open" => Ok(self.take_pending_open()),
            "velm:flush-done" => {
                let (id, unsaved) = flush_done_params(&params)?;
                Ok(json!({ "accepted": self.flush_done(id, unsaved) }))
            }
            "velm:configure" => {
                self.supervisor.configure(configure_params(&params)?).await?;
                Ok(status_json(&self.supervisor.snapshot()))
            }
            "velm:start" => {
                if let Some(refusal) = refusal(&self.supervisor.snapshot()) {
                    return Err(refusal);
                }
                self.supervisor.start().await?;
                Ok(status_json(&self.supervisor.snapshot()))
            }
            "velm:stop" => {
                if params.get("flush").and_then(Value::as_bool) != Some(false) {
                    self.flush_pages("stop").await;
                }
                self.supervisor.stop().await?;
                Ok(status_json(&self.supervisor.snapshot()))
            }
            other => Err(Problem::new(Code::VelmInvalidParams, format!("unknown method {other}"))),
        }
    }

    /// Asks the app's Velm page to push its pending edits (`velm:flush-requested {id}`) and waits for its
    /// `velm:flush-done`, at most `Timing::flush_wait`. Nothing is asked while velmd is not ready.
    pub async fn flush_pages(&self, why: &str) -> Flush {
        if self.supervisor.snapshot().state != State::Ready {
            return Flush::NotRunning;
        }
        let id = self.next_flush.fetch_add(1, Ordering::Relaxed) + 1;
        let (answer_tx, answer_rx) = oneshot::channel();
        self.flushes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, answer_tx);
        let event = HostEvent {
            name: EVENT_FLUSH_REQUESTED,
            payload: json!({ "id": id }),
        };
        let answer = match self.events.try_send(event) {
            Ok(()) => tokio::time::timeout(self.settings.timing.flush_wait, answer_rx)
                .await
                .ok()
                .and_then(Result::ok),
            Err(error) => {
                tracing::warn!(%error, "velm: the flush request was not sent");
                None
            }
        };
        self.flushes.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        let flush = match answer {
            Some(false) => Flush::Saved,
            Some(true) => Flush::Unsaved,
            None => Flush::NoAnswer,
        };
        match flush {
            Flush::Saved => tracing::info!(id, why, "velm: the page pushed its edits"),
            Flush::Unsaved => tracing::warn!(id, why, "velm: the page still has edits velmd did not take"),
            _ => tracing::warn!(id, why, "velm: no flush answer from the page"),
        }
        flush
    }

    /// The page's answer to a flush request. False when no request with this id waits (late or unknown).
    fn flush_done(&self, id: u64, unsaved: bool) -> bool {
        let waiting = self.flushes.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        waiting.is_some_and(|sender| sender.send(unsaved).is_ok())
    }

    /// Stops velmd in order and ends the event task. Call once at app exit (later calls return at once).
    pub async fn shutdown(&self) {
        self.supervisor.shutdown().await;
        let forwarder = self.forwarder.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(forwarder) = forwarder {
            forwarder.abort();
            let _ = forwarder.await;
        }
    }

    async fn list_boards(&self) -> Result<Vec<Value>, Problem> {
        let response = self.request_idempotent("GET", "/api/v1/boards", None).await?;
        if response.status != 200 {
            return Err(Problem::http(
                response.status,
                format!(
                    "velmd answered the board list with {}: {}",
                    response.status,
                    response.text()
                ),
            ));
        }
        let value: Value =
            serde_json::from_slice(&response.body).map_err(|_| Problem::http(200, "velmd's board list is not JSON"))?;
        let Value::Array(rows) = value else {
            return Err(Problem::http(200, "velmd's board list is not a list"));
        };
        Ok(rows.iter().filter_map(board_row).collect())
    }

    async fn open_board(&self, params: &Value) -> Result<Value, Problem> {
        let id = board_id_param(params)?;
        let boards = self.list_boards().await?;
        let Some(board) = boards
            .iter()
            .find(|b| b.get("id").and_then(Value::as_str) == Some(id.as_str()))
        else {
            return Err(Problem::new(
                Code::VelmBoardNotFound,
                format!("There is no board {id:?}."),
            ));
        };
        let title = board
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok(self.request_open(id, title))
    }

    async fn new_board(&self, params: &Value) -> Result<Value, Problem> {
        let title = new_board_title(params)?;
        // A create is not idempotent (velmd makes `name-2` for a second request), so it is sent again only when it
        // surely made nothing: a failed connect, or a 401 (velmd restarted in between, often on the same port, with a
        // new token). Then it waits for the next ready velmd and tries once more.
        let mut connection = self.supervisor.ensure_ready(self.settings.timing.wait_ready).await?;
        let mut tried_again = false;
        let response = loop {
            let request = http::Request {
                method: "POST",
                path: "/api/v1/boards",
                token: Some(&connection.token),
                body: Some(("text/plain; charset=utf-8", title.as_bytes())),
            };
            match http::send(connection.port, &request, self.settings.timing.request_timeout).await {
                Ok(response) if response.status == 401 && !tried_again => {
                    tried_again = true;
                    connection = self.next_connection(&connection).await?;
                }
                Ok(response) => break response,
                Err(HttpError::Connect(_)) if !tried_again => {
                    tried_again = true;
                    connection = self.next_connection(&connection).await?;
                }
                Err(error) => {
                    return Err(Problem::new(
                        Code::VelmUnavailable,
                        format!("The board was not made: {error}"),
                    ));
                }
            }
        };
        match response.status {
            200 => {
                let value: Value = serde_json::from_slice(&response.body)
                    .map_err(|_| Problem::http(200, "velmd's answer is not JSON"))?;
                let id = value
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Problem::http(200, "velmd's answer has no id"))?
                    .to_owned();
                let title = value
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or(title.as_str())
                    .to_owned();
                Ok(self.request_open(id, title))
            }
            400 => Err(Problem::new(Code::VelmInvalidParams, response.text())),
            status => Err(Problem::http(
                status,
                format!("velmd answered the new board with {status}: {}", response.text()),
            )),
        }
    }

    /// Keeps the request for a renderer that is not listening yet, sends the event, and answers the call.
    fn request_open(&self, id: String, title: String) -> Value {
        let answer = json!({ "id": id, "title": title, "path": board_path(&id) });
        let payload = json!({ "id": id, "title": title });
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(PendingOpen {
            id,
            title,
            at: Instant::now(),
        });
        if let Err(error) = self.events.try_send(HostEvent {
            name: EVENT_OPEN_REQUESTED,
            payload,
        }) {
            tracing::warn!(%error, "velm: the open request event was not sent; it stays pending");
        }
        answer
    }

    fn take_pending_open(&self) -> Value {
        let taken = self.pending.lock().unwrap_or_else(|e| e.into_inner()).take();
        match taken {
            Some(open) if open.at.elapsed() < PENDING_OPEN_LIFETIME => json!({ "id": open.id, "title": open.title }),
            _ => Value::Null,
        }
    }

    /// A GET (or another request that may be sent twice): on a failed connect or a 401 (velmd restarted with a new
    /// port or token in between) it waits for the next ready velmd and tries once more.
    async fn request_idempotent(
        &self,
        method: &str,
        path: &str,
        body: Option<(&str, &[u8])>,
    ) -> Result<http::Response, Problem> {
        let mut connection = self.supervisor.ensure_ready(self.settings.timing.wait_ready).await?;
        let mut tried_again = false;
        loop {
            let request = http::Request {
                method,
                path,
                token: Some(&connection.token),
                body,
            };
            match http::send(connection.port, &request, self.settings.timing.request_timeout).await {
                Ok(response) if response.status == 401 && !tried_again => {}
                Ok(response) => return Ok(response),
                Err(HttpError::Connect(_) | HttpError::Io(_)) if !tried_again => {}
                Err(error) => return Err(Problem::new(Code::VelmUnavailable, error.to_string())),
            }
            tried_again = true;
            connection = self.next_connection(&connection).await?;
        }
    }

    /// Waits for a ready velmd other than `old` (or the same, if it is still ready and fine).
    async fn next_connection(&self, old: &Connection) -> Result<Connection, Problem> {
        let deadline = Instant::now() + self.settings.timing.wait_ready;
        loop {
            let current = self
                .supervisor
                .ensure_ready(deadline.saturating_duration_since(Instant::now()))
                .await?;
            if current.generation != old.generation {
                return Ok(current);
            }
            // The same instance: its health check may not have noticed the problem yet. Ask it directly.
            if crate::supervisor::check_health(current.port, self.settings.timing.health_timeout)
                .await
                .is_ok()
            {
                return Ok(current);
            }
            if Instant::now() >= deadline {
                return Err(Problem::new(Code::VelmUnavailable, "velmd does not answer."));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

/// The status as the renderer reads it (`VelmStatus`). Never holds the token.
///
/// `state` is one of `disabled` (flag off or OS not supported; `code` says which), `stopped`, `starting` (with
/// `restarting: true` while it waits to try again after a failure), `running` (`port`, `url`, `version`, `pid`,
/// `generation`) or `failed` (`code`, `message`). Every state also has `enabled`, `supported`, `restarts`,
/// `lastProblem`, `dataDir`, `webDir` and `binary` (for diagnostics).
pub fn status_json(snapshot: &Snapshot) -> Value {
    let mut status = json!({
        "enabled": snapshot.enabled,
        "supported": snapshot.supported,
        "restarts": snapshot.restarts,
        "lastProblem": snapshot.problem,
        "dataDir": snapshot.data_dir,
        "webDir": snapshot.web.as_ref().map(|found| &found.path),
        "binary": snapshot.binary,
    });
    let fields = status.as_object_mut().expect("an object");
    let mut set = |key: &str, value: Value| {
        fields.insert(key.to_owned(), value);
    };
    match snapshot.state {
        State::Disabled | State::Unsupported => {
            let problem = refusal(snapshot).unwrap_or_else(Problem::disabled);
            set("state", json!("disabled"));
            set("code", json!(problem.code));
            set("message", json!(problem.message));
        }
        State::Stopped | State::Stopping => set("state", json!("stopped")),
        State::Starting | State::Restarting => {
            set("state", json!("starting"));
            set("restarting", json!(snapshot.state == State::Restarting));
        }
        State::Ready => match &snapshot.connection {
            Some(connection) => {
                set("state", json!("running"));
                set("port", json!(connection.port));
                set("url", json!(connection.url()));
                set("version", json!(connection.version));
                set("pid", json!(connection.pid));
                set("generation", json!(connection.generation));
            }
            None => set("state", json!("starting")),
        },
        State::Failed => {
            let problem = snapshot
                .problem
                .clone()
                .unwrap_or_else(|| Problem::new(Code::VelmUnavailable, "Velm could not start."));
            set("state", json!("failed"));
            set("code", json!(problem.code));
            set("message", json!(problem.message));
        }
    }
    status
}

/// `velm:connect-info`: what the renderer gives the iframe (by postMessage, never in a URL).
pub fn connect_info(connection: &Connection) -> Value {
    let url = connection.url();
    json!({
        "url": url,
        "origin": url,
        "port": connection.port,
        "token": connection.token,
        "generation": connection.generation,
        "version": connection.version,
    })
}

fn refusal(snapshot: &Snapshot) -> Option<Problem> {
    match snapshot.state {
        State::Disabled => Some(Problem::disabled()),
        State::Unsupported => Some(Problem::unsupported(&snapshot.os)),
        _ => None,
    }
}

/// `boards.html?board=<id>`, the start page that opens this board in a tab, relative to the root of the Velm web
/// bundle (protocol.md, "The start URL"; the renderer adds `/velm/` and `embed=1`).
pub fn board_path(id: &str) -> String {
    format!("boards.html?board={}", http::encode_component(id))
}

/// One row of velmd's board list, with the fields the app uses. Rows without an id are dropped.
fn board_row(row: &Value) -> Option<Value> {
    let id = row.get("id")?.as_str()?;
    Some(json!({
        "id": id,
        "title": row.get("title").and_then(Value::as_str).unwrap_or(id),
        "items": row.get("items").and_then(Value::as_u64).unwrap_or(0),
        "modified": row.get("modified").and_then(Value::as_u64).unwrap_or(0),
    }))
}

fn board_id_param(params: &Value) -> Result<String, Problem> {
    let id = params.get("id").and_then(Value::as_str).unwrap_or_default();
    if id.is_empty() || id.len() > 1024 || id.chars().any(char::is_control) {
        return Err(Problem::new(
            Code::VelmInvalidParams,
            "`id` must be a board id from the board list.",
        ));
    }
    Ok(id.to_owned())
}

/// The title for `velm:new-board`: trimmed, or the default. velmd checks the rest (length, separators).
fn new_board_title(params: &Value) -> Result<String, Problem> {
    match params.get("title") {
        None | Some(Value::Null) => Ok(DEFAULT_BOARD_TITLE.to_owned()),
        Some(Value::String(title)) => {
            let title = title.trim();
            Ok(if title.is_empty() {
                DEFAULT_BOARD_TITLE.to_owned()
            } else {
                title.to_owned()
            })
        }
        Some(_) => Err(Problem::new(Code::VelmInvalidParams, "`title` must be a string.")),
    }
}

/// `velm:flush-done {id, unsaved}`: `id` from the request, `unsaved` defaults to false.
fn flush_done_params(params: &Value) -> Result<(u64, bool), Problem> {
    let id = params.get("id").and_then(Value::as_u64).ok_or_else(|| {
        Problem::new(
            Code::VelmInvalidParams,
            "`id` must be the number from velm:flush-requested.",
        )
    })?;
    let unsaved = match params.get("unsaved") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(unsaved)) => *unsaved,
        Some(_) => {
            return Err(Problem::new(
                Code::VelmInvalidParams,
                "`unsaved` must be true or false.",
            ));
        }
    };
    Ok((id, unsaved))
}

fn configure_params(params: &Value) -> Result<Configure, Problem> {
    let bad = |what: &str| Problem::new(Code::VelmInvalidParams, format!("`{what}` must be a string path."));
    let path = |key: &str| -> Result<Option<PathBuf>, Problem> {
        match params.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(PathBuf::from(text))),
            Some(_) => Err(bad(key)),
        }
    };
    let app_origins = match params.get("appOrigins") {
        None | Some(Value::Null) => None,
        Some(Value::Array(list)) => Some(
            list.iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| Problem::new(Code::VelmInvalidParams, "`appOrigins` must be a list of strings."))
                })
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Some(_) => {
            return Err(Problem::new(
                Code::VelmInvalidParams,
                "`appOrigins` must be a list of strings.",
            ));
        }
    };
    Ok(Configure {
        user_data: path("userData")?,
        resources_dir: path("resourcesPath")?,
        app_origins,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locate::{Found, Source};

    fn snapshot(state: State) -> Snapshot {
        Snapshot {
            state,
            enabled: true,
            supported: true,
            os: "macos".into(),
            connection: None,
            pid: None,
            restarts: 0,
            generation: 0,
            problem: None,
            binary: Some(Found {
                path: PathBuf::from("/bin/velmd"),
                source: Source::Dev,
            }),
            web: None,
            data_dir: Some(PathBuf::from("/data/velm")),
        }
    }

    fn connection() -> Connection {
        Connection {
            port: 5001,
            token: "secret-token".into(),
            pid: 9,
            version: Some("1.1.0".into()),
            sha: None,
            api: Some(2),
            generation: 3,
        }
    }

    #[test]
    fn the_status_follows_the_renderer_shape_and_never_holds_the_token() {
        let mut ready = snapshot(State::Ready);
        ready.connection = Some(connection());
        let status = status_json(&ready);
        assert_eq!(status["state"], "running");
        assert_eq!(status["port"], 5001);
        assert_eq!(status["url"], "http://127.0.0.1:5001");
        assert_eq!(status["version"], "1.1.0");
        assert_eq!(status["generation"], 3);
        assert_eq!(status["binary"], json!({ "path": "/bin/velmd", "source": "dev" }));
        assert!(!status.to_string().contains("secret-token"));

        let mut failed = snapshot(State::Failed);
        failed.problem = Some(Problem::new(Code::VelmdNotFound, "velmd was not found"));
        let status = status_json(&failed);
        assert_eq!(
            (status["state"].as_str(), status["code"].as_str()),
            (Some("failed"), Some("VELMD_NOT_FOUND"))
        );

        let status = status_json(&snapshot(State::Restarting));
        assert_eq!(
            (status["state"].as_str(), status["restarting"].as_bool()),
            (Some("starting"), Some(true))
        );
        assert_eq!(status_json(&snapshot(State::Stopping))["state"], "stopped");

        let mut linux = snapshot(State::Unsupported);
        linux.os = "linux".into();
        let status = status_json(&linux);
        assert_eq!(
            (status["state"].as_str(), status["code"].as_str()),
            (Some("disabled"), Some("VELM_UNSUPPORTED"))
        );
        assert_eq!(status_json(&snapshot(State::Disabled))["code"], "VELM_DISABLED");
    }

    #[test]
    fn connect_info_holds_the_token_and_the_origin() {
        let info = connect_info(&connection());
        assert_eq!(
            info,
            json!({ "url": "http://127.0.0.1:5001", "origin": "http://127.0.0.1:5001", "port": 5001, "token": "secret-token", "generation": 3, "version": "1.1.0" })
        );
    }

    #[test]
    fn rows_keep_the_known_fields() {
        let row = json!({ "id": "BMW 2020", "title": "BMW", "items": 12, "modified": 1700000000000u64, "owner": "x" });
        assert_eq!(
            board_row(&row),
            Some(json!({ "id": "BMW 2020", "title": "BMW", "items": 12, "modified": 1700000000000u64 }))
        );
        assert_eq!(board_row(&json!({ "title": "no id" })), None);
        assert_eq!(
            board_row(&json!({ "id": "a" })),
            Some(json!({ "id": "a", "title": "a", "items": 0, "modified": 0 }))
        );
    }

    #[test]
    fn params_are_checked() {
        assert_eq!(board_id_param(&json!({ "id": "notes" })).unwrap(), "notes");
        assert!(board_id_param(&json!({})).is_err());
        assert!(board_id_param(&json!({ "id": "" })).is_err());
        assert!(board_id_param(&json!({ "id": "a\nb" })).is_err());
        assert_eq!(new_board_title(&json!({})).unwrap(), DEFAULT_BOARD_TITLE);
        assert_eq!(new_board_title(&json!({ "title": "  " })).unwrap(), DEFAULT_BOARD_TITLE);
        assert_eq!(new_board_title(&json!({ "title": " Plan " })).unwrap(), "Plan");
        assert!(new_board_title(&json!({ "title": 3 })).is_err());
        let configure =
            configure_params(&json!({ "userData": "/u", "resourcesPath": null, "appOrigins": ["tauri://localhost"] }))
                .unwrap();
        assert_eq!(
            configure,
            Configure {
                user_data: Some(PathBuf::from("/u")),
                resources_dir: None,
                app_origins: Some(vec!["tauri://localhost".into()])
            }
        );
        assert!(configure_params(&json!({ "userData": 1 })).is_err());
        assert!(configure_params(&json!({ "appOrigins": "tauri://localhost" })).is_err());
        assert!(configure_params(&json!({ "appOrigins": [1] })).is_err());
        assert_eq!(
            flush_done_params(&json!({ "id": 3, "unsaved": true })).unwrap(),
            (3, true)
        );
        assert_eq!(flush_done_params(&json!({ "id": 4 })).unwrap(), (4, false));
        assert!(flush_done_params(&json!({ "id": "4" })).is_err());
        assert!(flush_done_params(&json!({ "id": 4, "unsaved": "no" })).is_err());
    }

    #[test]
    fn a_board_path_encodes_the_id() {
        assert_eq!(board_path("BMW 2020/530i"), "boards.html?board=BMW%202020%2F530i");
    }

    #[test]
    fn the_method_lists_agree() {
        let mut both: Vec<&str> = RENDERER_METHODS.iter().chain(MAIN_METHODS).copied().collect();
        both.sort_unstable();
        let mut all = METHODS.to_vec();
        all.sort_unstable();
        assert_eq!(both, all);
        assert!(
            !RENDERER_METHODS.contains(&"velm:configure"),
            "folders are main-process only"
        );
    }
}
