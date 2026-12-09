//! End to end: the data ports of the engines read the app database (`codebot-db`'s `MainDb`) that core passes in,
//! instead of calling the TypeScript side (`host_ports::data`, `runtime:data.*`).
//!
//! The bridge server runs the `runtime:*` endpoints of [`codebot_runtime::rpc::register_with_db`] on in-memory pipes, over
//! a real SQLite database in a temporary folder. A fake app answers the port calls (`runtime:host.call`) that are not
//! data reads. Boot recovery is the engine: `recoverPersistedTurns` reads running turns, the conversation runtime and
//! the recovery messages, then writes the interrupted messages through the app (`persistConversationChanges` stays a host
//! call: writes are the app's).
#![cfg(feature = "rpc")]

use codebot_bridge::server::{Registry, ServerConfig, serve};
use codebot_db::endpoints::MainDb;
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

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

/// The app's answers to the port calls of boot recovery; every call is logged.
#[derive(Default)]
struct FakeApp {
    calls: Vec<(String, Value)>,
}

impl FakeApp {
    fn answer(&mut self, name: &str, args: &Value) -> Value {
        self.calls.push((name.to_string(), args.clone()));
        match name {
            "store.list" => json!([{ "id": "a1", "threadId": "th1", "provider": "codex" }]),
            "mailbox.unresolvedDeliveries" | "hooks.executionThreads" | "hooks.taskThreads" => json!([]),
            // The TypeScript answers of the reads, used only while the data ports are off.
            "store.database.readRunningTurnIds" => json!({}),
            "store.database.readConversationRuntime" => json!({ "activeTurnId": null, "latestMessage": null }),
            "store.database.readConversationRecoveryMessages" => json!([]),
            "store.database.persistConversationChanges" => json!(7),
            "conversation.ensureSnapshot" => {
                json!({ "agentId": "a1", "threadId": "th1", "activeTurnId": "t2", "revision": 3, "messages": [] })
            }
            _ => Value::Null,
        }
    }
}

struct Wire {
    client: Client,
    app: Arc<Mutex<FakeApp>>,
    stop: CancellationToken,
}

