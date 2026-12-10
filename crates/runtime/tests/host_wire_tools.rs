//! End to end: the CodeBot tool router over the real sidecar protocol (`runtime:tools.*`).
//!
//! The bridge server runs the `runtime:*` endpoints on in-memory pipes. A fake app answers the port calls of scope
//! `tools` (`runtime:host.call`) as the app's shared tables and sidebar store would. What must hold: the app gets the
//! port calls of each tool in order, the reply carries the answer, the remembered failures and the escaping errors, and
//! tool calls run in parallel (a slow port of one call does not hold another call).
#![cfg(feature = "rpc")]

use codebot_bridge::server::{Registry, ServerConfig, serve};
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

const SIDEBAR_AND_DATA: [&str; 9] = [
    "list_sections",
    "create_section",
    "rename_section",
    "delete_section",
    "assign_agent_section",
    "list_tables",
    "query_data",
    "execute_data",
    "delete_table",
];

#[derive(Clone)]
struct Client {
    out: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    next: Arc<AtomicU64>,
}

impl Client {
    async fn request(&self, method: &str, params: Value) -> Value {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        self.out.send(json!({ "id": id, "method": method, "params": params }).to_string()).unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(20), rx).await.expect("reply in time").unwrap();
        if let Some(error) = reply.get("error") {
            panic!("{method} failed: {error}");
        }
        reply["result"].clone()
    }
}

/// The app: answers each port call, and holds the answer of `tables.query ["SELECT 'slow'", []]` until the app has
/// answered a `tables.list` call.
#[derive(Default)]
struct FakeApp {
    calls: Vec<String>,
    held: Option<Value>,
    listed: bool,
}

impl FakeApp {
    fn answer(&self, name: &str, args: &[Value]) -> Result<Value, String> {
        match name {
            "tables.list" => Ok(json!({ "ok": true, "value": [{ "name": "people", "ownerAgentId": "a1", "rowCount": 2, "sql": "CREATE TABLE people (name TEXT)" }] })),
            "tables.query" => Ok(json!({ "ok": true, "value": { "columns": ["v"], "rows": [[args[0].as_str().unwrap_or_default()]], "truncated": false } })),
            "tables.remove" => Ok(json!({ "ok": false, "message": "You can delete only a table you created." })),
            "sidebar.getSnapshot" => Ok(json!({ "sections": [{ "id": "s1", "name": "Team", "agentIds": [] }] })),
            _ => Err(format!("The app has no port {name}.")),
        }
    }
}

struct Wire {
    client: Client,
    app: Arc<Mutex<FakeApp>>,
    stop: CancellationToken,
}

fn reply_of(call: &Value, answer: Result<Value, String>) -> Value {
    match answer {
        Ok(result) => json!({ "id": call["id"], "result": result }),
        Err(message) => json!({ "id": call["id"], "error": { "message": message } }),
    }
}

async fn start() -> Wire {
    let (client_io, server_io) = duplex(1 << 20);
    let (server_read, server_write) = tokio::io::split(server_io);
    let (client_read, mut client_write) = tokio::io::split(client_io);
    let mut registry = Registry::with_builtin();
    codebot_runtime::rpc::register(&mut registry, Arc::new(RuntimeService::new()));
    let stop = CancellationToken::new();
    tokio::spawn(serve(BufReader::new(server_read), server_write, registry, ServerConfig::default(), stop.clone()));
    let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Some(line) = out_rx.recv().await {
            client_write.write_all(format!("{line}\n").as_bytes()).await.unwrap();
        }
    });
    let client = Client { out, pending: Arc::default(), next: Arc::new(AtomicU64::new(1)) };
    let app = Arc::new(Mutex::new(FakeApp::default()));
    {
        let client = client.clone();
        let app = app.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(client_read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let message: Value = serde_json::from_str(&line).unwrap();
                match message.get("event").and_then(Value::as_str) {
                    Some("runtime:host.call") => {
                        let call = message["payload"].clone();
                        assert_eq!(call["scope"], "tools", "{call}");
                        let name = call["name"].as_str().unwrap().to_string();
                        let args = call["args"].as_array().cloned().unwrap_or_default();
                        let mut replies = Vec::new();
                        {
                            let mut app = app.lock().unwrap();
                            app.calls.push(format!("{name} {}", Value::Array(args.clone())));
                            let answer = app.answer(&name, &args);
                            if name == "tables.query" && args[0] == "SELECT 'slow'" && !app.listed {
                                app.held = Some(reply_of(&call, answer));
                            } else {
                                replies.push(reply_of(&call, answer));
                                if name == "tables.list" {
                                    app.listed = true;
                                    replies.extend(app.held.take());
                                }
                            }
                        }
                        for reply in replies {
                            let client = client.clone();
                            tokio::spawn(async move { client.request("runtime:host.reply", reply).await });
                        }
                    }
                    Some(_) => {}
                    None => {
                        let id = message["id"].as_u64().unwrap();
                        if let Some(tx) = client.pending.lock().unwrap().remove(&id) {
                            let _ = tx.send(message);
                        }
                    }
                }
            }
        });
    }
    Wire { client, app, stop }
}

