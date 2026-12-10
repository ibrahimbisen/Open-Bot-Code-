//! `codebot-core` stops in order and promptly on SIGTERM and SIGINT, with exit code 0 (well before the 8 s watchdog, whose
//! code is 70). It runs `codebot_bridge::sidecar::run`, which catches the stop signals before it sends `$/ready`; the
//! details (a running request gets its reply, the cleanup runs) are tested in `crates/bridge/tests/sidecar_signals.rs`.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// What "promptly" means here: the stop itself takes some milliseconds.
const PROMPT: Duration = Duration::from_secs(5);

fn stops_on(signal: &str) {
    let data = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_codebot-core"))
        .env("CODEBOT_USER_DATA", data.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (send, lines) = mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(value) = serde_json::from_str(&line)
                && send.send(value).is_err()
            {
                break;
            }
        }
    });
    let next = || lines.recv_timeout(Duration::from_secs(30)).expect("a line from codebot-core");
    assert_eq!(next()["event"], "$/ready");
    writeln!(stdin, "{}", json!({ "id": 1, "method": "ping" })).unwrap();
    stdin.flush().unwrap();
    while next()["id"] != 1 {}

    let started = Instant::now();
    let sent = Command::new("kill").args(["-s", signal, &child.id().to_string()]).status().unwrap();
    assert!(sent.success(), "kill -s {signal}");
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > PROMPT {
            let _ = child.kill();
            panic!("codebot-core did not stop within {PROMPT:?} after SIG{signal}");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(0), "SIG{signal}: {status:?} after {:?}", started.elapsed());
    drop((stdin, data));
}

#[test]
fn sigterm_stops_codebot_core_promptly() {
    stops_on("TERM");
}

#[test]
fn sigint_stops_codebot_core_promptly() {
    stops_on("INT");
}
