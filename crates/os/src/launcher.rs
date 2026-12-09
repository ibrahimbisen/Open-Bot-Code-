//! Process launcher: port of src/main/process-launcher-host.ts and process-launcher-protocol.ts, plus tree kills.
//!
//! Same request/event vocabulary as the TS protocol (`spawn`, `stdin`, `stdin-end`, `kill` in; `stdout`, `stderr`,
//! `error`, `exit` out). Byte payloads are base64 strings because the carrier is line JSON, not structured clone.
//! Additions: `spawn.group` (own process group on unix), `kill-tree` (SIGTERM the group then SIGKILL after a grace
//! on unix; `taskkill /T /F` on Windows, as windows-process-tree.ts does).
//! Ownership follows runtime-pattern.md: every child has one task in a JoinSet owned by [`Launcher`]; `shutdown`
//! kills all children and drains the set; children are also `kill_on_drop`.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

pub const TREE_KILL_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum LauncherRequest {
    Spawn {
        id: u64,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        cwd: Option<String>,
        #[serde(default)]
        env: HashMap<String, String>,
        /// Unix: put the child in its own process group so `kill-tree` reaches grandchildren.
        #[serde(default)]
        group: bool,
    },
    Stdin { id: u64, data: String },
    StdinEnd { id: u64 },
    Kill { id: u64, signal: Option<String> },
    KillTree { id: u64 },
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum LauncherEvent {
    Ready,
    Stdout { id: u64, data: String },
    Stderr { id: u64, data: String },
    #[serde(rename_all = "camelCase")]
    Error { id: u64, message: String, code: Option<String>, spawn_failed: bool },
    Exit { id: u64, code: Option<i32>, signal: Option<String> },
}

enum Control {
    Stdin(Vec<u8>),
    StdinEnd,
    Signal(String),
    Tree,
}

pub struct Launcher {
    events: mpsc::Sender<LauncherEvent>,
    children: Arc<Mutex<HashMap<u64, mpsc::UnboundedSender<Control>>>>,
    tasks: Mutex<JoinSet<()>>,
}

fn io_code(error: &std::io::Error) -> Option<String> {
    use std::io::ErrorKind::*;
    // Node's error.code names for the common spawn failures.
    match error.kind() {
        NotFound => Some("ENOENT".into()),
        PermissionDenied => Some("EACCES".into()),
        _ => None,
    }
}

impl Launcher {
    pub fn new(events: mpsc::Sender<LauncherEvent>) -> Self {
        Self { events, children: Arc::default(), tasks: Mutex::new(JoinSet::new()) }
    }

    pub async fn handle(&self, request: LauncherRequest) {
        match request {
            LauncherRequest::Spawn { id, command, args, cwd, env, group } => self.spawn(id, command, args, cwd, env, group).await,
            LauncherRequest::Stdin { id, data } => {
                if let Ok(bytes) = B64.decode(data) {
                    self.control(id, Control::Stdin(bytes));
                }
            }
            LauncherRequest::StdinEnd { id } => self.control(id, Control::StdinEnd),
            LauncherRequest::Kill { id, signal } => self.control(id, Control::Signal(signal.unwrap_or_else(|| "SIGTERM".into()))),
            LauncherRequest::KillTree { id } => self.control(id, Control::Tree),
        }
    }

    fn control(&self, id: u64, control: Control) {
        if let Some(sender) = self.children.lock().expect("children lock").get(&id) {
            let _ = sender.send(control);
        }
    }

    pub fn running(&self) -> usize {
        self.children.lock().expect("children lock").len()
    }

    async fn spawn(&self, id: u64, command: String, args: Vec<String>, cwd: Option<String>, env: HashMap<String, String>, group: bool) {
        let mut cmd = Command::new(&command);
        cmd.args(&args)
            .env_clear()
            .envs(&env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(cwd) = &cwd {
            cmd.current_dir(cwd);
        }
        #[cfg(unix)]
        if group {
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            let _ = group;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW, like windowsHide
        }
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = self
                    .events
                    .send(LauncherEvent::Error { id, message: error.to_string(), code: io_code(&error), spawn_failed: true })
                    .await;
                return;
            }
        };
        let pid = child.id();
        let (control_tx, mut control_rx) = mpsc::unbounded_channel::<Control>();
        self.children.lock().expect("children lock").insert(id, control_tx);
        let events = self.events.clone();
        let children = self.children.clone();
        let mut stdin = child.stdin.take();
        let mut stdout = child.stdout.take().expect("piped stdout");
        let mut stderr = child.stderr.take().expect("piped stderr");
        self.tasks.lock().expect("tasks lock").spawn(async move {
            let out_events = events.clone();
            let out = tokio::spawn(async move {
                let mut buffer = vec![0u8; 16 * 1024];
                while let Ok(n) = stdout.read(&mut buffer).await {
                    if n == 0 || out_events.send(LauncherEvent::Stdout { id, data: B64.encode(&buffer[..n]) }).await.is_err() {
                        break;
                    }
                }
            });
            let err_events = events.clone();
            let err = tokio::spawn(async move {
                let mut buffer = vec![0u8; 16 * 1024];
                while let Ok(n) = stderr.read(&mut buffer).await {
                    if n == 0 || err_events.send(LauncherEvent::Stderr { id, data: B64.encode(&buffer[..n]) }).await.is_err() {
                        break;
                    }
                }
            });
            let status = loop {
                tokio::select! {
                    status = child.wait() => break status,
                    Some(control) = control_rx.recv() => match control {
                        Control::Stdin(bytes) => {
                            if let Some(pipe) = stdin.as_mut()
                                && pipe.write_all(&bytes).await.is_err()
                            {
                                stdin = None;
                            }
                        }
                        Control::StdinEnd => { stdin = None; }
                        Control::Signal(name) => signal_pid(pid, &name, &mut child),
                        Control::Tree => kill_tree(pid, &mut child).await,
                    },
                }
            };
            // "close" semantics: report exit after stdio has drained.
            let _ = out.await;
            let _ = err.await;
            children.lock().expect("children lock").remove(&id);
            let event = match status {
                Ok(status) => LauncherEvent::Exit { id, code: status.code(), signal: exit_signal(&status) },
                Err(error) => LauncherEvent::Error { id, message: error.to_string(), code: None, spawn_failed: false },
            };
            let _ = events.send(event).await;
        });
    }

    /// Kills every child (tree kill) and waits for their tasks, with a time limit.
    pub async fn shutdown(&self, grace: Duration) {
        let ids: Vec<u64> = self.children.lock().expect("children lock").keys().copied().collect();
        for id in ids {
            self.control(id, Control::Tree);
        }
        let mut tasks = std::mem::take(&mut *self.tasks.lock().expect("tasks lock"));
        let drain = async { while tasks.join_next().await.is_some() {} };
        if tokio::time::timeout(grace, drain).await.is_err() {
            tasks.abort_all();
            while tasks.join_next().await.is_some() {}
        }
    }
}

