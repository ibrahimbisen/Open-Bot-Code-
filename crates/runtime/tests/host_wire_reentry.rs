//! End to end: an app callback that re-enters the agent engines while it answers a port call (REV-THREADS).
//!
//! In TypeScript the drain scheduler awaits the thread lifecycle, and the app answers the ports of one engine request
//! with code that may call another engine. When the answer of a port call waits for such a request, that request must
//! not wait for the request that made the port call: before the thread lifecycle had its own lock, it waited for the
//! engine lock until `LOCK_WAIT` (180 s) ran out. Each test makes the app re-enter once, waits for both replies with a
//! short deadline, and checks that the re-entering request ran while the first one waited.
#![cfg(feature = "rpc")]

use codebot_bridge::server::{Registry, ServerConfig, serve};
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// Far below `LOCK_WAIT`: a request that waited for the engine lock of the first one would miss it.
const PROMPT: Duration = Duration::from_secs(15);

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
        let reply = tokio::time::timeout(PROMPT, rx)
            .await
            .unwrap_or_else(|_| panic!("{method}: no reply in {} s", PROMPT.as_secs()))
            .unwrap();
        if let Some(error) = reply.get("error") {
            panic!("{method} failed: {error}");
        }
        reply["result"].clone()
    }
}

/// The app: answers every port call with `null`, except the first call of `scope`, which it answers only after the
/// request `reenter` (method, params) got its reply.
struct App {
    scope: &'static str,
    reenter: (&'static str, Value),
    /// The port calls in order (`scope name`), and the reply of the re-entering request.
    seen: Mutex<Vec<String>>,
    nested: Mutex<Option<Value>>,
    done: AtomicU64,
}

struct Wire {
    client: Client,
    stop: CancellationToken,
}

async fn start(app: Arc<App>) -> Wire {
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
    {
        let client = client.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(client_read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let message: Value = serde_json::from_str(&line).unwrap();
                match message.get("event").and_then(Value::as_str) {
                    Some("runtime:host.call") => {
                        let call = message["payload"].clone();
                        let (client, app) = (client.clone(), Arc::clone(&app));
                        // Each port call is answered on its own task, as the app's async handlers run.
                        tokio::spawn(async move {
                            let scope = call["scope"].as_str().unwrap_or("").to_string();
                            app.seen.lock().unwrap().push(format!("{scope} {}", call["name"].as_str().unwrap_or("")));
                            if scope == app.scope && app.done.fetch_add(1, Ordering::SeqCst) == 0 {
                                let (method, params) = app.reenter.clone();
                                let nested = client.request(method, params).await;
                                *app.nested.lock().unwrap() = Some(nested);
                            }
                            client.request("runtime:host.reply", json!({ "id": call["id"], "result": null })).await;
                        });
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
    Wire { client, stop }
}

fn app(scope: &'static str, method: &'static str, params: Value) -> Arc<App> {
    Arc::new(App {
        scope,
        reenter: (method, params),
        seen: Mutex::default(),
        nested: Mutex::default(),
        done: AtomicU64::new(0),
    })
}

/// Runs `first`; the app re-enters while it answers the first port call of `app.scope`. Both finish promptly.
async fn reenters(app: Arc<App>, setup: &[(&str, Value)], first: (&str, Value)) -> (Value, Value) {
    let wire = start(Arc::clone(&app)).await;
    for (method, params) in setup {
        let reply = wire.client.request(method, params.clone()).await;
        assert_eq!(reply["status"], json!("ok"), "{method}: {reply}");
    }
    let started = Instant::now();
    let reply = wire.client.request(first.0, first.1).await;
    assert!(started.elapsed() < PROMPT, "{} took {:?}", first.0, started.elapsed());
    let nested = app.nested.lock().unwrap().clone();
    let seen = app.seen.lock().unwrap().clone();
    wire.stop.cancel();
    let nested = nested.unwrap_or_else(|| panic!("the app never re-entered; port calls: {seen:?}"));
    (reply, nested)
}

/// A thread-lifecycle request waits for the app (`thread/start` and the like); the app's answer needs the drain
/// scheduler first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drain_request_of_the_app_runs_while_a_thread_request_waits_for_the_app() {
    let app = app("threads", "runtime:drain.holdsSessionSettings", json!({ "agentId": "a1" }));
    let (reply, nested) = reenters(
        app,
        &[("runtime:threads.init", json!({ "userDataPath": "/obc-user" }))],
        ("runtime:threads.refreshAgentRuntime", json!({ "agentId": "a1", "ctx": "t1" })),
    )
    .await;
    assert_eq!((&nested["status"], &nested["result"]), (&json!("ok"), &json!(false)), "{nested}");
    // `store.get` answered null: the agent is gone, as in TS.
    assert_eq!(reply["status"], json!("failed"), "{reply}");
}

/// The app answers a `threads.*` port of a drain request (no `nativeThreads`) with the thread lifecycle of the sidecar.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_thread_lifecycle_answers_while_a_drain_request_waits_for_the_app() {
    let app = app("drain", "runtime:threads.runtimeRefreshPending", json!({ "agentId": "a1" }));
    let (reply, nested) = reenters(
        app,
        &[("runtime:drain.init", json!({})), ("runtime:threads.init", json!({ "userDataPath": "/obc-user" }))],
        ("runtime:drain.mayDrain", json!({ "agentId": "a1", "ctx": "d1" })),
    )
    .await;
    assert_eq!(nested, json!({ "status": "ok", "result": false }), "{nested}");
    assert!(reply.get("status").is_some(), "{reply}");
}

/// With `nativeThreads`, the drain request holds the thread lifecycle only during its own `threads.*` calls, so the
/// app can use the thread lifecycle while it answers another port of the drain request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_threads_leave_the_thread_lifecycle_free_between_calls() {
    let app = app("drain", "runtime:threads.runtimeRefreshPending", json!({ "agentId": "a1" }));
    let (reply, nested) = reenters(
        app,
        &[
            ("runtime:drain.init", json!({ "nativeThreads": true })),
            ("runtime:threads.init", json!({ "userDataPath": "/obc-user" })),
        ],
        ("runtime:drain.mayDrain", json!({ "agentId": "a1", "ctx": "d2" })),
    )
    .await;
    assert_eq!(nested, json!({ "status": "ok", "result": false }), "{nested}");
    assert!(reply.get("status").is_some(), "{reply}");
}
