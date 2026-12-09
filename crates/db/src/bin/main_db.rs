//! `codebot-main-db`: the `db:*` endpoints over a line protocol, for the TypeScript side that must call the database
//! synchronously (a worker thread blocks the caller with `Atomics.wait`; see `src/main/rust-bridge/db-sync.ts`).
//!
//! In: `{"id":1,"method":"db:memory.list","params":{...},"caseLocale":"tr"}` per line (`caseLocale`, optional: the
//! lowercasing rules of the caller's `toLocaleLowerCase()`, see `codebot_db::case`). Out: first `{"ready":true}`, then
//! per request `{"id":1,"ok":<value>}` or `{"id":1,"error":{"code":-32603,"message":"...","reason":"conflict"}}`; a
//! SQLite failure also carries `"errcode"` (the extended result code, as `node:sqlite` errors do).
//! Environment: `CODEBOT_USER_DATA` (folder of codebot.db) and the `CODEBOT_RUST_DB_*` switches. Requests are handled
//! strictly one at a time. Every request line gets exactly one reply, also one that is not JSON (with its id when one
//! can be found), so the caller never waits for nothing.
use codebot_db::case::{CaseLocale, with_case_locale};
use codebot_db::endpoints::{INVALID_PARAMS, MainDb};
use codebot_db::line_json::{line_text, parse_request};
use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};

fn main() {
    let db = MainDb::from_env();
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", json!({ "ready": true }));
    let _ = out.flush();
    let mut input = std::io::stdin().lock();
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match input.read_until(b'\n', &mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = line_text(&buffer);
        if line.trim().is_empty() {
            continue;
        }
        let reply = match parse_request(&line) {
            Ok(request) => {
                let id = request.get("id").cloned().unwrap_or(Value::Null);
                let method = request.get("method").and_then(Value::as_str).unwrap_or("");
                let params = request.get("params").cloned().unwrap_or(Value::Null);
                let locale = request.get("caseLocale").and_then(Value::as_str).map(CaseLocale::from_tag);
                match with_case_locale(locale, || db.call(method, &params)) {
                    Ok(value) => json!({ "id": id, "ok": value }),
                    Err(error) => {
                        let mut body = Map::new();
                        body.insert("code".into(), json!(error.code));
                        body.insert("message".into(), json!(error.message));
                        body.insert("reason".into(), json!(error.reason));
                        if let Some(code) = error.sqlite_code {
                            body.insert("errcode".into(), json!(code));
                        }
                        json!({ "id": id, "error": body })
                    }
                }
            }
            Err((id, message)) => json!({ "id": id, "error": { "code": INVALID_PARAMS, "message": message, "reason": null } }),
        };
        if writeln!(out, "{reply}").is_err() || out.flush().is_err() {
            break;
        }
    }
}
