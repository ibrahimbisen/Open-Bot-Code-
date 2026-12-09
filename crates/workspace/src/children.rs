//! Processes of the servers on this computer, started for the TypeScript `LocalServers`
//! (src/main/local-servers/local-servers.ts) when `CODEBOT_RUST_WORKSPACE` is on or the group `localServers` is routed
//! to Rust (`rustLocalServersEnabled`). The Rust core owns each process:
//! it sends every output line and the end of the process as events, writes control lines to the process input and
//! sends the stop signals. The server logic (ready line, member and marketplace relays, account publishing, restarts)
//! stays in TypeScript, which sees each process as a `ChildProcess` (src/main/rust-bridge/workspace-children.ts).
//!
//! Methods (main process only: `workspace:` never reaches the renderer):
//! - `workspace:local-server-process.spawn` `{ id, executable, args, env, cwd? }` -> `{ pid }`
//! - `workspace:local-server-process.write` `{ id, data }` -> `{ written }`
//! - `workspace:local-server-process.end-input` `{ id }` -> `{ ended }`
//! - `workspace:local-server-process.kill` `{ id, signal: "SIGTERM" | "SIGKILL" }` -> `{ sent }`
//!
//! Events, to the connection that started the process: `workspace:local-server-process.line` `{ id, line }` (each
//! output line, split like Node's `readline`) and `workspace:local-server-process.exit` `{ id, code, signal }` (like
//! the `exit` event of a Node child: `signal` is a name such as `SIGTERM`).
//!
//! On Windows the TypeScript app keeps starting these processes itself: there the child reads its control lines from
//! file descriptor 3, which this module does not create.
use crate::error::{Error, Result};
use codebot_bridge::server::EventSink;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc;

pub const SPAWN: &str = "workspace:local-server-process.spawn";
pub const WRITE: &str = "workspace:local-server-process.write";
pub const END_INPUT: &str = "workspace:local-server-process.end-input";
pub const KILL: &str = "workspace:local-server-process.kill";
pub const LINE_EVENT: &str = "workspace:local-server-process.line";
pub const EXIT_EVENT: &str = "workspace:local-server-process.exit";
pub const METHODS: [&str; 4] = [SPAWN, WRITE, END_INPUT, KILL];

/// More than `LOCAL_SERVER_LIMIT` (5), so a restart can overlap the end of the process it replaces.
pub const MAX_CHILDREN: usize = 16;
/// A longer output line is dropped: one event must stay well below the 16 MiB frame limit of the bridge.
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
/// How long the end of a process waits for its last output lines (a process it started can keep the pipe open).
const LAST_LINES_WAIT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum StopSignal {
    #[serde(rename = "SIGTERM")]
    Term,
    #[serde(rename = "SIGKILL")]
    Kill,
}

struct Entry {
    pid: Option<u32>,
    input: tokio::sync::Mutex<Option<ChildStdin>>,
    signals: mpsc::UnboundedSender<StopSignal>,
}

/// The running processes by id. Cheap to clone.
#[derive(Clone, Default)]
pub struct Children {
    running: Arc<Mutex<HashMap<String, Arc<Entry>>>>,
}

#[derive(Deserialize)]
struct SpawnInput {
    id: String,
    executable: String,
    #[serde(default)]
    args: Vec<String>,
    env: HashMap<String, String>,
    #[serde(default)]
    cwd: Option<String>,
}

#[derive(Deserialize)]
struct IdInput {
    id: String,
}

#[derive(Deserialize)]
struct WriteInput {
    id: String,
    data: String,
}

#[derive(Deserialize)]
struct KillInput {
    id: String,
    signal: StopSignal,
}

fn parse<T: serde::de::DeserializeOwned>(params: &Value) -> Result<T> {
    serde_json::from_value(params.clone()).map_err(|e| Error::InvalidParams(e.to_string()))
}

/// Ids come from `randomUUID()` in TypeScript.
fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Splits output into lines like Node's `readline`: a line ends at `\n`, `\r\n` or a lone `\r`, and the text after
/// the last line end is a line too. Bytes that are not UTF-8 become U+FFFD. Longer lines than `max` are dropped.
pub struct LineSplitter {
    line: Vec<u8>,
    after_cr: bool,
    too_long: bool,
    max: usize,
}

impl LineSplitter {
    pub fn new(max: usize) -> Self {
        Self { line: Vec::new(), after_cr: false, too_long: false, max }
    }

