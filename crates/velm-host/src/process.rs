//! One velmd process: its command line, its output, and how it stops.
//!
//! Start (Velm `docs/embed/sidecar.md`): `velmd serve --sidecar --data-dir <DIR> --port <P|0> --app-origin <O>...
//! --parent-pid <PID>`, token in `VELMD_TOKEN`, a small allow-listed environment (the app's environment holds provider
//! keys that velmd does not need), stdin piped and never written.
//!
//! Lifelines, so velmd never outlives the app as a second writer: velmd stops cleanly when its stdin reaches EOF (the
//! OS closes the pipe when the app exits or crashes) and when `--parent-pid` ends. The handle is NOT killed on drop:
//! a dropped handle leaves velmd to stop by itself through those lifelines, which finishes running writes instead of
//! cutting them.
//!
//! Stop: close stdin, wait `stop_grace`; then `POST /api/v1/shutdown` and SIGTERM (Unix), wait `term_grace`; then kill.
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::http;
use crate::ready::{self, Line};
use crate::settings::Timing;
use crate::token::redact;

/// Longest output line kept; the rest of a longer line is dropped.
const MAX_LINE: usize = 8 * 1024;
/// How many stderr lines are kept for error reports.
const TAIL_LINES: usize = 40;
/// Environment variables velmd gets from the app (when set). Nothing else is passed except `VELMD_TOKEN`.
const PASS_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "RUST_LOG",
    "RUST_BACKTRACE",
    "SystemRoot",
    "SystemDrive",
    "windir",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
    "PATHEXT",
    "ComSpec",
    "ProgramData",
    "USERNAME",
    "COMPUTERNAME",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
];

/// Windows: start without a console window (velmd is a console program; the app is not).
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchSpec {
    pub binary: PathBuf,
    pub data_dir: PathBuf,
    /// 0 = a free port chosen by the OS.
    pub port: u16,
    pub app_origins: Vec<String>,
    pub token: String,
    /// The process velmd watches (this one).
    pub parent_pid: u32,
}

/// velmd's arguments (the token is not one of them).
pub fn args(spec: &LaunchSpec) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "serve".into(),
        "--sidecar".into(),
        "--data-dir".into(),
        spec.data_dir.clone().into_os_string(),
    ];
    args.push("--port".into());
    args.push(spec.port.to_string().into());
    for origin in &spec.app_origins {
        args.push("--app-origin".into());
        args.push(origin.into());
    }
    args.push("--parent-pid".into());
    args.push(spec.parent_pid.to_string().into());
    args
}

/// How a velmd process ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
    /// Unix signal that ended it.
    pub signal: Option<i32>,
}

impl Exit {
    fn from_status(status: ExitStatus) -> Self {
        #[cfg(unix)]
        let signal = std::os::unix::process::ExitStatusExt::signal(&status);
        #[cfg(not(unix))]
        let signal = None;
        Self {
            code: status.code(),
            signal,
        }
    }

    /// Ended by this host's kill, or the wait for it failed.
    fn unknown() -> Self {
        Self {
            code: None,
            signal: None,
        }
    }
}

impl std::fmt::Display for Exit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.code, self.signal) {
            (Some(code), _) => write!(f, "exit code {code}"),
            (None, Some(signal)) => write!(f, "signal {signal}"),
            (None, None) => write!(f, "an unknown end"),
        }
    }
}

/// The last stderr lines, shared with the reader task.
pub type Tail = Arc<Mutex<VecDeque<String>>>;

/// A running velmd.
pub struct Instance {
    child: Child,
    stdin: Option<ChildStdin>,
    pub pid: u32,
    token: String,
    /// The port, once the ready line named it (for the shutdown route).
    pub port: Option<u16>,
    machine_line: Option<oneshot::Receiver<Line>>,
    tail: Tail,
    readers: Vec<JoinHandle<()>>,
    exit: Option<Exit>,
}

impl Instance {
    /// Starts velmd. The working folder is the data folder.
    pub fn spawn(spec: &LaunchSpec) -> std::io::Result<Self> {
        let mut command = Command::new(&spec.binary);
        command
            .args(args(spec))
            .current_dir(&spec.data_dir)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false);
        for name in PASS_ENV {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        if std::env::var_os("RUST_BACKTRACE").is_none() {
            // A crash then leaves its backtrace in the stderr tail of the error report.
            command.env("RUST_BACKTRACE", "1");
        }
        command.env("VELMD_TOKEN", &spec.token);
        #[cfg(unix)]
        command.process_group(0); // the terminal's Ctrl+C reaches the app, which stops velmd in order
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);

