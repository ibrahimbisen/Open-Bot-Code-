//! `codebot-os-host`: reads line-JSON requests on stdin, writes replies and launcher events on stdout.
//! Logs go to stderr. Exits when stdin closes; running children are killed first.

use codebot_os::host::{Host, Request};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    // Only the Electron app starts the host with `--system-key-store`: the `secrets.*` methods then reach the
    // Keychain, Credential Manager or keyring. Tests and tools start it without the argument (review W-11).
    if codebot_os::system_key_store::requested_by(std::env::args().skip(1)) {
        codebot_os::system_key_store::allow_system_key_store();
    }
    let (events_tx, mut events_rx) = mpsc::channel(256);
    let (out_tx, mut out_rx) = mpsc::channel::<String>(256);
    let host = Arc::new(Host::new(events_tx));

    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(line) = out_rx.recv().await {
            if stdout.write_all(line.as_bytes()).await.is_err() || stdout.write_all(b"\n").await.is_err() || stdout.flush().await.is_err() {
                break;
            }
        }
    });
    let forward_out = out_tx.clone();
    let forwarder = tokio::spawn(async move {
        while let Some(event) = events_rx.recv().await {
            let line = json!({ "event": "launcher", "payload": event }).to_string();
            if forward_out.send(line).await.is_err() {
                break;
            }
        }
    });

    let mut requests = JoinSet::new();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        let out = out_tx.clone();
        // `JSON.stringify` writes a lone UTF-16 surrogate (text cut inside an emoji) as an escape that `JSON.parse` reads;
        // it is read as U+FFFD. A line that is still not a request is answered with its id when it shows one (the id is
        // the first key the TS side writes), so the TS call fails now instead of at its time limit.
        let parsed = codebot_line_json::parse_value(line.as_bytes());
        let id = match &parsed {
            Ok(value) => value.get("id").cloned().unwrap_or(serde_json::Value::Null),
            Err(_) => codebot_line_json::leading_id(line.as_bytes()).unwrap_or(serde_json::Value::Null),
        };
        match parsed.and_then(serde_json::from_value::<Request>) {
            Ok(request) => {
                let host = host.clone();
                let id = request.id.clone();
                // Each request in its own task: a panic becomes an INTERNAL reply and the host lives on.
                let handle = tokio::spawn(async move { host.respond(request).await });
                requests.spawn(async move {
                    let reply = match handle.await {
                        Ok(reply) => reply,
                        Err(_) => json!({ "id": id, "ok": false, "error": { "code": "INTERNAL", "message": "handler panicked" } }),
                    };
                    let _ = out.send(reply.to_string()).await;
                });
            }
            Err(error) => {
                let reply = json!({ "id": id, "ok": false, "error": { "code": "INVALID_REQUEST", "message": error.to_string() } });
                let _ = out.send(reply.to_string()).await;
            }
        }
        while requests.try_join_next().is_some() {}
    }

    let _ = tokio::time::timeout(Duration::from_secs(2), async { while requests.join_next().await.is_some() {} }).await;
    requests.abort_all();
    host.launcher().shutdown(Duration::from_secs(5)).await;
    drop(host);
    let _ = tokio::time::timeout(Duration::from_secs(1), forwarder).await;
    drop(out_tx);
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
    std::process::exit(0);
}