    pub fn push(&mut self, bytes: &[u8], lines: &mut Vec<String>) {
        for &byte in bytes {
            if std::mem::take(&mut self.after_cr) && byte == b'\n' {
                continue;
            }
            match byte {
                b'\n' | b'\r' => {
                    self.end_line(lines);
                    self.after_cr = byte == b'\r';
                }
                _ if self.too_long => {}
                _ if self.line.len() >= self.max => {
                    tracing::warn!(max = self.max, "a line of a server on this computer was too long and was dropped");
                    self.line.clear();
                    self.too_long = true;
                }
                _ => self.line.push(byte),
            }
        }
    }

    fn end_line(&mut self, lines: &mut Vec<String>) {
        if !std::mem::take(&mut self.too_long) {
            lines.push(String::from_utf8_lossy(&self.line).into_owned());
        }
        self.line.clear();
    }

    /// The text after the last line end, when there is some.
    pub fn finish(mut self, lines: &mut Vec<String>) {
        if !self.line.is_empty() || self.too_long {
            self.end_line(lines);
        }
    }
}

async fn send_lines(id: &str, mut output: ChildStdout, sink: EventSink) {
    let mut splitter = LineSplitter::new(MAX_LINE_BYTES);
    let mut chunk = vec![0u8; 64 * 1024];
    let mut lines = Vec::new();
    loop {
        let read = match output.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        splitter.push(&chunk[..read], &mut lines);
        for line in lines.drain(..) {
            if !sink.emit(LINE_EVENT, json!({ "id": id, "line": line })).await {
                return;
            }
        }
    }
    splitter.finish(&mut lines);
    for line in lines {
        sink.emit(LINE_EVENT, json!({ "id": id, "line": line })).await;
    }
}

fn send_signal(child: &mut Child, signal: StopSignal) {
    #[cfg(unix)]
    if signal == StopSignal::Term {
        if let Some(pid) = child.id().and_then(|id| i32::try_from(id).ok()) {
            let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGTERM);
        }
        return;
    }
    // SIGKILL, and every signal on Windows (Node's `kill` ends the process there too).
    let _ = signal;
    let _ = child.start_kill();
}

/// `code` and `signal` of a Node `exit` event.
fn exit_fields(status: &std::process::ExitStatus) -> (Option<i32>, Option<String>) {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(number) = status.signal() {
            let name = nix::sys::signal::Signal::try_from(number).map_or_else(|_| format!("SIG{number}"), |s| s.as_str().to_owned());
            return (None, Some(name));
        }
    }
    (status.code(), None)
}

impl Children {
    fn entry(&self, id: &str) -> Option<Arc<Entry>> {
        self.running.lock().unwrap().get(id).cloned()
    }

    pub fn count(&self) -> usize {
        self.running.lock().unwrap().len()
    }

    pub async fn call(&self, method: &str, params: &Value, events: &EventSink) -> Result<Value> {
        match method {
            SPAWN => self.spawn(parse(params)?, events.clone()),
            WRITE => {
                let input: WriteInput = parse(params)?;
                let Some(entry) = self.entry(&input.id) else { return Ok(json!({ "written": false })) };
                let mut slot = entry.input.lock().await;
                let Some(stdin) = slot.as_mut() else { return Ok(json!({ "written": false })) };
                let written = stdin.write_all(input.data.as_bytes()).await.is_ok() && stdin.flush().await.is_ok();
                if !written {
                    *slot = None;
                }
                Ok(json!({ "written": written }))
            }
            END_INPUT => {
                let input: IdInput = parse(params)?;
                let Some(entry) = self.entry(&input.id) else { return Ok(json!({ "ended": false })) };
                let ended = entry.input.lock().await.take().is_some();
                Ok(json!({ "ended": ended }))
            }
            KILL => {
                let input: KillInput = parse(params)?;
                let sent = self.entry(&input.id).is_some_and(|entry| entry.signals.send(input.signal).is_ok());
                Ok(json!({ "sent": sent }))
            }
            other => Err(Error::Other(format!("Unknown workspace method {other}."))),
        }
    }

