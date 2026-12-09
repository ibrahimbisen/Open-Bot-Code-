//! The `velm:*` methods through the core's real line protocol (`codebot_bridge::server::serve`): results, the
//! `velm:changed`, `velm:open-requested` and `velm:flush-requested` events reaching the caller, the flush answer
//! arriving while `velm:stop` waits, and errors with `data.reason`.
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use codebot_bridge::protocol::code;
use codebot_bridge::server::{ExitReason, Registry, ServerConfig, serve};
use codebot_velm_host::{Settings, Timing, rpc};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf};
use tokio_util::sync::CancellationToken;

struct Client {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    write: WriteHalf<DuplexStream>,
    /// Events not looked at yet, in order.
    events: Vec<Value>,
    /// Replies that came while another one was awaited.
    replies: HashMap<u64, Value>,
}

impl Client {
    async fn next(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(20), self.lines.next_line())
            .await
            .expect("timeout")
            .unwrap()
            .expect("closed");
        serde_json::from_str(&line).unwrap()
    }

    /// Reads one message into `events` or `replies`.
    async fn read_one(&mut self) {
        let message = self.next().await;
        match message.get("id").and_then(Value::as_u64) {
            Some(id) => {
                self.replies.insert(id, message);
            }
            None => self.events.push(message),
        }
    }

    async fn send(&mut self, id: u64, method: &str, params: Value) {
        let frame = format!("{}\n", json!({ "id": id, "method": method, "params": params }));
        self.write.write_all(frame.as_bytes()).await.unwrap();
    }

    async fn reply(&mut self, id: u64) -> Value {
        loop {
            if let Some(reply) = self.replies.remove(&id) {
                return reply;
            }
            self.read_one().await;
        }
    }

    async fn call(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(id, method, params).await;
        self.reply(id).await
    }

    /// The next event with this name (earlier ones of other names stay kept).
    async fn event(&mut self, name: &str) -> Value {
        loop {
            if let Some(at) = self.events.iter().position(|e| e["event"] == name) {
                return self.events.remove(at);
            }
            self.read_one().await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn velm_methods_answer_over_the_sidecar_protocol() {
    let dir = tempfile::tempdir().unwrap();
    let script = json!({ "starts": ["normal"], "boards": [{ "id": "notes", "title": "Notes" }] });
    std::fs::write(dir.path().join("fake-velmd.json"), script.to_string()).unwrap();
    let mut settings = Settings::from_vars(if cfg!(windows) { "windows" } else { "macos" }, &|_| None);
    settings.enabled = true;
    settings.data_dir_override = Some(dir.path().to_path_buf());
    settings.velmd_override = Some(PathBuf::from(env!("CARGO_BIN_EXE_fake-velmd")));
    settings.home = None;
    settings.timing = Timing {
        stop_grace: Duration::from_secs(1),
        ..Timing::default()
    };

    let mut registry = Registry::with_builtin();
    let host = rpc::register_with(&mut registry, settings);
    let methods = registry.methods();
    for method in codebot_velm_host::METHODS {
        assert!(methods.iter().any(|m| m == method), "{method} is registered");
    }
    let (client, server_side) = tokio::io::duplex(1 << 16);
    let (sr, sw) = tokio::io::split(server_side);
    let server = tokio::spawn(serve(
        BufReader::new(sr),
        sw,
        registry,
        ServerConfig::default(),
        CancellationToken::new(),
    ));
    let (cr, write) = tokio::io::split(client);
    let mut client = Client {
        lines: BufReader::new(cr).lines(),
        write,
        events: Vec::new(),
        replies: HashMap::new(),
    };
    assert_eq!(client.next().await["event"], "$/ready");

    let reply = client.call(1, "velm:status", Value::Null).await;
    assert_eq!(reply["result"]["state"], "stopped", "{reply}");

    // connect-info starts velmd; the change events reach this client.
    let reply = client.call(2, "velm:connect-info", Value::Null).await;
    let token = reply["result"]["token"].as_str().expect("a token").to_owned();
    assert_eq!(token.len(), 64);
    let port = reply["result"]["port"].as_u64().unwrap();
    assert_eq!(reply["result"]["url"], format!("http://127.0.0.1:{port}"));
    loop {
        let change = client.event("velm:changed").await;
        assert!(
            !change.to_string().contains(&token),
            "a change event never holds the token: {change}"
        );
        if change["payload"]["state"] == "running" {
            assert_eq!(change["payload"]["port"], port);
            break;
        }
    }

    let reply = client.call(3, "velm:open-board", json!({ "id": "notes" })).await;
    assert_eq!(
        reply["result"],
        json!({ "id": "notes", "title": "Notes", "path": "boards.html?board=notes" }),
        "{reply}"
    );
    let opened = client.event("velm:open-requested").await;
    assert_eq!(opened["payload"], json!({ "id": "notes", "title": "Notes" }));
    let reply = client.call(4, "velm:take-pending-open", Value::Null).await;
    assert_eq!(reply["result"], json!({ "id": "notes", "title": "Notes" }));

    let reply = client.call(5, "velm:list-boards", Value::Null).await;
    assert_eq!(reply["result"][0]["id"], "notes", "{reply}");

    // A bad parameter is INVALID_PARAMS; other problems are INTERNAL with the code in data.reason.
    let reply = client.call(6, "velm:open-board", json!({ "id": "" })).await;
    assert_eq!(reply["error"]["code"], code::INVALID_PARAMS, "{reply}");
    assert_eq!(reply["error"]["data"]["reason"], "VELM_INVALID_PARAMS");
    let reply = client.call(7, "velm:open-board", json!({ "id": "missing" })).await;
    assert_eq!(reply["error"]["code"], code::INTERNAL, "{reply}");
    assert_eq!(reply["error"]["data"]["reason"], "VELM_BOARD_NOT_FOUND");
    let reply = client
        .call(8, "velm:configure", json!({ "userData": dir.path().join("elsewhere") }))
        .await;
    assert_eq!(reply["error"]["data"]["reason"], "VELM_RUNNING", "{reply}");

    // The quit order: velm:stop asks the page to push its edits; the answer comes on the same connection while the
    // stop waits (the default wait is 7 s, so a quick stop proves the answer arrived).
    let started = std::time::Instant::now();
    client.send(9, "velm:stop", Value::Null).await;
    let asked = client.event("velm:flush-requested").await;
    let reply = client
        .call(
            10,
            "velm:flush-done",
            json!({ "id": asked["payload"]["id"], "unsaved": false }),
        )
        .await;
    assert_eq!(reply["result"], json!({ "accepted": true }), "{reply}");
    let reply = client.reply(9).await;
    assert_eq!(reply["result"]["state"], "stopped", "{reply}");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    assert!(!dir.path().join("runtime.json").exists());

    let reply = client.call(11, "shutdown", Value::Null).await;
    assert_eq!(reply["result"]["ok"], true);
    assert_eq!(server.await.unwrap(), ExitReason::Requested);
    host.shutdown().await;
}
