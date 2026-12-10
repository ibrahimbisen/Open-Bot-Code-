//! `services-probe`: serves the `services:*` methods over stdin and stdout, one JSON object per line.
//! Request: `{"id": 1, "method": "services:models.hostScan", "params": {...}}`.
//! Reply: `{"id": 1, "result": ...}` or `{"id": 1, "error": {"code": -32000, "message": "..."}}`.
//! Event: `{"event": "services:bw.changed", "payload": {...}}` (the Bitwarden host, `bw_host`).
//! Used by `src/main/rust-bridge/services.ts` until the methods are registered in `codebot-core`.
//!
//! The `services:bw.host.*` methods run on threads of their own, like the core runs each call: a `disconnect` must
//! be able to stop a CLI run of another call. The other methods run one after the other.
//!
//! The secret cipher (`secret_cipher`) never reads a real Keychain item or keyring here: its keys come from the
//! test password in `CODEBOT_SAFE_STORAGE_TEST_PASSWORD`, and without it there is no key at all (calls that need one
//! fail with `NOT_RUN`). `CODEBOT_BW_IDLE_MS` shortens the idle time of the Bitwarden host for tests.
use codebot_services::bw_host::{self, Emitter, HostParts};
use codebot_services::secret_cipher::{KeySource, set_key_source};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn write_line(out: &Mutex<std::io::Stdout>, value: &Value) -> bool {
    let mut out = out.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    writeln!(out, "{value}").and_then(|()| out.flush()).is_ok()
}

fn reply(id: Value, result: Result<Value, codebot_services::ServiceError>) -> Value {
    match result {
        Ok(result) => json!({ "id": id, "result": result }),
        Err(error) => json!({ "id": id, "error": { "code": error.code, "message": error.message } }),
    }
}

fn main() {
    set_key_source(KeySource::Test(std::env::var("CODEBOT_SAFE_STORAGE_TEST_PASSWORD").ok()));
    if let Some(ms) = std::env::var("CODEBOT_BW_IDLE_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        bw_host::set_parts(HostParts { idle: Duration::from_millis(ms), ..HostParts::system() });
    }
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let events = out.clone();
    let emit: Emitter = Arc::new(move |event: &str, payload: Value| {
        write_line(&events, &json!({ "event": event, "payload": payload }));
    });
    let mut running = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let request = match serde_json::from_str::<Value>(&line) {
            Ok(request) => request,
            Err(error) => {
                if !write_line(&out, &json!({ "id": Value::Null, "error": { "code": -32700, "message": error.to_string() } })) {
                    break;
                }
                continue;
            }
        };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str).unwrap_or_default().to_owned();
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        if method.starts_with("services:bw.host.") {
            let (out, emit) = (out.clone(), emit.clone());
            running.retain(|worker: &std::thread::JoinHandle<()>| !worker.is_finished());
            running.push(std::thread::spawn(move || {
                write_line(&out, &reply(id, bw_host::call(&method, &params, &emit)));
            }));
            continue;
        }
        if !write_line(&out, &reply(id, codebot_services::dispatch::call(&method, &params))) {
            break;
        }
    }
    for worker in running {
        let _ = worker.join();
    }
}