    fn spawn(&self, input: SpawnInput, sink: EventSink) -> Result<Value> {
        if !valid_id(&input.id) {
            return Err(Error::InvalidParams("The process id is not valid.".into()));
        }
        if !Path::new(&input.executable).is_absolute() {
            return Err(Error::InvalidParams("The program of a server on this computer must be an absolute path.".into()));
        }
        let mut running = self.running.lock().unwrap();
        if running.contains_key(&input.id) {
            return Err(Error::InvalidParams("A process with this id runs already.".into()));
        }
        if running.len() >= MAX_CHILDREN {
            return Err(Error::Other("Too many servers on this computer are running.".into()));
        }
        let mut command = Command::new(&input.executable);
        command.args(&input.args).env_clear().envs(&input.env).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        if let Some(cwd) = &input.cwd {
            command.current_dir(PathBuf::from(cwd));
        }
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let mut child = command.spawn()?;
        let pid = child.id();
        let output = child.stdout.take().expect("piped");
        let (signals, mut signal_rx) = mpsc::unbounded_channel();
        let entry = Arc::new(Entry { pid, input: tokio::sync::Mutex::new(child.stdin.take()), signals });
        running.insert(input.id.clone(), entry.clone());
        drop(running);

        let id = input.id;
        let reader = tokio::spawn({
            let (id, sink) = (id.clone(), sink.clone());
            async move { send_lines(&id, output, sink).await }
        });
        let map = self.running.clone();
        tokio::spawn(async move {
            let status = loop {
                tokio::select! {
                    status = child.wait() => break status,
                    Some(signal) = signal_rx.recv() => send_signal(&mut child, signal),
                }
            };
            let _ = tokio::time::timeout(LAST_LINES_WAIT, reader).await;
            {
                let mut running = map.lock().unwrap();
                if running.get(&id).is_some_and(|current| Arc::ptr_eq(current, &entry)) {
                    running.remove(&id);
                }
            }
            let (code, signal) = match &status {
                Ok(status) => exit_fields(status),
                Err(error) => {
                    tracing::warn!(%error, "cannot read the end of a server process on this computer");
                    (None, None)
                }
            };
            sink.emit(EXIT_EVENT, json!({ "id": id, "code": code, "signal": signal })).await;
        });
        Ok(json!({ "pid": pid }))
    }

    /// Stops every process like `terminate` in TypeScript: close its input, SIGTERM, SIGKILL after `grace`.
    pub async fn close(&self, grace: Duration) {
        let entries: Vec<Arc<Entry>> = self.running.lock().unwrap().values().cloned().collect();
        if entries.is_empty() {
            return;
        }
        for entry in &entries {
            // A write that waits on a full pipe holds the input; the signal below still ends the process.
            if let Ok(mut input) = entry.input.try_lock() {
                input.take();
            }
            let _ = entry.signals.send(StopSignal::Term);
        }
        let ended = async {
            while self.count() > 0 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        if tokio::time::timeout(grace, ended).await.is_err() {
            for entry in self.running.lock().unwrap().values() {
                let _ = entry.signals.send(StopSignal::Kill);
            }
            let ended = async {
                while self.count() > 0 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            };
            let _ = tokio::time::timeout(Duration::from_secs(2), ended).await;
        }
        tracing::debug!(pids = ?entries.iter().map(|e| e.pid).collect::<Vec<_>>(), "servers on this computer stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(chunks: &[&[u8]]) -> Vec<String> {
        let mut splitter = LineSplitter::new(8);
        let mut lines = Vec::new();
        for chunk in chunks {
            splitter.push(chunk, &mut lines);
        }
        splitter.finish(&mut lines);
        lines
    }

    #[test]
    fn splits_lines_like_readline() {
        assert_eq!(split(&[b"a\nb\r\nc\rd"]), ["a", "b", "c", "d"]);
        assert_eq!(split(&[b"one\r", b"\ntwo\n"]), ["one", "two"], "a CRLF split over two reads is one line end");
        assert_eq!(split(&[b"\n\n"]), ["", ""], "empty lines count");
        assert_eq!(split(&[b"x\n"]), ["x"], "no empty line after the last line end");
        assert_eq!(split(&[b"caf\xc3", b"\xa9\n\xff\n"]), ["caf\u{e9}", "\u{fffd}"]);
        assert_eq!(split(&[b"123456789\nok\n12345678\n"]), ["ok", "12345678"], "a line over the limit is dropped");
        assert_eq!(split(&[b"123456789"]), Vec::<String>::new());
    }

    #[test]
    fn checks_ids() {
        assert!(valid_id("2f1c-9a_b") && !valid_id("") && !valid_id("a/b") && !valid_id(&"a".repeat(65)));
    }
}
