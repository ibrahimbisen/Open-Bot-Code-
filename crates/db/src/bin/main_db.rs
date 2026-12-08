//! `codebot-main-db`: the `db:*` endpoints over a line protocol, for the TypeScript side that must call the database
//! synchronously (a worker thread blocks the caller with `Atomics.wait`; see `src/main/rust-bridge/db-sync.ts`).
//!
//! In: `{"id":1,"method":"db:memory.list","params":{...}}` per line. Out: first `{"ready":true}`, then per request
//! `{"id":1,"ok":<value>}` or `{"id":1,"error":{"code":-32603,"message":"...","reason":"conflict"}}`.
//! Environment: `CODEBOT_USER_DATA` (folder of codebot.db) and the `CODEBOT_RUST_DB_*` switches. Requests are handled
//! strictly one at a time.
use codebot_db::endpoints::MainDb;
use serde_json::{Value, json};
use std::io::{BufRead, Write};

fn main() {
    let db = MainDb::from_env();
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", json!({ "ready": true }));
    let _ = out.flush();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(request) = serde_json::from_str::<Value>(&line) else { continue };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        let reply = match db.call(method, &params) {
            Ok(value) => json!({ "id": id, "ok": value }),
            Err(error) => json!({ "id": id, "error": { "code": error.code, "message": error.message, "reason": error.reason } }),
        };
        if writeln!(out, "{reply}").is_err() || out.flush().is_err() {
            break;
        }
    }
}
