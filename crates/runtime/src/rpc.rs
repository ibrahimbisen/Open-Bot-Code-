//! `runtime:*` endpoints for the sidecar. Feature `rpc`.
//!
//! `register(&mut registry, service)` adds every name of `service::METHODS`. The service state lives in the
//! `Arc<RuntimeService>` that the caller keeps (codebot-core), so the plan chains and budgets live as long as the sidecar.
//! Calls are synchronous and short, so they run inline on the request task (no `spawn_blocking`).
use crate::service::{METHOD_NOT_FOUND, METHODS, RuntimeService};
use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::Registry;
use std::sync::Arc;

pub fn register(registry: &mut Registry, service: Arc<RuntimeService>) {
    for method in METHODS {
        let service = service.clone();
        registry.register(method, move |call| {
            let service = service.clone();
            async move {
                service.call(&call.method, &call.params).map_err(|e| {
                    if e.code == METHOD_NOT_FOUND { RpcError::new(e.code, e.message) } else { RpcError::invalid_params(e.message) }
                })
            }
        });
    }
}
