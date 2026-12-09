//! Against the real velmd, built from the Velm clone:
//!
//! ```text
//! ~/Developer/velm-lock.sh cargo build -p velmd        (in the Velm clone; debug build)
//! cargo test -p codebot-velm-host --test real_velmd
//! ```
//!
//! The binary is `CODEBOT_VELM_TEST_VELMD`, else `~/Developer/.cargo-target-velm/debug/velmd[.exe]`. When it is missing
//! or has no sidecar mode the tests print why and pass; `CODEBOT_VELM_TEST_REQUIRE=1` makes that a failure. Every test
//! uses its own temp data folder (never the native app's folder or the app's own data).
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use codebot_velm_host::process::{LaunchSpec, args};
use codebot_velm_host::{HostEvent, Settings, Timing, VelmHost, http};
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// The real velmd when it can run in sidecar mode.
fn real_velmd() -> Option<PathBuf> {
    let path = std::env::var_os("CODEBOT_VELM_TEST_VELMD")
        .map(PathBuf::from)
        .or_else(|| {
            let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
            let name = if cfg!(windows) { "velmd.exe" } else { "velmd" };
            Some(
                PathBuf::from(home)
                    .join("Developer")
                    .join(".cargo-target-velm")
                    .join("debug")
                    .join(name),
            )
        })?;
    let why = if !path.is_file() {
        Some(format!("{} is not there", path.display()))
    } else {
        match Command::new(&path).arg("--help").stdin(Stdio::null()).output() {
            Ok(out) if String::from_utf8_lossy(&out.stdout).contains("--sidecar") => None,
            Ok(_) => Some(format!("{} has no sidecar mode (an older build)", path.display())),
            Err(error) => Some(format!("{} does not run: {error}", path.display())),
        }
    };
    match why {
        None => Some(path),
        Some(why) => {
            assert!(
                std::env::var("CODEBOT_VELM_TEST_REQUIRE").as_deref() != Ok("1"),
                "CODEBOT_VELM_TEST_REQUIRE=1: {why}"
            );
            eprintln!("skipped: {why}. Build it in the Velm clone: ~/Developer/velm-lock.sh cargo build -p velmd");
            None
        }
    }
}

fn settings(velmd: &Path, data: &Path) -> Settings {
    let mut settings = Settings::from_vars(if cfg!(windows) { "windows" } else { "macos" }, &|_| None);
    settings.enabled = true;
    settings.data_dir_override = Some(data.to_path_buf());
    settings.velmd_override = Some(velmd.to_path_buf());
    settings.home = None;
    settings.app_origins = vec!["codebot-app://app".into(), "tauri://localhost".into()];
    settings.timing = Timing {
        health_interval: Duration::from_millis(300),
        backoff_initial: Duration::from_millis(100),
        backoff_max: Duration::from_millis(400),
        flush_wait: Duration::from_millis(200),
        ..Timing::default()
    };
    settings
}

fn host(settings: Settings) -> (Arc<VelmHost>, mpsc::Receiver<HostEvent>) {
    let (tx, rx) = mpsc::channel(256);
    (VelmHost::new(settings, tx), rx)
}

async fn call(host: &VelmHost, method: &str, params: Value) -> Value {
    match host.call(method, params).await {
        Ok(value) => value,
        Err(problem) => panic!("{method}: {problem}"),
    }
}

async fn wait_state(host: &VelmHost, state: &str, generation: u64) -> Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = call(host, "velm:status", Value::Null).await;
        if status["state"] == state && status["generation"] == generation {
            return status;
        }
        assert!(Instant::now() < deadline, "no {state} {generation}: {status}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn ids(boards: &Value) -> Vec<String> {
    boards
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["id"].as_str().unwrap().to_owned())
        .collect()
}

fn kill_hard(pid: u32) {
    let status = if cfg!(windows) {
        Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .status()
    } else {
        Command::new("kill").args(["-9", &pid.to_string()]).status()
    };
    assert!(status.unwrap().success(), "could not kill {pid}");
}

