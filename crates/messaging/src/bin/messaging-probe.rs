//! `messaging-probe`: serves the stateful `messaging:*` methods of [`MessagingHost`] over stdin and stdout, one JSON
//! object per line, as the `codebot-core` connection does. Request: `{"id": 1, "method": "messaging:service.open",
//! "params": {...}}`. Reply: `{"id": 1, "result": ...}` or `{"id": 1, "error": {"code", "message", "data"}}`. The
//! host's events: `{"event": "messaging:service", "payload": {...}}`.
//!
//! For tests only (vitest runs the Rust relay ingress under the TypeScript app with it, against a local mock of the
//! signal service: `src/main/rust-bridge/messaging-one-socket.test.ts`). Each request runs on its own task, as the
//! core runs them. Direct-mode tokens stay in memory (`MemoryVault`) and there is no messaging history. Not shipped.
use codebot_messaging::direct::vault::MemoryVault;
use codebot_messaging::host::MessagingHost;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

fn write_line(out: &Mutex<std::io::Stdout>, value: &Value) {
    let mut out = out
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = writeln!(out, "{value}").and_then(|()| out.flush());
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let (events, mut sent) = mpsc::channel(1024);
    let host = Arc::new(MessagingHost::new(
        events,
        Arc::new(MemoryVault::default()),
        None,
    ));
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let writer = Arc::clone(&out);
    tokio::spawn(async move {
        while let Some(event) = sent.recv().await {
            write_line(
                &writer,
                &json!({ "event": event.name, "payload": event.payload }),
            );
        }
    });
    // stdin is read on a thread of its own: a blocking read must not hold a runtime worker.
    let (lines, mut requests) = mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    while let Some(line) = requests.recv().await {
        if line.trim().is_empty() {
            continue;
        }
        let request = match serde_json::from_str::<Value>(&line) {
            Ok(request) => request,
            Err(error) => {
                write_line(
                    &out,
                    &json!({ "id": null, "error": { "code": -32700, "message": error.to_string() } }),
                );
                continue;
            }
        };
        let (host, out) = (Arc::clone(&host), Arc::clone(&out));
        tokio::spawn(async move {
            let id = request.get("id").cloned().unwrap_or(Value::Null);
            let method = request
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let params = request.get("params").cloned().unwrap_or(Value::Null);
            let reply = match host.call(&method, params).await {
                Ok(result) => json!({ "id": id, "result": result }),
                Err(error) => {
                    json!({ "id": id, "error": { "code": error.code, "message": error.message, "data": error.data } })
                }
            };
            write_line(&out, &reply);
        });
    }
}
