//! Registration in the core's endpoint registry (`codebot-core` sidecar and the Tauri shell's in-process core).
//!
//! ```ignore
//! let velm = codebot_velm_host::rpc::register(&mut registry);   // in Services::register_with
//! velm.shutdown().await;                                        // in the shutdown path
//! ```
//!
//! Errors: `VELM_INVALID_PARAMS` becomes JSON-RPC `INVALID_PARAMS`, every other problem `INTERNAL`; the problem code is
//! in `data.reason` (and velmd's HTTP status in `data.status`), like the `os:` methods.
//!
//! Events go to the event sink of the client that called a `velm:*` method last (the sidecar has one client), like
//! `os:launcher` and `messaging:conn`.
use std::sync::{Arc, Mutex};

use codebot_bridge::protocol::{RpcError, code};
use codebot_bridge::server::{EventSink, Registry};
use serde_json::json;
use tokio::sync::mpsc;

use crate::error::{Code, Problem};
use crate::host::{HostEvent, METHODS, VelmHost};
use crate::settings::Settings;

/// Registers every `velm:*` method with settings from the environment. Must be called inside a tokio runtime.
pub fn register(registry: &mut Registry) -> Arc<VelmHost> {
    register_with(registry, Settings::from_env())
}

pub fn register_with(registry: &mut Registry, settings: Settings) -> Arc<VelmHost> {
    let (events_tx, mut events_rx) = mpsc::channel::<HostEvent>(64);
    let host = VelmHost::new(settings, events_tx);
    let sink: Arc<Mutex<Option<EventSink>>> = Arc::default();
    let forward = Arc::clone(&sink);
    // Ends when the host (the only sender) is dropped.
    tokio::spawn(async move {
        while let Some(event) = events_rx.recv().await {
            let target = forward.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(target) = target {
                target.emit(event.name, event.payload).await;
            }
        }
    });
    for method in METHODS {
        let host = Arc::clone(&host);
        let sink = Arc::clone(&sink);
        registry.register(method, move |call| {
            let host = Arc::clone(&host);
            let sink = Arc::clone(&sink);
            async move {
                *sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(call.events.clone());
                host.call(&call.method, call.params).await.map_err(rpc_error)
            }
        });
    }
    host
}

/// A problem as a JSON-RPC error.
pub fn rpc_error(problem: Problem) -> RpcError {
    let number = if problem.code == Code::VelmInvalidParams {
        code::INVALID_PARAMS
    } else {
        code::INTERNAL
    };
    let mut error = RpcError::new(number, problem.message);
    error.data = Some(match problem.status {
        Some(status) => json!({ "reason": problem.code, "status": status }),
        None => json!({ "reason": problem.code }),
    });
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problems_become_rpc_errors_with_their_code() {
        let error = rpc_error(Problem::new(Code::VelmInvalidParams, "bad id"));
        assert_eq!((error.code, error.message.as_str()), (code::INVALID_PARAMS, "bad id"));
        assert_eq!(error.data, Some(json!({ "reason": "VELM_INVALID_PARAMS" })));
        let error = rpc_error(Problem::http(500, "boom"));
        assert_eq!(error.code, code::INTERNAL);
        assert_eq!(error.data, Some(json!({ "reason": "VELMD_HTTP", "status": 500 })));
    }
}
