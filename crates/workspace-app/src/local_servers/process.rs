//! The real ports of `LocalServers` in the app. The child processes (`spawn(executable, args, { env, stdio, windowsHide })` of Node): the
//! control lines go to the child's input, its output is read line by line (ends at "\n" only), its errors are dropped
//! (`child.stderr?.resume()`), and its exit is reported with the code or the name of the signal.
use super::service::{ChildEvent, ChildProcess, SpawnPort, SpawnSpec};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

/// Spawns the local server children as real processes.
pub struct ProcessSpawn;

enum Input {
    Write(String),
    End,
}

struct Process {
    pid: Option<u32>,
    input: mpsc::UnboundedSender<Input>,
    /// The kill of a child that cannot take a signal by number (Windows): the wait task kills it.
    kill: Mutex<Option<oneshot::Sender<()>>>,
}

impl ChildProcess for Process {
    fn pid(&self) -> Option<u32> {
        self.pid
    }

    fn write(&self, data: String) {
        let _ = self.input.send(Input::Write(data));
    }

    fn end_input(&self) {
        let _ = self.input.send(Input::End);
    }

    fn kill(&self, signal: &'static str) {
        #[cfg(unix)]
        if let Some(pid) = self.pid.and_then(|pid| i32::try_from(pid).ok()) {
            use nix::sys::signal::{Signal, kill};
            let signal = if signal == "SIGKILL" { Signal::SIGKILL } else { Signal::SIGTERM };
            let _ = kill(nix::unistd::Pid::from_raw(pid), signal);
            return;
        }
        let _ = signal;
        if let Some(kill) = self.kill.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = kill.send(());
        }
    }
}

/// The name of the signal that ended a process (`"SIGTERM"`), as Node's `exit` event gives it.
#[cfg(unix)]
fn signal_name(status: &std::process::ExitStatus) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;
    let number = status.signal()?;
    Some(
        nix::sys::signal::Signal::try_from(number).map_or_else(|_| number.to_string(), |name| name.as_str().to_owned()),
    )
}

#[cfg(not(unix))]
fn signal_name(_status: &std::process::ExitStatus) -> Option<String> {
    None
}

impl SpawnPort for ProcessSpawn {
    fn spawn(
        &self,
        spec: SpawnSpec,
        events: mpsc::UnboundedSender<ChildEvent>,
    ) -> Result<Arc<dyn ChildProcess>, String> {
        let mut command = Command::new(&spec.executable);
        command
            .args(&spec.args)
            .env_clear()
            .envs(spec.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(false);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW (`windowsHide: true`).
        let mut child = command.spawn().map_err(|error| error.to_string())?;
        let pid = child.id();
        let (input, mut inputs) = mpsc::unbounded_channel();
        if let Some(mut stdin) = child.stdin.take() {
            tokio::spawn(async move {
                while let Some(next) = inputs.recv().await {
                    match next {
                        Input::Write(data) => {
                            if stdin.write_all(data.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                                break;
                            }
                        }
                        Input::End => break,
                    }
                }
                let _ = stdin.shutdown().await;
            });
        }
        let lines = events.clone();
        let reading = child.stdout.take().map(|stdout| {
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    match reader.read_until(b'\n', &mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if line.last() == Some(&b'\n') {
                                line.pop();
                            }
                            let _ = lines.send(ChildEvent::Line(String::from_utf8_lossy(&line).into_owned()));
                        }
                    }
                }
            })
        });
        let (kill, killed) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let status = tokio::select! {
                status = child.wait() => status,
                Ok(()) = killed => {
                    let _ = child.start_kill();
                    child.wait().await
                }
            };
            // The last lines first: Node reads the output that is already there before `exit` in practice.
            if let Some(reading) = reading {
                let _ = tokio::time::timeout(std::time::Duration::from_millis(200), reading).await;
            }
            let (code, signal) = match status {
                Ok(status) => (status.code(), signal_name(&status)),
                Err(_) => (None, None),
            };
            let _ = events.send(ChildEvent::Exit { code, signal });
        });
        Ok(Arc::new(Process { pid, input, kill: Mutex::new(Some(kill)) }))
    }
}

/// The system parts of `LocalServers` in the app: `shell.trashItem` (given by the caller), `randomUUID()`,
/// `randomBytes(32).toString("base64url")` and `new Date().toISOString()`.
pub struct OsSystem {
    pub trash: Arc<dyn Fn(std::path::PathBuf) -> Result<(), String> + Send + Sync>,
}

impl super::service::SystemPort for OsSystem {
    fn trash(&self, path: std::path::PathBuf) -> super::service::Fut<'_, Result<(), String>> {
        let trash = Arc::clone(&self.trash);
        Box::pin(
            async move { tokio::task::spawn_blocking(move || trash(path)).await.map_err(|error| error.to_string())? },
        )
    }

    fn uuid(&self) -> String {
        uuid::Uuid::new_v4().to_string()
    }

    fn secret(&self) -> String {
        super::service::random_secret()
    }

    fn now_iso(&self) -> String {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX));
        js_iso(ms)
    }
}

/// `new Date(ms).toISOString()` (years 0 to 9999).
pub fn js_iso(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1_000 % 60,
        rest % 1_000
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A real child (`/bin/sh`): its lines come in order, the control lines reach it, the end of the input ends it, and
    /// a signal ends it with the signal's name.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_real_child_talks_and_stops() {
        let script = "echo first; printf 'second\\r\\n'; while read line; do echo \"got $line\"; done; echo done";
        let spec = |script: &str| SpawnSpec {
            executable: "/bin/sh".to_owned(),
            args: vec!["-c".to_owned(), script.to_owned()],
            env: vec![("PATH".to_owned(), "/usr/bin:/bin".to_owned())],
            control_fd: 0,
        };
        let (events, mut received) = mpsc::unbounded_channel();
        let child = ProcessSpawn.spawn(spec(script), events).unwrap();
        assert!(child.pid().is_some());
        child.write("{\"type\":\"publish\"}\n".to_owned());
        child.end_input();
        let mut seen = Vec::new();
        while let Some(event) = tokio::time::timeout(Duration::from_secs(10), received.recv()).await.unwrap() {
            let end = matches!(event, ChildEvent::Exit { .. });
            seen.push(event);
            if end {
                break;
            }
        }
        assert_eq!(
            seen,
            vec![
                ChildEvent::Line("first".to_owned()),
                ChildEvent::Line("second\r".to_owned()),
                ChildEvent::Line("got {\"type\":\"publish\"}".to_owned()),
                ChildEvent::Line("done".to_owned()),
                ChildEvent::Exit { code: Some(0), signal: None },
            ]
        );

        let (events, mut received) = mpsc::unbounded_channel();
        let child = ProcessSpawn.spawn(spec("echo up; while true; do sleep 1; done"), events).unwrap();
        assert_eq!(received.recv().await, Some(ChildEvent::Line("up".to_owned())));
        child.kill("SIGTERM");
        let exit = tokio::time::timeout(Duration::from_secs(10), received.recv()).await.unwrap();
        assert_eq!(exit, Some(ChildEvent::Exit { code: None, signal: Some("SIGTERM".to_owned()) }));
    }

    #[test]
    fn iso_dates_are_those_of_javascript() {
        assert_eq!(js_iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(js_iso(1_767_323_045_678), "2026-01-02T03:04:05.678Z");
        assert_eq!(js_iso(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }
}