        let mut child = command.spawn()?;
        let pid = child.id().unwrap_or(0);
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let tail: Tail = Arc::new(Mutex::new(VecDeque::with_capacity(TAIL_LINES)));
        let (line_tx, line_rx) = oneshot::channel();
        let mut readers = Vec::with_capacity(2);
        if let Some(stdout) = stdout {
            readers.push(tokio::spawn(read_stdout(
                BufReader::new(stdout),
                spec.token.clone(),
                pid,
                line_tx,
            )));
        }
        if let Some(stderr) = stderr {
            readers.push(tokio::spawn(read_stderr(
                BufReader::new(stderr),
                spec.token.clone(),
                pid,
                Arc::clone(&tail),
            )));
        }
        Ok(Self {
            child,
            stdin,
            pid,
            token: spec.token.clone(),
            port: None,
            machine_line: Some(line_rx),
            tail,
            readers,
            exit: None,
        })
    }

    /// The first machine line (ready or error). `None` when stdout ended without one (velmd exited) or it was already
    /// read. Cancel safe: a dropped call leaves the line for the next call.
    pub async fn machine_line(&mut self) -> Option<Line> {
        let receiver = self.machine_line.as_mut()?;
        let line = receiver.await.ok();
        self.machine_line = None;
        line
    }

    /// Waits for the process to end. Cancel safe.
    pub async fn wait(&mut self) -> Exit {
        if let Some(exit) = &self.exit {
            return exit.clone();
        }
        let exit = match self.child.wait().await {
            Ok(status) => Exit::from_status(status),
            Err(error) => {
                tracing::warn!(pid = self.pid, %error, "velm: waiting for velmd failed");
                Exit::unknown()
            }
        };
        self.exit = Some(exit.clone());
        exit
    }

    /// The end, when the process already ended.
    pub fn try_exit(&mut self) -> Option<Exit> {
        if self.exit.is_none()
            && let Ok(Some(status)) = self.child.try_wait()
        {
            self.exit = Some(Exit::from_status(status));
        }
        self.exit.clone()
    }

    /// The last stderr lines (token removed).
    pub fn tail(&self) -> Vec<String> {
        self.tail
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Stops velmd in order (see the module text). Returns how it ended and the stderr tail.
    pub async fn stop(mut self, timing: &Timing) -> (Exit, Vec<String>) {
        drop(self.stdin.take());
        if let Some(exit) = self.wait_within(timing.stop_grace).await {
            return self.finish(exit).await;
        }
        tracing::warn!(
            pid = self.pid,
            "velm: velmd did not stop after stdin closed; asking again"
        );
        if let Some(port) = self.port {
            let request = http::Request {
                method: "POST",
                path: "/api/v1/shutdown",
                token: Some(&self.token),
                body: Some(("application/json", b"{}")),
            };
            let _ = http::send(port, &request, Duration::from_millis(500)).await;
        }
        #[cfg(unix)]
        self.signal_term();
        if let Some(exit) = self.wait_within(timing.term_grace).await {
            return self.finish(exit).await;
        }
        tracing::warn!(pid = self.pid, "velm: velmd did not stop; killing it");
        self.kill().await
    }

    /// Ends velmd at once (it hangs, or its start failed). Returns how it ended and the stderr tail.
    pub async fn kill(mut self) -> (Exit, Vec<String>) {
        drop(self.stdin.take());
        if let Some(exit) = self.try_exit() {
            return self.finish(exit).await;
        }
        if let Err(error) = self.child.start_kill() {
            tracing::warn!(pid = self.pid, %error, "velm: kill failed");
        }
        let exit = self
            .wait_within(Duration::from_secs(5))
            .await
            .unwrap_or_else(Exit::unknown);
        self.finish(exit).await
    }

    async fn wait_within(&mut self, limit: Duration) -> Option<Exit> {
        tokio::time::timeout(limit, self.wait()).await.ok()
    }

    #[cfg(unix)]
    fn signal_term(&self) {
        use nix::sys::signal::{Signal, kill};
        use nix::unistd::Pid;
        // Safe against pid reuse: the child is not reaped yet (`wait` has not returned), so the pid is still ours.
        if let Ok(pid) = i32::try_from(self.pid)
            && pid > 0
            && let Err(error) = kill(Pid::from_raw(pid), Signal::SIGTERM)
        {
            tracing::debug!(pid, %error, "velm: SIGTERM failed");
        }
    }

    /// Lets the output readers finish (they end at EOF of the pipes) and returns the tail.
    async fn finish(mut self, exit: Exit) -> (Exit, Vec<String>) {
        for reader in std::mem::take(&mut self.readers) {
            let abort = reader.abort_handle();
            if tokio::time::timeout(Duration::from_secs(1), reader).await.is_err() {
                abort.abort();
            }
        }
        (exit, self.tail())
    }
}

/// Reads velmd's stdout: the first ready or error line goes to `first`; the rest is logged.
async fn read_stdout<R: AsyncBufRead + Unpin>(mut reader: R, token: String, pid: u32, first: oneshot::Sender<Line>) {
    let mut first = Some(first);
    while let Ok(Some(line)) = read_line_capped(&mut reader, MAX_LINE).await {
        let shown = redact(&line, &token);
        match ready::parse_line(&line) {
            parsed @ (Line::Ready(_) | Line::Error { .. } | Line::BadReady(_)) => {
                tracing::info!(target: "velmd", pid, "{shown}");
                if let Some(sender) = first.take() {
                    let _ = sender.send(parsed);
                }
            }
            Line::Stopped { reason } => tracing::info!(target: "velmd", pid, reason, "velmd stopped"),
            Line::Other => tracing::debug!(target: "velmd", pid, "{shown}"),
        }
    }
}

