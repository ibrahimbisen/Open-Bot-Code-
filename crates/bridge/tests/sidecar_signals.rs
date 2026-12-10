//! `sidecar::run` stops in order on a stop signal: SIGTERM (`kill <pid>`), SIGINT (Ctrl+C) and SIGHUP each end the
//! process with exit code 0, promptly (far below the 8 s watchdog, whose code is 70). A request that runs when the
//! signal comes is cancelled and its reply is written before the exit (stdout is flushed), and the cleanup runs.
//!
//! The sidecar is this test binary itself, started again with `CHILD` set: then [`signal_child`] serves the built-in
//! methods through `sidecar::run` until it stops. The sidecars of the app have the same tests with their own binaries:
//! `crates/core/tests/sidecar_signals.rs` (`codebot-core`), `crates/claude/tests/sidecar_signals.rs` (`claude-host`)
//! and `crates/catalog/tests/sidecar_signals.rs` (`catalog-probe`).
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use codebot_bridge::protocol::code;
use codebot_bridge::server::Registry;
use serde_json::{Value, json};

const CHILD: &str = "CODEBOT_BRIDGE_SIGNAL_CHILD";
/// What "promptly" means here: the stop itself takes some milliseconds.
const PROMPT: Duration = Duration::from_secs(5);

/// Not a test of its own: with `CHILD` set, it is the sidecar of the tests below.
#[test]
fn signal_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    runtime.block_on(async {
        codebot_bridge::sidecar::run(Registry::with_builtin(), async {
            eprintln!("cleanup ran");
        })
        .await
    })
}

struct Sidecar {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<Value>,
}

impl Sidecar {
    /// Starts the child and waits for `$/ready`: from then on the signals are caught.
    fn start() -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "signal_child", "--nocapture", "--quiet", "--test-threads=1"])
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, lines) = mpsc::channel();
        // The test harness of the child writes a line or two of its own; the protocol lines are JSON objects.
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(value) = serde_json::from_str::<Value>(&line)
                    && send.send(value).is_err()
                {
                    break;
                }
            }
        });
        let mut sidecar = Self { child, stdin, lines };
        let ready = sidecar.next();
        assert_eq!(ready["event"], "$/ready", "{ready}");
        sidecar
    }

    fn next(&mut self) -> Value {
        self.lines.recv_timeout(Duration::from_secs(20)).expect("a line from the sidecar")
    }

    fn send(&mut self, request: Value) {
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// The reply to request `id` (events and other replies in between are skipped).
    fn reply(&mut self, id: u64) -> Value {
        loop {
            let line = self.next();
            if line["id"] == id {
                return line;
            }
        }
    }

    fn signal(&self, name: &str) {
        let sent = Command::new("kill").args(["-s", name, &self.child.id().to_string()]).status().unwrap();
        assert!(sent.success(), "kill -s {name}");
    }

    /// Waits at most `limit` for the exit; kills the child and fails after that.
    fn wait(&mut self, limit: Duration) -> ExitStatus {
        let started = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            if started.elapsed() > limit {
                let _ = self.child.kill();
                panic!("the sidecar did not stop within {limit:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The protocol lines written after the ones read so far, up to the end of stdout.
    fn rest(&mut self) -> Vec<Value> {
        self.lines.iter().collect()
    }

    fn stderr(&mut self) -> String {
        let mut text = String::new();
        self.child.stderr.take().unwrap().read_to_string(&mut text).unwrap();
        text
    }
}

#[test]
fn each_stop_signal_ends_the_sidecar_in_order_and_promptly() {
    for signal in ["TERM", "INT", "HUP"] {
        let mut sidecar = Sidecar::start();
        // A long request runs when the signal comes: the `ping` after it is answered, so both were read.
        sidecar.send(json!({ "id": 1, "method": "debug.sleep", "params": { "ms": 600_000 } }));
        sidecar.send(json!({ "id": 2, "method": "ping" }));
        assert_eq!(sidecar.reply(2)["result"]["pong"], true, "SIG{signal}");
        let started = Instant::now();
        sidecar.signal(signal);
        let status = sidecar.wait(PROMPT);
        let took = started.elapsed();
        assert_eq!(status.code(), Some(0), "SIG{signal}: {status:?} after {took:?}");
        // The running request got its reply before the exit: cancelled, as for a `shutdown` request.
        let rest = sidecar.rest();
        let cancelled =
            rest.iter().find(|line| line["id"] == 1).unwrap_or_else(|| panic!("SIG{signal}: no reply in {rest:?}"));
        assert_eq!(cancelled["error"]["code"], code::CANCELLED, "SIG{signal}: {cancelled}");
        let stderr = sidecar.stderr();
        assert!(stderr.contains("cleanup ran"), "SIG{signal}: the cleanup did not run: {stderr}");
    }
}

#[test]
fn a_signal_stops_the_sidecar_while_it_waits_for_input() {
    let mut sidecar = Sidecar::start();
    let started = Instant::now();
    sidecar.signal("TERM");
    let status = sidecar.wait(PROMPT);
    assert_eq!(status.code(), Some(0), "{status:?} after {:?}", started.elapsed());
    assert!(sidecar.rest().is_empty(), "nothing else is written");
}
