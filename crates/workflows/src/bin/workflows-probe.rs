//! Serves the `workflows:*` methods as JSON lines on stdin/stdout: `{"id":1,"method":"workflows:...","params":{}}`
//! answers `{"id":1,"result":...}` or `{"id":1,"error":{"code":..,"message":".."}}`.
use codebot_workflows::dispatch;
use serde_json::{Value, json};
use std::io::{BufRead, Write};

fn main() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let Ok(request) = serde_json::from_str::<Value>(&line) else { continue };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        // A panic answers this request (as codebot-core does) instead of ending the helper for every later request.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dispatch::call(method, &params)));
        let reply = match outcome {
            Ok(Ok(result)) => json!({"id": id, "result": result}),
            Ok(Err(e)) => json!({"id": id, "error": {"code": e.code, "message": e.message}}),
            Err(_) => json!({"id": id, "error": {"code": -32603, "message": "The endpoint panicked."}}),
        };
        // U+2028 and U+2029 are valid raw in JSON, but line readers such as node:readline end a line at them.
        let text = reply.to_string().replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029");
        if writeln!(out, "{text}").and_then(|()| out.flush()).is_err() {
            break;
        }
    }
}
