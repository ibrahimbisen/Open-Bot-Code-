//! The supervisor and the `velm:*` methods against `fake-velmd` (src/bin/fake-velmd.rs): start, crash and restart,
//! give up, hang, port reuse, one writer per folder, ordered stop and the refusals. Each test has its own temp folder.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use codebot_velm_host::{HostEvent, Settings, Timing, VelmHost, WAITING_FOR_APP};
use serde_json::{Value, json};
use tokio::sync::mpsc;

const FAKE: &str = env!("CARGO_BIN_EXE_fake-velmd");

fn timing() -> Timing {
    Timing {
        ready_timeout: Duration::from_secs(5),
        health_interval: Duration::from_millis(200),
        health_timeout: Duration::from_millis(300),
        health_misses: 2,
        backoff_initial: Duration::from_millis(50),
        backoff_max: Duration::from_millis(200),
        stable_after: Duration::from_secs(60),
        max_failures: 3,
        stop_grace: Duration::from_secs(1),
        term_grace: Duration::from_millis(500),
        wait_ready: Duration::from_secs(10),
        request_timeout: Duration::from_secs(3),
        flush_wait: Duration::from_millis(500),
    }
}

fn settings(dir: &Path) -> Settings {
    let mut settings = Settings::from_vars(if cfg!(windows) { "windows" } else { "macos" }, &|_| None);
    settings.enabled = true;
    settings.data_dir_override = Some(dir.to_path_buf());
    settings.velmd_override = Some(PathBuf::from(FAKE));
    settings.home = None;
    settings.app_origins = vec!["tauri://localhost".into(), "codebot-app://app".into()];
    settings.timing = timing();
    settings
}

fn script(dir: &Path, value: Value) {
    std::fs::write(dir.join("fake-velmd.json"), value.to_string()).unwrap();
}