#[cfg(unix)]
fn exit_signal(status: &std::process::ExitStatus) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;
    status.signal().map(|number| signal_name(number).to_string())
}
#[cfg(not(unix))]
fn exit_signal(_status: &std::process::ExitStatus) -> Option<String> {
    None
}

#[cfg(unix)]
fn signal_name(number: i32) -> &'static str {
    match number {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        6 => "SIGABRT",
        9 => "SIGKILL",
        10 | 30 => "SIGUSR1",
        12 | 31 => "SIGUSR2",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        _ => "SIGUNKNOWN",
    }
}

#[cfg(unix)]
fn parse_signal(name: &str) -> Option<nix::sys::signal::Signal> {
    use nix::sys::signal::Signal::*;
    Some(match name {
        "SIGTERM" => SIGTERM,
        "SIGKILL" => SIGKILL,
        "SIGINT" => SIGINT,
        "SIGHUP" => SIGHUP,
        "SIGQUIT" => SIGQUIT,
        "SIGUSR1" => SIGUSR1,
        "SIGUSR2" => SIGUSR2,
        "SIGSTOP" => SIGSTOP,
        "SIGCONT" => SIGCONT,
        _ => return None,
    })
}

fn signal_pid(pid: Option<u32>, name: &str, child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let (Some(pid), Some(signal)) = (pid, parse_signal(name)) {
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid as i32), signal);
        return;
    }
    let _ = (pid, name);
    let _ = child.start_kill();
}