fn call(id: &str, tool: &str, arguments: Value) -> Value {
    json!({
        "id": id,
        "call": { "threadId": "t1", "turnId": "u1", "callId": id, "namespace": "codebot", "tool": tool, "arguments": arguments },
        "agentId": "a1",
        "gate": { "features": { "routines": true, "channels": true, "marketplace": true, "chatApps": true }, "browser": true },
        "sidebar": true,
        "tables": true,
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_calls_run_on_the_app_ports_in_parallel() {
    let wire = start().await;
    let listed = wire.client.request("runtime:tools.list", json!({})).await;
    let tools: Vec<&str> = listed["tools"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(tools.ends_with(&SIDEBAR_AND_DATA), "{tools:?}");

    let slow = {
        let client = wire.client.clone();
        tokio::spawn(async move {
            client.request("runtime:tools.call", call("q1", "query_data", json!({ "sql": "SELECT 'slow'" }))).await
        })
    };
    while !wire.app.lock().unwrap().calls.iter().any(|c| c.starts_with("tables.query")) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let tables = wire.client.request("runtime:tools.call", call("l1", "list_tables", json!({}))).await;
    assert_eq!(tables["outcome"], "answer", "{tables}");
    assert_eq!(tables["answer"]["success"], true);
    let text: Value = serde_json::from_str(tables["answer"]["contentItems"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text["tables"][0]["name"], "people");
    let slow = tokio::time::timeout(Duration::from_secs(10), slow).await.expect("the slow call ends").unwrap();
    assert_eq!(slow["outcome"], "answer", "{slow}");
    assert!(slow["answer"]["contentItems"][0]["text"].as_str().unwrap().contains("SELECT 'slow'"));

    let refused = wire.client.request("runtime:tools.call", call("d1", "delete_table", json!({ "name": "people" }))).await;
    assert_eq!(refused["outcome"], "answer");
    assert_eq!(refused["answer"]["success"], false);
    assert_eq!(refused["remembered"][0]["tool"], "delete_table");
    assert_eq!(refused["remembered"][0]["answer"], refused["answer"]);

    let unknown_section =
        wire.client.request("runtime:tools.call", call("r1", "rename_section", json!({ "sectionId": "s9", "name": "X" }))).await;
    assert_eq!(unknown_section["outcome"], "answer");
    assert!(unknown_section["answer"]["contentItems"][0]["text"].as_str().unwrap().contains("Unknown sidebar section"));

    let bad = wire.client.request("runtime:tools.call", call("b1", "query_data", json!({ "sql": "" }))).await;
    assert_eq!(bad["outcome"], "error", "a zod failure of a data tool escapes: {bad}");

    let other = wire.client.request("runtime:tools.call", call("o1", "web_search", json!({ "query": "x" }))).await;
    assert_eq!(other["outcome"], "notHandled");
    assert_eq!(wire.client.request("runtime:tools.cancel", json!({ "id": "o1" })).await, json!(false));

    assert_eq!(
        wire.app.lock().unwrap().calls,
        [
            r#"tables.query ["SELECT 'slow'",[]]"#,
            "tables.list []",
            r#"tables.remove ["a1","people"]"#,
            "sidebar.getSnapshot []",
        ]
    );
    let stats = wire.client.request("runtime:tools.stats", json!({})).await;
    assert_eq!(stats["calls"], 6, "{stats}");
    assert_eq!(stats["answered"], 4, "{stats}");
    assert_eq!(stats["errors"], 1, "{stats}");
    assert_eq!(stats["notHandled"], 1, "{stats}");
    assert_eq!(stats["running"], 0, "{stats}");
    wire.stop.cancel();
}