fn log(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("fake-velmd.log"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn starts(dir: &Path) -> Vec<Value> {
    log(dir)
        .into_iter()
        .filter(|entry| entry.get("start").is_some())
        .collect()
}

fn host(dir: &Path) -> (std::sync::Arc<VelmHost>, mpsc::Receiver<HostEvent>) {
    host_with(settings(dir))
}

fn host_with(settings: Settings) -> (std::sync::Arc<VelmHost>, mpsc::Receiver<HostEvent>) {
    let (tx, rx) = mpsc::channel(256);
    (VelmHost::new(settings, tx), rx)
}

async fn call(host: &VelmHost, method: &str, params: Value) -> Result<Value, codebot_velm_host::Problem> {
    host.call(method, params).await
}

/// Waits for the status to reach `state` (and, when given, `generation`).
async fn wait_state(host: &VelmHost, state: &str, generation: Option<u64>) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let status = call(host, "velm:status", Value::Null).await.unwrap();
        if status["state"] == state && generation.is_none_or(|g| status["generation"] == g) {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "no {state} (generation {generation:?}); last {status}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Waits until the log has a line with `{"stopped": reason}`.
async fn wait_stopped_line(dir: &Path, reason: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !log(dir).iter().any(|e| e["stopped"] == reason) {
        assert!(Instant::now() < deadline, "no stopped line {reason}: {:?}", log(dir));
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn starts_on_first_use_and_serves_the_board_methods() {
    let dir = tempfile::tempdir().unwrap();
    script(
        dir.path(),
        json!({ "starts": ["normal"], "boards": [{ "id": "notes", "title": "Notes" }] }),
    );
    let (host, mut events) = host(dir.path());

    let status = call(&host, "velm:status", Value::Null).await.unwrap();
    assert_eq!(status["state"], "stopped");
    assert!(
        starts(dir.path()).is_empty(),
        "nothing starts before a call needs velmd"
    );

    let info = call(&host, "velm:connect-info", Value::Null).await.unwrap();
    let port = info["port"].as_u64().unwrap();
    let token = info["token"].as_str().unwrap().to_owned();
    assert_eq!(token.len(), 64);
    assert_eq!(info["url"], format!("http://127.0.0.1:{port}"));
    assert_eq!(info["origin"], info["url"]);
    let status = call(&host, "velm:status", Value::Null).await.unwrap();
    assert_eq!(
        (
            status["state"].as_str(),
            status["port"].as_u64(),
            status["generation"].as_u64()
        ),
        (Some("running"), Some(port), Some(1))
    );
    assert_eq!(status["version"], "0.0.0-fake");
    assert!(!status.to_string().contains(&token), "the status never holds the token");

    // The command line and the environment follow the contract.
    let first = &starts(dir.path())[0];
    let args: Vec<&str> = first["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    let data_dir = dir.path().to_string_lossy().into_owned();
    let pid = std::process::id().to_string();
    assert_eq!(
        args,
        [
            "serve",
            "--sidecar",
            "--data-dir",
            data_dir.as_str(),
            "--port",
            "0",
            "--app-origin",
            "tauri://localhost",
            "--app-origin",
            "codebot-app://app",
            "--parent-pid",
            pid.as_str()
        ]
    );
    let allowed = [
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
        "VELMD_TOKEN",
        "__CF_USER_TEXT_ENCODING",
    ];
    for name in first["env"].as_array().unwrap() {
        let name = name.as_str().unwrap();
        assert!(
            allowed.iter().any(|a| a.eq_ignore_ascii_case(name)),
            "velmd got {name} from the app's environment"
        );
    }

    // The runtime files for the native app.
    let runtime: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("runtime.json")).unwrap()).unwrap();
    assert_eq!(
        (runtime["port"].as_u64(), runtime["token"].as_str()),
        (Some(port), Some(token.as_str()))
    );
    let state: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("velm-host.json")).unwrap()).unwrap();
    assert_eq!(state["lastPort"].as_u64(), Some(port));

    // Boards.
    let boards = call(&host, "velm:list-boards", Value::Null).await.unwrap();
    assert_eq!(
        boards,
        json!([{ "id": "notes", "title": "Notes", "items": 1, "modified": 1_700_000_000_000u64 }])
    );
    let made = call(&host, "velm:new-board", json!({ "title": " Road trip " }))
        .await
        .unwrap();
    assert_eq!(
        made,
        json!({ "id": "road-trip", "title": "Road trip", "path": "boards.html?board=road-trip" })
    );
    let untitled = call(&host, "velm:new-board", json!({})).await.unwrap();
    assert_eq!(untitled["title"], "Untitled board");
    let opened = call(&host, "velm:open-board", json!({ "id": "notes" })).await.unwrap();
    assert_eq!(
        opened,
        json!({ "id": "notes", "title": "Notes", "path": "boards.html?board=notes" })
    );
    let missing = call(&host, "velm:open-board", json!({ "id": "nope" }))
        .await
        .unwrap_err();
    assert_eq!(missing.code.as_str(), "VELM_BOARD_NOT_FOUND");
    let bad = call(&host, "velm:open-board", json!({})).await.unwrap_err();
    assert_eq!(bad.code.as_str(), "VELM_INVALID_PARAMS");

    // The newest open request waits for a renderer once, and each request is also an event.
    assert_eq!(
        call(&host, "velm:take-pending-open", Value::Null).await.unwrap(),
        json!({ "id": "notes", "title": "Notes" })
    );
    assert_eq!(
        call(&host, "velm:take-pending-open", Value::Null).await.unwrap(),
        Value::Null
    );
    // Open requests are sent by the call itself; change events come from their own task and may be merged (the
    // newest state wins), so read until the `running` one.
    let mut opens = Vec::new();
    let mut changes = Vec::new();
    while opens.len() < 3 || changes.last() != Some(&json!("running")) {
        let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap_or_else(|_| panic!("events stopped at {opens:?} {changes:?}"))
            .expect("events go on");
        match event.name {
            "velm:open-requested" => opens.push(event.payload["id"].clone()),
            "velm:changed" => changes.push(event.payload["state"].clone()),
            other => panic!("unexpected event {other}"),
        }
    }
    assert_eq!(opens, vec![json!("road-trip"), json!("untitled-board"), json!("notes")]);
    assert!(
        changes.iter().all(|state| state == "starting" || state == "running"),
        "a clean start shows only starting and running: {changes:?}"
    );

    // Ordered stop: stdin EOF, the runtime file goes, the status says stopped.
    host.shutdown().await;
    wait_stopped_line(dir.path(), "stdin-eof").await;
    assert!(!dir.path().join("runtime.json").exists());
    assert_eq!(host.snapshot().state, codebot_velm_host::State::Stopped);
    assert_eq!(
        call(&host, "velm:connect-info", Value::Null)
            .await
            .unwrap_err()
            .code
            .as_str(),
        "VELM_SHUTTING_DOWN"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_restarts_velmd_with_a_new_port_and_token() {
    let dir = tempfile::tempdir().unwrap();
    script(dir.path(), json!({ "starts": ["crash-after:400", "normal"] }));
    let (host, _events) = host(dir.path());
    let first = call(&host, "velm:connect-info", Value::Null).await.unwrap();
    assert_eq!(first["generation"], 1);
    let status = wait_state(&host, "running", Some(2)).await;
    assert_eq!(status["restarts"], 1);
    let second = call(&host, "velm:connect-info", Value::Null).await.unwrap();
    assert_eq!(second["generation"], 2);
    assert_ne!(first["token"], second["token"]);
    // The second start asked for the first port again (the native app keys boards by server URL).
    let ports: Vec<Value> = starts(dir.path()).iter().map(|s| s["port"].clone()).collect();
    assert_eq!(ports, vec![json!(0), first["port"].clone()]);
    // Unix rebinds a port whose old connections are in TIME_WAIT (std sets SO_REUSEADDR); Windows may not, and then
    // the supervisor falls back to a free port, which the port test below covers.
    if cfg!(unix) {
        assert_eq!(second["port"], first["port"]);
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_failures_give_up_and_restart_tries_again() {
    let dir = tempfile::tempdir().unwrap();
    script(dir.path(), json!({ "starts": ["exit:3"] }));
    let (host, _events) = host(dir.path());
    let error = call(&host, "velm:connect-info", Value::Null).await.unwrap_err();
    assert_eq!(error.code.as_str(), "VELMD_EXITED", "{error}");
    let status = call(&host, "velm:status", Value::Null).await.unwrap();
    assert_eq!(
        (status["state"].as_str(), status["code"].as_str()),
        (Some("failed"), Some("VELMD_EXITED"))
    );
    assert_eq!(starts(dir.path()).len(), 3, "max_failures starts, then it gives up");

    script(dir.path(), json!({ "starts": ["normal"] }));
    let status = call(&host, "velm:restart", Value::Null).await.unwrap();
    assert_eq!(status["state"], "running", "{status}");
    assert_eq!(status["restarts"], 0);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refused_arguments_and_old_builds_are_not_retried() {
    for (mode, code) in [
        ("error:usage:64", "VELMD_USAGE"),
        ("exit:64", "VELMD_USAGE"),
        ("old-api", "VELMD_TOO_OLD"),
        ("bad-ready", "VELMD_TOO_OLD"),
        ("wrong-token", "VELMD_USAGE"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        script(dir.path(), json!({ "starts": [mode] }));
        let (host, _events) = host(dir.path());
        let error = call(&host, "velm:connect-info", Value::Null).await.unwrap_err();
        assert_eq!(error.code.as_str(), code, "{mode}: {error}");
        assert_eq!(starts(dir.path()).len(), 1, "{mode} is not retried");
        host.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_locked_folder_and_a_start_failure_are_retried() {
    let dir = tempfile::tempdir().unwrap();
    script(
        dir.path(),
        json!({ "starts": ["error:data-locked:75", "exit:75", "normal"] }),
    );
    let (host, _events) = host(dir.path());
    call(&host, "velm:connect-info", Value::Null).await.unwrap();
    let status = call(&host, "velm:status", Value::Null).await.unwrap();
    assert_eq!(
        (status["state"].as_str(), status["restarts"].as_u64()),
        (Some("running"), Some(2))
    );
    assert_eq!(starts(dir.path()).len(), 3);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_taken_last_port_is_replaced_by_a_free_one_at_once() {
    let dir = tempfile::tempdir().unwrap();
    script(dir.path(), json!({ "starts": ["normal"] }));
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let taken_port = taken.local_addr().unwrap().port();
    std::fs::write(
        dir.path().join("velm-host.json"),
        json!({ "lastPort": taken_port }).to_string(),
    )
    .unwrap();
    let (host, _events) = host(dir.path());
    let info = call(&host, "velm:connect-info", Value::Null).await.unwrap();
    assert_ne!(info["port"], taken_port);
    let ports: Vec<Value> = starts(dir.path()).iter().map(|s| s["port"].clone()).collect();
    assert_eq!(ports, vec![json!(taken_port), json!(0)]);
    let status = call(&host, "velm:status", Value::Null).await.unwrap();
    assert_eq!(status["restarts"], 0, "a taken port is not a failure");
    host.shutdown().await;
    drop(taken);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hung_velmd_is_killed_and_restarted() {
    let dir = tempfile::tempdir().unwrap();
    // The first instance answers its two start checks (health, token), then never answers again.
    script(dir.path(), json!({ "starts": ["hang-after:2", "normal"] }));
    let mut settings = settings(dir.path());
    // A long pause before the next start, so the status can be read while it waits.
    settings.timing.backoff_initial = Duration::from_millis(800);
    settings.timing.backoff_max = Duration::from_millis(800);
    let (host, mut events) = host_with(settings);
    let first = call(&host, "velm:connect-info", Value::Null).await.unwrap();
    let first_pid = starts(dir.path())[0]["pid"].as_u64().unwrap();
    let waiting = wait_state(&host, "starting", None).await;
    assert_eq!(
        (waiting["restarting"].as_bool(), waiting["lastProblem"]["code"].as_str()),
        (Some(true), Some("VELMD_UNHEALTHY")),
        "{waiting}"
    );
    let status = wait_state(&host, "running", Some(2)).await;
    assert_eq!(status["restarts"], 1);
    assert!(status["lastProblem"].is_null(), "a ready instance clears the problem");
    let second = call(&host, "velm:connect-info", Value::Null).await.unwrap();
    assert_ne!(first["token"], second["token"]);
    assert!(!process_alive(first_pid), "the hung instance was ended");
    let mut saw_unhealthy = false;
    while let Ok(event) = events.try_recv() {
        if event.payload["lastProblem"]["code"] == "VELMD_UNHEALTHY" {
            saw_unhealthy = true;
        }
    }
    assert!(saw_unhealthy, "a change event named the health problem");
    host.shutdown().await;
}

/// Whether a process with this id still runs (Unix: signal 0; Windows: tasklist).
fn process_alive(pid: u64) -> bool {
    if cfg!(windows) {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
    } else {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_escalates_when_velmd_ignores_its_stdin() {
    let dir = tempfile::tempdir().unwrap();
    script(dir.path(), json!({ "starts": ["ignore-eof"] }));
    let (host, _events) = host(dir.path());
    let info = call(&host, "velm:connect-info", Value::Null).await.unwrap();
    let port = u16::try_from(info["port"].as_u64().unwrap()).unwrap();
    let started = Instant::now();
    let status = call(&host, "velm:stop", json!({ "flush": false })).await.unwrap();
    let took = started.elapsed();
    assert_eq!(status["state"], "stopped");
    assert!(
        took >= timing().stop_grace,
        "it waited for the clean stop first ({took:?})"
    );
    assert!(took < Duration::from_secs(8), "then it ended velmd ({took:?})");
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", port)).is_err(),
        "nothing answers on the port"
    );
    assert!(!dir.path().join("runtime.json").exists());
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_during_a_slow_start_ends_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    script(dir.path(), json!({ "starts": ["slow:3000"] }));
    let (host, _events) = host(dir.path());
    let waiting = {
        let host = std::sync::Arc::clone(&host);
        tokio::spawn(async move { call(&host, "velm:connect-info", Value::Null).await })
    };
    wait_state(&host, "starting", None).await;
    let started = Instant::now();
    call(&host, "velm:stop", Value::Null).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "stop did not wait for the slow start"
    );
    let error = waiting.await.unwrap().unwrap_err();
    assert_eq!(error.code.as_str(), "VELM_STOPPED");
    assert_eq!(
        call(&host, "velm:status", Value::Null).await.unwrap()["state"],
        "stopped"
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_never_gets_ready_times_out() {
    let dir = tempfile::tempdir().unwrap();
    script(dir.path(), json!({ "starts": ["never-ready"] }));
    let mut settings = settings(dir.path());
    settings.timing.ready_timeout = Duration::from_millis(400);
    settings.timing.max_failures = 2;
    let (host, _events) = host_with(settings);
    let error = call(&host, "velm:connect-info", Value::Null).await.unwrap_err();
    assert_eq!(error.code.as_str(), "VELMD_START_TIMEOUT", "{error}");
    assert_eq!(starts(dir.path()).len(), 2);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_folder_has_one_supervisor() {
    let dir = tempfile::tempdir().unwrap();
    script(dir.path(), json!({ "starts": ["normal"] }));
    let (first, _a) = host(dir.path());
    call(&first, "velm:connect-info", Value::Null).await.unwrap();
    let (second, _b) = host(dir.path());
    let error = call(&second, "velm:connect-info", Value::Null).await.unwrap_err();
    assert_eq!(error.code.as_str(), "VELM_DATA_IN_USE", "{error}");
    assert_eq!(
        starts(dir.path()).len(),
        1,
        "the second host never started a second writer"
    );
    assert!(
        dir.path().join("runtime.json").exists(),
        "the second host gave up without removing the first one's runtime.json"
    );
    first.shutdown().await;
    let status = call(&second, "velm:restart", Value::Null).await.unwrap();
    assert_eq!(status["state"], "running", "{status}");
    second.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configure_changes_folders_only_while_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    script(dir.path(), json!({ "starts": ["normal"] }));
    let mut settings = settings(dir.path());
    settings.data_dir_override = None;
    settings.data_dir = Some(dir.path().to_path_buf());
    // As if CODEBOT_USER_DATA had named the folder: no wait for the app's configure.
    settings.awaits_app = false;
    let (host, _events) = host_with(settings);
    call(&host, "velm:connect-info", Value::Null).await.unwrap();
    let error = call(&host, "velm:configure", json!({ "userData": other.path() }))
        .await
        .unwrap_err();
    assert_eq!(error.code.as_str(), "VELM_RUNNING");
    // The same origins again change nothing, so that is fine while it runs.
    call(
        &host,
        "velm:configure",
        json!({ "appOrigins": ["tauri://localhost", "codebot-app://app"] }),
    )
    .await
    .unwrap();
    call(&host, "velm:stop", json!({ "flush": false })).await.unwrap();
    let status = call(&host, "velm:configure", json!({ "userData": other.path() }))
        .await
        .unwrap();
    assert_eq!(status["dataDir"], json!(other.path().join("velm")));
    let bad = call(&host, "velm:configure", json!({ "appOrigins": ["not an origin"] }))
        .await
        .unwrap_err();
    assert_eq!(bad.code.as_str(), "VELM_INVALID_PARAMS");
    host.shutdown().await;
}

/// Settings whose data folder is only a guess (no CODEBOT_USER_DATA, no CODEBOT_VELM_DATA_DIR), as in the app.
fn guessed_settings(guess: &Path) -> Settings {
    let mut settings = settings(guess);
    settings.data_dir_override = None;
    settings.data_dir = Some(guess.to_path_buf());
    assert!(settings.waits_for_app());
    settings
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_waits_for_the_apps_folders() {
    let guess = tempfile::tempdir().unwrap();
    let user_data = tempfile::tempdir().unwrap();
    let real = user_data.path().join("velm");
    std::fs::create_dir_all(&real).unwrap();
    script(guess.path(), json!({ "starts": ["normal"] }));
    script(&real, json!({ "starts": ["normal"] }));
    let (host, _events) = host_with(guessed_settings(guess.path()));

    // An agent tool asks for velmd before the app has configured Velm (velm-tools calls `connect`).
    let early = tokio::spawn({
        let host = std::sync::Arc::clone(&host);
        async move { host.connect().await }
    });
    let status = wait_state(&host, "starting", None).await;
    assert_eq!(status["lastProblem"]["code"], "VELM_UNAVAILABLE", "{status}");
    assert_eq!(status["lastProblem"]["message"], WAITING_FOR_APP, "{status}");
    // `velm:start` and a second caller join the same held start.
    call(&host, "velm:start", Value::Null).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(starts(guess.path()).is_empty(), "nothing starts in the guessed folder");
    assert!(starts(&real).is_empty(), "nothing starts before the app's configure");
    assert!(!early.is_finished(), "the caller waits for the app");

    // The app's configure ends the wait: velmd starts in the app's folder, with the app's origins.
    let configured = call(
        &host,
        "velm:configure",
        json!({ "userData": user_data.path(), "appOrigins": ["codebot-app://app"] }),
    )
    .await
    .unwrap();
    assert!(configured["lastProblem"].is_null(), "{configured}");
    assert_eq!(configured["dataDir"], json!(real), "{configured}");
    let connection = tokio::time::timeout(Duration::from_secs(10), early)
        .await
        .expect("the early caller is answered")
        .unwrap()
        .expect("velmd started for the early caller");
    let status = wait_state(&host, "running", None).await;
    assert_eq!(status["port"].as_u64(), Some(u64::from(connection.port)));
    let launched = starts(&real);
    assert_eq!(launched.len(), 1, "{launched:?}");
    let args: Vec<&str> = launched[0]["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    let data_dir = real.to_string_lossy().into_owned();
    assert!(args.windows(2).any(|pair| pair == ["--data-dir", data_dir.as_str()]), "{args:?}");
    let origins: Vec<&str> = args
        .windows(2)
        .filter(|pair| pair[0] == "--app-origin")
        .map(|pair| pair[1])
        .collect();
    assert_eq!(origins, ["codebot-app://app"]);
    assert!(starts(guess.path()).is_empty());
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_start_says_why_it_waits_and_stop_ends_it() {
    let guess = tempfile::tempdir().unwrap();
    script(guess.path(), json!({ "starts": ["normal"] }));
    // Another app's velmd owns the runtime.json in this folder.
    std::fs::write(guess.path().join("runtime.json"), r#"{"port":1}"#).unwrap();
    let mut settings = guessed_settings(guess.path());
    settings.timing.wait_ready = Duration::from_millis(400);
    let (host, _events) = host_with(settings);

    let error = call(&host, "velm:connect-info", Value::Null).await.unwrap_err();
    assert_eq!(error.code.as_str(), "VELM_UNAVAILABLE", "{error}");
    assert!(error.message.contains(WAITING_FOR_APP), "{error}");
    let restarted = call(&host, "velm:restart", Value::Null).await.unwrap();
    assert_eq!(restarted["state"], "starting", "a restart is held the same way: {restarted}");

    // A stop drops the held start, so a later configure starts nothing.
    call(&host, "velm:stop", json!({ "flush": false })).await.unwrap();
    let status = call(&host, "velm:status", Value::Null).await.unwrap();
    assert_eq!(status["state"], "stopped", "{status}");
    assert!(status["lastProblem"].is_null(), "{status}");
    let configured = call(&host, "velm:configure", json!({})).await.unwrap();
    assert_eq!(configured["state"], "stopped", "{configured}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(starts(guess.path()).is_empty());
    host.shutdown().await;
    assert!(
        guess.path().join("runtime.json").exists(),
        "a host that never held the folder leaves its runtime.json alone"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_unsupported_and_missing_velmd_start_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut off = settings(dir.path());
    off.enabled = false;
    let (host, _e) = host_with(off);
    let status = call(&host, "velm:status", Value::Null).await.unwrap();
    assert_eq!(
        (status["state"].as_str(), status["code"].as_str()),
        (Some("disabled"), Some("VELM_DISABLED"))
    );
    for method in ["velm:connect-info", "velm:list-boards", "velm:start"] {
        assert_eq!(
            call(&host, method, Value::Null).await.unwrap_err().code.as_str(),
            "VELM_DISABLED",
            "{method}"
        );
    }
    assert_eq!(
        call(&host, "velm:restart", Value::Null).await.unwrap()["state"],
        "disabled"
    );
    host.shutdown().await;

    let mut linux = settings(dir.path());
    linux.os = "linux".into();
    let (host, _e) = host_with(linux);
    let status = call(&host, "velm:status", Value::Null).await.unwrap();
    assert_eq!(
        (status["state"].as_str(), status["code"].as_str()),
        (Some("disabled"), Some("VELM_UNSUPPORTED"))
    );
    assert_eq!(
        call(&host, "velm:connect-info", Value::Null)
            .await
            .unwrap_err()
            .code
            .as_str(),
        "VELM_UNSUPPORTED"
    );
    host.shutdown().await;

    let mut missing = settings(dir.path());
    missing.velmd_override = Some(dir.path().join("no-such-velmd"));
    let (host, _e) = host_with(missing);
    let error = call(&host, "velm:connect-info", Value::Null).await.unwrap_err();
    assert_eq!(error.code.as_str(), "VELMD_NOT_FOUND");
    assert!(error.message.contains("CODEBOT_VELMD_PATH"), "{error}");
    host.shutdown().await;
    assert!(starts(dir.path()).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_native_apps_folder_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let vellum = dir.path().join("Application Support").join("Vellum");
    let (host, _e) = host_with(settings(&vellum));
    let error = call(&host, "velm:connect-info", Value::Null).await.unwrap_err();
    assert_eq!(error.code.as_str(), "VELM_DATA_DIR");
    assert!(!vellum.exists(), "nothing was created in it");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_and_stop_let_the_page_push_its_edits_first() {
    let dir = tempfile::tempdir().unwrap();
    script(dir.path(), json!({ "starts": ["normal"] }));
    let (host, events) = host(dir.path());
    // Nothing runs yet, so a stop asks the page nothing.
    let started = Instant::now();
    call(&host, "velm:stop", Value::Null).await.unwrap();
    assert!(started.elapsed() < timing().flush_wait, "no flush wait while stopped");
    call(&host, "velm:connect-info", Value::Null).await.unwrap();

    // A page that answers: the request comes while the old velmd still runs, and the restart follows the answer.
    let page = {
        let host = std::sync::Arc::clone(&host);
        tokio::spawn(async move {
            let mut events = events;
            loop {
                let event = events.recv().await.expect("events go on");
                if event.name == "velm:flush-requested" {
                    let status = call(&host, "velm:status", Value::Null).await.unwrap();
                    assert_eq!(
                        (status["state"].as_str(), status["generation"].as_u64()),
                        (Some("running"), Some(1)),
                        "{status}"
                    );
                    let answer = call(
                        &host,
                        "velm:flush-done",
                        json!({ "id": event.payload["id"], "unsaved": false }),
                    )
                    .await
                    .unwrap();
                    assert_eq!(answer, json!({ "accepted": true }));
                    return (event.payload["id"].clone(), events);
                }
            }
        })
    };
    let started = Instant::now();
    let status = call(&host, "velm:restart", Value::Null).await.unwrap();
    assert_eq!(
        (status["state"].as_str(), status["generation"].as_u64()),
        (Some("running"), Some(2)),
        "{status}"
    );
    let (first_id, mut events) = page.await.unwrap();
    assert_eq!(first_id, json!(1));
    assert!(
        started.elapsed() < timing().flush_wait,
        "an answer ends the wait at once"
    );
    // A restart on request shows `starting` (with `restarting` while the old instance stops), never `stopped`.
    // Change events come from their own task, so read them up to the new `running` one.
    let mut seen = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("a change event")
            .expect("events go on");
        if event.name == "velm:changed" {
            let state = event.payload["state"].clone();
            seen.push(state.clone());
            if state == "running" && event.payload["generation"] == 2 {
                break;
            }
        }
    }
    assert!(!seen.contains(&json!("stopped")), "{seen:?}");

    // No page answers: the stop waits flush_wait, then stops; a late answer is refused.
    let started = Instant::now();
    let status = call(&host, "velm:stop", Value::Null).await.unwrap();
    assert_eq!(status["state"], "stopped");
    assert!(started.elapsed() >= timing().flush_wait, "{:?}", started.elapsed());
    let mut asked = Vec::new();
    while let Ok(event) = events.try_recv() {
        if event.name == "velm:flush-requested" {
            asked.push(event.payload["id"].clone());
        }
    }
    assert_eq!(asked, vec![json!(2)]);
    assert_eq!(
        call(&host, "velm:flush-done", json!({ "id": 2 })).await.unwrap(),
        json!({ "accepted": false })
    );
    assert_eq!(
        call(&host, "velm:flush-done", json!({}))
            .await
            .unwrap_err()
            .code
            .as_str(),
        "VELM_INVALID_PARAMS"
    );

    // `flush: false` (the app knows no page is open) asks nothing.
    call(&host, "velm:connect-info", Value::Null).await.unwrap();
    call(&host, "velm:stop", json!({ "flush": false })).await.unwrap();
    while let Ok(event) = events.try_recv() {
        assert_ne!(event.name, "velm:flush-requested");
    }
    host.shutdown().await;
}