/// Unix: SIGTERM to the process group (if the child leads one) and the pid, then SIGKILL after the grace period.
/// Windows: `taskkill /pid N /T /F` (exit code 128 = already gone, ignored), then TerminateProcess as a backstop.
async fn kill_tree(pid: Option<u32>, child: &mut tokio::process::Child) {
    let Some(pid) = pid else { return };
    #[cfg(unix)]
    {
        use nix::sys::signal::{Signal, kill, killpg};
        use nix::unistd::{Pid, getpgid};
        let target = Pid::from_raw(pid as i32);
        let leader = getpgid(Some(target)).map(|group| group == target).unwrap_or(false);
        let send = |signal: Signal| {
            if leader {
                let _ = killpg(target, signal);
            }
            let _ = kill(target, signal);
        };
        send(Signal::SIGTERM);
        if tokio::time::timeout(TREE_KILL_GRACE, child.wait()).await.is_err() {
            send(Signal::SIGKILL);
        } else if leader {
            // Leader exited; sweep stragglers in the group.
            let _ = killpg(target, Signal::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let taskkill = std::path::Path::new(&root).join("System32").join("taskkill.exe");
        let _ = Command::new(taskkill).args(["/pid", &pid.to_string(), "/T", "/F"]).creation_flags(0x0800_0000).status().await;
        let _ = child.start_kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> HashMap<String, String> {
        HashMap::from([("PATH".to_string(), std::env::var("PATH").unwrap_or_default()), ("CB_TEST".to_string(), "from-env".to_string())])
    }

    async fn collect_until_exit(rx: &mut mpsc::Receiver<LauncherEvent>, id: u64) -> Vec<LauncherEvent> {
        let mut events = Vec::new();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("timeout").expect("closed");
            let done = matches!(&event, LauncherEvent::Exit { id: got, .. } | LauncherEvent::Error { id: got, spawn_failed: true, .. } if *got == id);
            events.push(event);
            if done {
                return events;
            }
        }
    }

    #[cfg(unix)]
    fn text(events: &[LauncherEvent], stream_out: bool) -> String {
        let mut bytes = Vec::new();
        for event in events {
            match event {
                LauncherEvent::Stdout { data, .. } if stream_out => bytes.extend(B64.decode(data).unwrap()),
                LauncherEvent::Stderr { data, .. } if !stream_out => bytes.extend(B64.decode(data).unwrap()),
                _ => {}
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn spawn_env_cwd_stdout_stderr_exit() {
        let (tx, mut rx) = mpsc::channel(64);
        let launcher = Launcher::new(tx);
        let dir = tempfile::tempdir().unwrap();
        launcher
            .handle(LauncherRequest::Spawn {
                id: 1,
                command: "sh".into(),
                args: vec!["-c".into(), "echo $CB_TEST; pwd; echo oops >&2; exit 3".into()],
                cwd: Some(dir.path().to_string_lossy().into()),
                env: env(),
                group: false,
            })
            .await;
        let events = collect_until_exit(&mut rx, 1).await;
        let out = text(&events, true);
        assert!(out.starts_with("from-env\n"), "{out}");
        assert!(out.contains(dir.path().file_name().unwrap().to_str().unwrap()));
        assert_eq!(text(&events, false), "oops\n");
        assert_eq!(events.last(), Some(&LauncherEvent::Exit { id: 1, code: Some(3), signal: None }));
        assert_eq!(launcher.running(), 0);
        launcher.shutdown(Duration::from_secs(1)).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stdin_roundtrip_and_end() {
        let (tx, mut rx) = mpsc::channel(64);
        let launcher = Launcher::new(tx);
        launcher
            .handle(LauncherRequest::Spawn { id: 2, command: "cat".into(), args: vec![], cwd: None, env: env(), group: false })
            .await;
        launcher.handle(LauncherRequest::Stdin { id: 2, data: B64.encode(b"ping\n") }).await;
        launcher.handle(LauncherRequest::StdinEnd { id: 2 }).await;
        let events = collect_until_exit(&mut rx, 2).await;
        assert_eq!(text(&events, true), "ping\n");
        assert!(matches!(events.last(), Some(LauncherEvent::Exit { code: Some(0), .. })));
    }

    #[tokio::test]
    async fn missing_binary_reports_spawn_failed() {
        let (tx, mut rx) = mpsc::channel(8);
        let launcher = Launcher::new(tx);
        launcher
            .handle(LauncherRequest::Spawn { id: 3, command: "definitely-not-a-real-binary-xyz".into(), args: vec![], cwd: None, env: env(), group: false })
            .await;
        let events = collect_until_exit(&mut rx, 3).await;
        assert!(matches!(&events[0], LauncherEvent::Error { spawn_failed: true, code: Some(code), .. } if code == "ENOENT"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn kill_with_signal_reports_signal_name() {
        let (tx, mut rx) = mpsc::channel(8);
        let launcher = Launcher::new(tx);
        launcher
            .handle(LauncherRequest::Spawn { id: 4, command: "sleep".into(), args: vec!["30".into()], cwd: None, env: env(), group: false })
            .await;
        launcher.handle(LauncherRequest::Kill { id: 4, signal: Some("SIGKILL".into()) }).await;
        let events = collect_until_exit(&mut rx, 4).await;
        assert_eq!(events.last(), Some(&LauncherEvent::Exit { id: 4, code: None, signal: Some("SIGKILL".into()) }));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn kill_tree_reaches_grandchildren() {
        let (tx, mut rx) = mpsc::channel(64);
        let launcher = Launcher::new(tx);
        // The shell prints the grandchild's pid, then waits on it.
        launcher
            .handle(LauncherRequest::Spawn {
                id: 5,
                command: "sh".into(),
                args: vec!["-c".into(), "sleep 60 & echo $!; wait".into()],
                cwd: None,
                env: env(),
                group: true,
            })
            .await;
        let mut grandchild: Option<i32> = None;
        while grandchild.is_none() {
            if let LauncherEvent::Stdout { data, .. } = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap() {
                grandchild = String::from_utf8(B64.decode(data).unwrap()).unwrap().trim().parse().ok();
            }
        }
        launcher.handle(LauncherRequest::KillTree { id: 5 }).await;
        collect_until_exit(&mut rx, 5).await;
        let gone = |pid: i32| nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_err();
        let mut ok = false;
        for _ in 0..50 {
            if gone(grandchild.unwrap()) {
                ok = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(ok, "grandchild still alive");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shutdown_kills_running_children() {
        let (tx, mut rx) = mpsc::channel(64);
        let launcher = Launcher::new(tx);
        launcher
            .handle(LauncherRequest::Spawn { id: 6, command: "sleep".into(), args: vec!["60".into()], cwd: None, env: env(), group: true })
            .await;
        assert_eq!(launcher.running(), 1);
        launcher.shutdown(Duration::from_secs(5)).await;
        assert_eq!(launcher.running(), 0);
        assert!(matches!(collect_until_exit(&mut rx, 6).await.last(), Some(LauncherEvent::Exit { .. })));
    }

    #[test]
    fn requests_parse_like_ts_protocol() {
        let spawn: LauncherRequest = serde_json::from_str(r#"{"kind":"spawn","id":1,"command":"x","args":["a"],"env":{"A":"b"}}"#).unwrap();
        assert!(matches!(spawn, LauncherRequest::Spawn { id: 1, cwd: None, group: false, .. }));
        let end: LauncherRequest = serde_json::from_str(r#"{"kind":"stdin-end","id":2}"#).unwrap();
        assert!(matches!(end, LauncherRequest::StdinEnd { id: 2 }));
        let event = serde_json::to_string(&LauncherEvent::Error { id: 1, message: "m".into(), code: None, spawn_failed: true }).unwrap();
        assert_eq!(event, r#"{"kind":"error","id":1,"message":"m","code":null,"spawnFailed":true}"#);
    }
}