/// Reads velmd's stderr into the log and the tail.
async fn read_stderr<R: AsyncBufRead + Unpin>(mut reader: R, token: String, pid: u32, tail: Tail) {
    while let Ok(Some(line)) = read_line_capped(&mut reader, MAX_LINE).await {
        let shown = redact(&line, &token).into_owned();
        tracing::debug!(target: "velmd", pid, "{shown}");
        let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
        if tail.len() == TAIL_LINES {
            tail.pop_front();
        }
        tail.push_back(shown);
    }
}

/// One line without its end, at most `max` bytes (the rest of a longer line is skipped). `None` at the end.
pub async fn read_line_capped<R: AsyncBufRead + Unpin>(reader: &mut R, max: usize) -> std::io::Result<Option<String>> {
    let mut line = Vec::new();
    let mut saw_any = false;
    loop {
        let buffer = reader.fill_buf().await?;
        if buffer.is_empty() {
            return Ok(saw_any.then(|| finish_line(line)));
        }
        saw_any = true;
        let (used, done) = match buffer.iter().position(|b| *b == b'\n') {
            Some(at) => (at + 1, true),
            None => (buffer.len(), false),
        };
        let content = &buffer[..if done { used - 1 } else { used }];
        let room = max.saturating_sub(line.len());
        line.extend_from_slice(&content[..content.len().min(room)]);
        reader.consume(used);
        if done {
            return Ok(Some(finish_line(line)));
        }
    }
}

fn finish_line(mut line: Vec<u8>) -> String {
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    String::from_utf8_lossy(&line).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arguments_follow_the_sidecar_contract() {
        let spec = LaunchSpec {
            binary: PathBuf::from("/bin/velmd"),
            data_dir: PathBuf::from("/data/velm"),
            port: 0,
            app_origins: vec!["tauri://localhost".into(), "codebot-app://app".into()],
            token: "secret".into(),
            parent_pid: 42,
        };
        let args: Vec<String> = args(&spec)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "serve",
                "--sidecar",
                "--data-dir",
                "/data/velm",
                "--port",
                "0",
                "--app-origin",
                "tauri://localhost",
                "--app-origin",
                "codebot-app://app",
                "--parent-pid",
                "42"
            ]
        );
        assert!(
            !args.iter().any(|a| a.contains("secret")),
            "the token is never an argument"
        );
    }

    #[tokio::test]
    async fn lines_are_split_capped_and_the_last_line_needs_no_end() {
        let data: &[u8] = b"one\r\ntwo\n0123456789abcdef\nlast";
        let mut reader = BufReader::with_capacity(4, data);
        assert_eq!(read_line_capped(&mut reader, 8).await.unwrap(), Some("one".into()));
        assert_eq!(read_line_capped(&mut reader, 8).await.unwrap(), Some("two".into()));
        assert_eq!(read_line_capped(&mut reader, 8).await.unwrap(), Some("01234567".into()));
        assert_eq!(read_line_capped(&mut reader, 8).await.unwrap(), Some("last".into()));
        assert_eq!(read_line_capped(&mut reader, 8).await.unwrap(), None);
    }

    #[tokio::test]
    async fn the_stderr_tail_keeps_the_newest_lines_without_the_token() {
        let mut text = String::new();
        for n in 0..50 {
            text.push_str(&format!("line {n} tok3n\n"));
        }
        let tail: Tail = Arc::default();
        read_stderr(BufReader::new(text.as_bytes()), "tok3n".into(), 1, Arc::clone(&tail)).await;
        let tail: Vec<String> = tail.lock().unwrap().iter().cloned().collect();
        assert_eq!(tail.len(), TAIL_LINES);
        assert_eq!(tail.first().unwrap(), "line 10 [velm token]");
        assert_eq!(tail.last().unwrap(), "line 49 [velm token]");
    }

    #[tokio::test]
    async fn stdout_hands_over_the_first_machine_line() {
        let text = "velmd banner\n{\"velmd\":\"ready\",\"port\":5,\"api\":2}\n{\"velmd\":\"stopped\",\"reason\":\"stdin-eof\"}\n";
        let (tx, rx) = oneshot::channel();
        read_stdout(BufReader::new(text.as_bytes()), "t".into(), 1, tx).await;
        assert!(matches!(rx.await.unwrap(), Line::Ready(ready) if ready.port == 5));
        let (tx, rx) = oneshot::channel();
        read_stdout(BufReader::new("no machine line\n".as_bytes()), "t".into(), 1, tx).await;
        assert!(
            rx.await.is_err(),
            "the sender is dropped when stdout ends without a machine line"
        );
    }
}
