use crate::Connectors;
use crate::error::ConnError;
use codebot_bridge::server::{Call, Registry};
use serde_json::Value;
use std::future::Future;
use std::sync::Arc;

pub const LOCAL_SERVER_ID: &str = "local";
const MAX_IDENTIFIER: usize = 128;

pub const RENDERER_METHODS: &[&str] = &[
    "vault:list",
    "vault:save",
    "vault:delete",
    "vault:reveal",
    "vault:copy",
    "vault:import-csv",
    "vault:reset",
    "vault:codes",
    "vault:host-list",
    "vault:host-save",
    "vault:host-delete",
    "vault:host-reveal",
    "vault:host-copy",
    "vault:host-reset",
    "vault:host-codes",
    "vault:host-import-csv",
];

pub const RENDERER_EVENTS: &[&str] = &["vault:changed"];

pub fn scoped_payload(params: &Value) -> Result<Value, ConnError> {
    if !params.is_object() {
        return Err(ConnError::new("Invalid agent request."));
    }
    let server = match params.get("serverId").and_then(Value::as_str) {
        Some(id) if !codebot_catalog::skills::js_trim(id).is_empty() => id,
        _ => return Err(ConnError::new("serverId is required.")),
    };
    if codebot_services::js_len(server) > MAX_IDENTIFIER {
        return Err(ConnError::new("serverId is too long."));
    }
    if server != LOCAL_SERVER_ID {
        return Err(ConnError::new("Remote server not found."));
    }
    Ok(params.get("payload").cloned().unwrap_or(Value::Null))
}

pub fn string_payload(value: &Value, field: &str, limit: usize) -> Result<String, ConnError> {
    match value.as_str() {
        Some(text) if !codebot_catalog::skills::js_trim(text).is_empty() => {
            if codebot_services::js_len(text) > limit {
                Err(ConnError::new(format!("{field} is too long.")))
            } else {
                Ok(text.to_owned())
            }
        }
        _ => Err(ConnError::new(format!("{field} is required."))),
    }
}

pub fn on<F, Fut>(registry: &mut Registry, connectors: &Arc<Connectors>, method: &str, handler: F)
where
    F: Fn(Arc<Connectors>, Value) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Value, ConnError>> + Send + 'static,
{
    let connectors = Arc::clone(connectors);
    registry.register(method, move |call: Call| {
        connectors.events().remember(&call);
        let pending = handler(Arc::clone(&connectors), call.params);
        async move { pending.await.map_err(|error| error.rpc()) }
    });
}

pub fn on_scoped<F, Fut>(registry: &mut Registry, connectors: &Arc<Connectors>, method: &str, handler: F)
where
    F: Fn(Arc<Connectors>, Value) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Value, ConnError>> + Send + 'static,
{
    let handler = Arc::new(handler);
    on(registry, connectors, method, move |connectors, params| {
        let handler = Arc::clone(&handler);
        async move {
            let payload = scoped_payload(&params)?;
            handler(connectors, payload).await
        }
    });
}

pub fn register(registry: &mut Registry, connectors: &Arc<Connectors>) {
    crate::vault::ipc::register(registry, connectors);
}
