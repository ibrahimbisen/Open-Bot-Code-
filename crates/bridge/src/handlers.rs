//! Built-in endpoints: `ping`, `echo`, and `debug.*` helpers used by tests.
use crate::protocol::{PROTOCOL_VERSION, RpcError};
use crate::server::Registry;
use serde_json::{Value, json};
use std::time::Duration;

pub fn register_builtin(registry: &mut Registry) {
    registry.register("ping", |_call| async {
        Ok(json!({
            "pong": true,
            "version": env!("CARGO_PKG_VERSION"),
            "protocol": PROTOCOL_VERSION,
            "pid": std::process::id(),
        }))
    });
    registry.register("echo", |call| async move { Ok(call.params) });
    // Waits `ms` milliseconds. Ends early with a cancelled error when the client cancels.
    registry.register("debug.sleep", |call| async move {
        let ms = call.params.get("ms").and_then(Value::as_u64).ok_or_else(|| RpcError::invalid_params("ms must be a number"))?;
        tokio::time::sleep(Duration::from_millis(ms)).await;
        Ok(json!({ "slept": ms }))
    });
    // Sends `count` events on `channel`, then answers with the count.
    registry.register("debug.emit", |call| async move {
        let count = call.params.get("count").and_then(Value::as_u64).ok_or_else(|| RpcError::invalid_params("count must be a number"))?;
        let channel = call.params.get("channel").and_then(Value::as_str).unwrap_or("debug:event").to_owned();
        for index in 0..count {
            call.events.emit(channel.clone(), json!({ "index": index })).await;
        }
        Ok(json!({ "emitted": count }))
    });
    registry.register("debug.crash", |_call| async {
        std::process::exit(86);
        #[allow(unreachable_code)]
        Ok(Value::Null)
    });
    registry.register("debug.panic", |_call| async {
        panic!("debug.panic requested");
        #[allow(unreachable_code)]
        Ok(Value::Null)
    });
}
