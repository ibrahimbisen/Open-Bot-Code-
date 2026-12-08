//! `services-probe`: serves the `services:*` methods over stdin and stdout, one JSON object per line.
//! Request: `{"id": 1, "method": "services:models.hostScan", "params": {...}}`.
//! Reply: `{"id": 1, "result": ...}` or `{"id": 1, "error": {"code": -32000, "message": "..."}}`.
//! Used by `src/main/rust-bridge/services.ts` until the methods are registered in `codebot-core`.
use serde_json::{Value, json};
use std::io::{BufRead, Write};

fn main() {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(request) => {
                let id = request.get("id").cloned().unwrap_or(Value::Null);
                let method = request.get("method").and_then(Value::as_str).unwrap_or_default();
                match codebot_services::dispatch::call(method, request.get("params").unwrap_or(&Value::Null)) {
                    Ok(result) => json!({ "id": id, "result": result }),
                    Err(error) => json!({ "id": id, "error": { "code": error.code, "message": error.message } }),
                }
            }
            Err(error) => json!({ "id": Value::Null, "error": { "code": -32700, "message": error.to_string() } }),
        };
        if writeln!(stdout, "{reply}").and_then(|()| stdout.flush()).is_err() {
            break;
        }
    }
}