async fn start(db: Arc<MainDb>) -> Wire {
    let (client_io, server_io) = duplex(1 << 20);
    let (server_read, server_write) = tokio::io::split(server_io);
    let (client_read, mut client_write) = tokio::io::split(client_io);
    let mut registry = Registry::with_builtin();
    codebot_runtime::rpc::register_with_db(&mut registry, Arc::new(RuntimeService::new()), db);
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
                        let result = app.lock().unwrap().answer(call["name"].as_str().unwrap(), &call["args"]);
                        let client = client.clone();
                        let reply = json!({ "id": call["id"], "result": result });
                        tokio::spawn(async move { client.request("runtime:host.reply", reply).await });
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

/// A new empty folder for the database.
fn temp_folder(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let folder = std::env::temp_dir().join(format!("codebot-runtime-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// Agent a1 with thread th1, whose turn t2 was still running when the app stopped: its answer r3 is streaming.
fn seed(db: &MainDb) {
    let agent = json!({ "id": "a1", "name": "Alpha", "model": "gpt-5", "threadId": "th1", "updatedAt": "2026-09-02T08:00:00.000Z", "provider": "codex" });
    db.call(
        "db:roster.replace",
        &json!({
            "commandId": "roster:1",
            "agentsJson": [agent.to_string()],
            "eventType": "agents.synced",
            "payloadJson": json!({ "agents": [agent] }).to_string(),
        }),
    )
    .expect("seed the roster");
    db.call(
        "db:threads.writer.persistConversation",
        &json!({
            "activityId": "act-1",
            "commandId": "conv:1",
            "snapshot": {
                "agentId": "a1", "threadId": "th1", "activeTurnId": "t2", "revision": 0,
                "messages": [
                    { "id": "u2", "text": "Fix the parser", "createdAt": "2026-09-02T09:10:00.000Z", "author": "user", "status": "completed", "turnId": "t2" },
                    { "id": "r3", "text": "partial", "createdAt": "2026-09-02T09:10:50.000Z", "author": "assistant", "status": "streaming", "turnId": "t2" },
                ],
            },
            "eventType": "turn.updated",
            "payload": { "turnId": "t2" },
            "now": "2026-09-02T09:10:55.000Z",
        }),
    )
    .expect("seed the conversation");
}

fn names(calls: &[(String, Value)]) -> Vec<String> {
    calls.iter().map(|(name, _)| name.clone()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn boot_recovery_reads_the_app_database_and_writes_through_the_app() {
    let folder = temp_folder("data");
    let db = Arc::new(MainDb::new(Some(folder.clone())));
    seed(&db);
    let wire = start(Arc::clone(&db)).await;
    let now = 1_788_340_000_000_i64;

    // Data ports off (no `runtime:data.init` yet): the app answers the reads, which here find nothing to recover.
    let status = wire.client.request("runtime:data.status", json!({})).await;
    assert_eq!((status["database"].clone(), status["enabled"].clone()), (json!(true), json!(false)));
    let reply = wire.client.request("runtime:boot.recoverPersistedTurns", json!({ "ctx": "r1", "now": now })).await;
    assert_eq!(reply["status"], json!("ok"), "{reply}");
    let first = names(&std::mem::take(&mut wire.app.lock().unwrap().calls));
    for read in [
        "store.database.readRunningTurnIds",
        "store.database.readConversationRuntime",
        "store.database.readConversationRecoveryMessages",
    ] {
        assert!(first.contains(&read.to_string()), "{read} went to the app: {first:?}");
    }
    assert!(!first.contains(&"store.database.persistConversationChanges".to_string()), "{first:?}");

    // Data ports on: the reads run on the database, which has the streaming answer of t2.
    let init = wire
        .client
        .request("runtime:data.init", json!({ "userData": folder.display().to_string(), "appVersion": "0.0.0-test" }))
        .await;
    assert_eq!(init["enabled"], json!(true), "{init}");
    assert!(init["path"].as_str().is_some_and(|p| p.ends_with("codebot.db")), "{init}");
    let reply = wire.client.request("runtime:boot.recoverPersistedTurns", json!({ "ctx": "r2", "now": now })).await;
    assert_eq!(reply["status"], json!("ok"), "{reply}");
    let calls = std::mem::take(&mut wire.app.lock().unwrap().calls);
    let second = names(&calls);
    assert!(second.iter().all(|name| !name.starts_with("store.database.read")), "reads stayed native: {second:?}");
    assert_eq!(
        second,
        [
            "mailbox.unresolvedDeliveries",
            "store.list",
            "hooks.executionThreads",
            "hooks.taskThreads",
            "store.database.persistConversationChanges",
            "conversation.ensureSnapshot",
            "conversation.setSnapshot",
        ]
    );
    // The write carries the message that only the database had, marked interrupted, for the turn the database named.
    let change = &calls[4].1[0];
    assert_eq!(change["agentId"], json!("a1"));
    assert_eq!(change["threadId"], json!("th1"));
    assert_eq!(change["detail"], json!({ "turnId": "t2" }));
    let changed = change["changedMessages"].as_array().unwrap();
    assert_eq!(changed.len(), 1, "{change}");
    assert_eq!((changed[0]["id"].clone(), changed[0]["status"].clone()), (json!("r3"), json!("interrupted")));
    // The snapshot the app gets back has the revision of the write and no active turn.
    let snapshot = &calls[6].1[1];
    assert_eq!((snapshot["revision"].clone(), snapshot["activeTurnId"].clone()), (json!(7), Value::Null));

    let status = wire.client.request("runtime:data.status", json!({})).await;
    assert_eq!(status["answered"], json!(3), "{status}");
    assert_eq!((status["passed"].clone(), status["failed"].clone()), (json!(0), json!(0)), "{status}");
    wire.stop.cancel();
    drop(db);
    let _ = std::fs::remove_dir_all(&folder);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switched_off_area_leaves_its_reads_to_the_app() {
    let folder = temp_folder("data-off");
    // Only the usage area is on: the thread reads go to the app even after `runtime:data.init`.
    let areas = codebot_db::endpoints::Areas { usage: true, ..codebot_db::endpoints::Areas::default() };
    let db = Arc::new(MainDb::with_areas(Some(folder.clone()), areas));
    let wire = start(Arc::clone(&db)).await;
    let init = wire.client.request("runtime:data.init", json!({ "userData": folder.display().to_string() })).await;
    assert_eq!(init["enabled"], json!(true), "{init}");
    let reply = wire.client.request("runtime:boot.recoverPersistedTurns", json!({ "ctx": "r1", "now": 1 })).await;
    assert_eq!(reply["status"], json!("ok"), "{reply}");
    let calls = names(&std::mem::take(&mut wire.app.lock().unwrap().calls));
    assert!(calls.contains(&"store.database.readRunningTurnIds".to_string()), "{calls:?}");
    let status = wire.client.request("runtime:data.status", json!({})).await;
    assert_eq!((status["answered"].clone(), status["passed"].clone()), (json!(0), json!(3)), "{status}");
    wire.stop.cancel();
    drop(db);
    let _ = std::fs::remove_dir_all(&folder);
}