/// One raw request with an `Origin` header (the host's HTTP client sends none).
fn preflight(port: u16, origin: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let request = format!(
        "OPTIONS /api/v1/boards HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nAccess-Control-Request-Method: GET\r\n\
         Access-Control-Request-Headers: authorization\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);
    answer
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_velmd_starts_serves_boards_and_stops_in_order() {
    let Some(velmd) = real_velmd() else { return };
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("velm");
    let (host, _events) = host(settings(&velmd, &data));

    let info = call(&host, "velm:connect-info", Value::Null).await;
    let port = u16::try_from(info["port"].as_u64().unwrap()).unwrap();
    let token = info["token"].as_str().unwrap().to_owned();
    let status = call(&host, "velm:status", Value::Null).await;
    assert_eq!(status["state"], "running", "{status}");
    assert!(status["version"].is_string(), "{status}");
    let connection = host.connection().expect("ready");
    assert!(connection.api >= Some(2), "{connection:?}");
    assert!(
        data.join("boards").is_dir() && data.join("blobs").is_dir(),
        "velmd made its folders"
    );

    // The health route names the process the host started, and runtime.json points at it for the native app.
    let health = codebot_velm_host::supervisor::check_health(port, Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(health["mode"], "sidecar");
    assert_eq!(health["pid"].as_u64(), Some(u64::from(connection.pid)));
    let runtime: Value = serde_json::from_str(&std::fs::read_to_string(data.join("runtime.json")).unwrap()).unwrap();
    assert_eq!(
        (runtime["port"].as_u64(), runtime["token"].as_str()),
        (Some(u64::from(port)), Some(token.as_str()))
    );

    // Only the token opens the API; the app's origins pass CORS, others do not.
    for (bearer, expected) in [(None, 401), (Some("0".repeat(64)), 401), (Some(token.clone()), 200)] {
        let request = http::Request {
            method: "GET",
            path: "/api/v1/boards",
            token: bearer.as_deref(),
            body: None,
        };
        let answer = http::send(port, &request, Duration::from_secs(5)).await.unwrap();
        assert_eq!(answer.status, expected, "token {bearer:?}");
    }
    assert!(preflight(port, "codebot-app://app").contains("Access-Control-Allow-Origin: codebot-app://app"));
    assert!(preflight(port, "tauri://localhost").contains("Access-Control-Allow-Origin: tauri://localhost"));
    assert!(!preflight(port, "https://evil.example").contains("Access-Control-Allow-Origin: https://evil.example"));

    // Boards.
    assert_eq!(call(&host, "velm:list-boards", Value::Null).await, json!([]));
    let made = call(&host, "velm:new-board", json!({ "title": "Road trip" })).await;
    assert_eq!(
        made,
        json!({ "id": "road-trip", "title": "Road trip", "path": "boards.html?board=road-trip" })
    );
    let again = call(&host, "velm:new-board", json!({ "title": "Road trip" })).await;
    assert_ne!(
        again["id"], "road-trip",
        "a second board of the same name gets its own id"
    );
    let untitled = call(&host, "velm:new-board", json!({})).await;
    assert_eq!(untitled["title"], "Untitled board");
    let boards = call(&host, "velm:list-boards", Value::Null).await;
    let mut listed = ids(&boards);
    listed.sort();
    let mut expected = vec![
        "road-trip".to_owned(),
        again["id"].as_str().unwrap().to_owned(),
        untitled["id"].as_str().unwrap().to_owned(),
    ];
    expected.sort();
    assert_eq!(listed, expected, "{boards}");
    let row = boards
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == "road-trip")
        .unwrap();
    assert_eq!(row["title"], "Road trip");
    // The host keeps four fields of velmd's rows; velmd must still send them with these types.
    let request = http::Request {
        method: "GET",
        path: "/api/v1/boards",
        token: Some(&token),
        body: None,
    };
    let raw: Value =
        serde_json::from_slice(&http::send(port, &request, Duration::from_secs(5)).await.unwrap().body).unwrap();
    let raw_row = raw.as_array().unwrap().iter().find(|b| b["id"] == "road-trip").unwrap();
    assert!(
        raw_row["title"].is_string() && raw_row["items"].is_u64() && raw_row["modified"].is_u64(),
        "{raw_row}"
    );
    assert_eq!(row["modified"], raw_row["modified"]);
    let opened = call(&host, "velm:open-board", json!({ "id": "road-trip" })).await;
    assert_eq!(opened["path"], "boards.html?board=road-trip");
    let missing = host.call("velm:open-board", json!({ "id": "nope" })).await.unwrap_err();
    assert_eq!(missing.code.as_str(), "VELM_BOARD_NOT_FOUND");
    let refused = host
        .call("velm:new-board", json!({ "title": "a/b" }))
        .await
        .unwrap_err();
    assert_eq!(
        refused.code.as_str(),
        "VELM_INVALID_PARAMS",
        "velmd's 400 for a bad name: {refused}"
    );

    // An ordered stop: velmd ends, its lock and port are free, runtime.json is gone.
    let pid = connection.pid;
    host.shutdown().await;
    assert!(!data.join("runtime.json").exists());
    assert!(
        TcpStream::connect(("127.0.0.1", port)).is_err(),
        "nothing answers on the old port"
    );
    assert!(!alive(pid), "velmd {pid} ended");

    // The boards are on disk: a new host on the same folder sees them (and could take the folder's lock).
    let (again_host, _events) = host_from(&velmd, &data);
    let boards = call(&again_host, "velm:list-boards", Value::Null).await;
    assert!(ids(&boards).contains(&"road-trip".to_owned()), "{boards}");
    again_host.shutdown().await;
}

fn host_from(velmd: &Path, data: &Path) -> (Arc<VelmHost>, mpsc::Receiver<HostEvent>) {
    host(settings(velmd, data))
}

fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
    } else {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_killed_velmd_is_restarted_and_keeps_its_boards() {
    let Some(velmd) = real_velmd() else { return };
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("velm");
    let (host, _events) = host(settings(&velmd, &data));
    let first = call(&host, "velm:connect-info", Value::Null).await;
    call(&host, "velm:new-board", json!({ "title": "Notes" })).await;
    let pid = host.connection().unwrap().pid;

    kill_hard(pid);
    let status = wait_state(&host, "running", 2).await;
    assert_eq!(status["restarts"], 1, "{status}");
    let second = call(&host, "velm:connect-info", Value::Null).await;
    assert_ne!(first["token"], second["token"], "a new instance has a new token");
    assert_ne!(host.connection().unwrap().pid, pid);
    let boards = call(&host, "velm:list-boards", Value::Null).await;
    assert_eq!(ids(&boards), vec!["notes".to_owned()], "{boards}");
    // A board call made with the old connection's details would get 401 or no answer; the host's own calls follow.
    let old = http::Request {
        method: "GET",
        path: "/api/v1/boards",
        token: first["token"].as_str(),
        body: None,
    };
    let port = u16::try_from(second["port"].as_u64().unwrap()).unwrap();
    assert_eq!(
        http::send(port, &old, Duration::from_secs(5)).await.unwrap().status,
        401
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_writer_on_one_folder_is_refused_by_velmd() {
    let Some(velmd) = real_velmd() else { return };
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("velm");
    // Another velmd (not ours) already serves the folder.
    let mut other = Sidecar::start(&velmd, &data, std::process::id());
    let mut settings = settings(&velmd, &data);
    settings.timing.max_failures = 2;
    let (host, _events) = host(settings);
    let error = host.call("velm:connect-info", Value::Null).await.unwrap_err();
    assert_eq!(error.code.as_str(), "VELM_DATA_IN_USE", "{error}");
    assert_eq!(call(&host, "velm:status", Value::Null).await["state"], "failed");

    // Once it is gone, a restart takes the folder.
    other.close_stdin();
    assert_eq!(other.stopped_reason(), "stdin-eof");
    let status = call(&host, "velm:restart", Value::Null).await;
    assert_eq!(status["state"], "running", "{status}");
    host.shutdown().await;
}

#[test]
fn velmd_stops_by_itself_when_the_app_is_gone() {
    let Some(velmd) = real_velmd() else { return };
    // stdin closes (the app ended in any way): velmd drains and stops.
    let temp = tempfile::tempdir().unwrap();
    let mut sidecar = Sidecar::start(&velmd, &temp.path().join("a"), std::process::id());
    sidecar.close_stdin();
    assert_eq!(sidecar.stopped_reason(), "stdin-eof");
    assert_eq!(sidecar.exit_code(), Some(0));

    // The parent process ends while stdin stays open (the backup lifeline, `--parent-pid`).
    let mut parent = long_lived_process(temp.path());
    let mut sidecar = Sidecar::start(&velmd, &temp.path().join("b"), parent.id());
    parent.kill().unwrap();
    parent.wait().unwrap(); // reaped, so the pid is really gone
    let started = Instant::now();
    assert_eq!(sidecar.stopped_reason(), "parent-exit");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    assert_eq!(sidecar.exit_code(), Some(0));
}

/// A process that runs until it is killed: the fake velmd in a mode that waits for its stdin.
fn long_lived_process(dir: &Path) -> Child {
    let folder = dir.join("parent");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("fake-velmd.json"),
        json!({ "starts": ["never-ready"] }).to_string(),
    )
    .unwrap();
    Command::new(env!("CARGO_BIN_EXE_fake-velmd"))
        .args(["--data-dir".as_ref(), folder.as_os_str()])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// velmd started with the host's own arguments, outside the supervisor.
struct Sidecar {
    child: Child,
    lines: std::io::Lines<BufReader<std::process::ChildStdout>>,
}

impl Sidecar {
    fn start(velmd: &Path, data: &Path, parent_pid: u32) -> Self {
        let spec = LaunchSpec {
            binary: velmd.to_path_buf(),
            data_dir: data.to_path_buf(),
            port: 0,
            app_origins: vec!["codebot-app://app".into()],
            token: codebot_velm_host::token::new_token().unwrap(),
            parent_pid,
        };
        let mut child = Command::new(velmd)
            .args(args(&spec))
            .env("VELMD_TOKEN", &spec.token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(ready["velmd"], "ready", "{ready}");
        Self { child, lines }
    }

    fn close_stdin(&mut self) {
        drop(self.child.stdin.take());
    }

    /// Reads stdout to the stopped line (velmd prints nothing else in sidecar mode after ready).
    fn stopped_reason(&mut self) -> String {
        for line in self.lines.by_ref() {
            let line: Value = serde_json::from_str(&line.unwrap()).unwrap();
            if line["velmd"] == "stopped" {
                return line["reason"].as_str().unwrap().to_owned();
            }
        }
        panic!("stdout ended without a stopped line");
    }

    fn exit_code(&mut self) -> Option<i32> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            assert!(Instant::now() < deadline, "velmd did not exit");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
