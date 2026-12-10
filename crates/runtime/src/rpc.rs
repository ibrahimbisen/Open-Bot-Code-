//! `runtime:*` endpoints for the sidecar. Feature `rpc`.
//!
//! `register(&mut registry, service)` adds every name of `service::METHODS` and of
//! `host_ports::engines::ENGINE_METHODS`. The service state lives in the `Arc<RuntimeService>` that the caller keeps
//! (codebot-core), so the plan chains and budgets live as long as the sidecar.
//!
//! - Service calls are synchronous and short, so they run inline on the request task (no `spawn_blocking`).
//! - `runtime:data.*` turns on the data ports of the engines: reads that run on the app database that core passes in
//!   ([`register_with_db`]) instead of going to the TypeScript side.
//! - Engine calls (`runtime:turns.*`, `boot.*`, `threads.*`, `drain.*`) run the ported state machines on a blocking
//!   thread; their ports call back into the TypeScript side over the host link (event `runtime:host.call`, answered
//!   with `runtime:host.reply`). Every `runtime:*` request attaches the link to the connection it came from (the sidecar
//!   has one client), so the first call of the TypeScript side makes the link usable.
//! - `runtime:tools.*` runs the CodeBot tool router for one tool call of the app on its own blocking thread, without an
//!   engine lock (`host_ports::tools`).
use crate::host_ports::data::DataPorts;
use crate::host_ports::engines::{ENGINE_METHODS, EngineError, Engines};
use crate::host_ports::{HostLink, HostSink};
use codebot_db::endpoints::MainDb;
use crate::provider_request::BoxFuture;
use crate::service::{METHOD_NOT_FOUND, METHODS, RuntimeService};
use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::{EventSink, Registry};
use serde_json::Value;
use std::sync::Arc;

/// The bridge's event sink as the host link's sink.
struct BridgeSink(EventSink);

impl HostSink for BridgeSink {
    fn emit(&self, event: &'static str, payload: Value) -> BoxFuture<'static, bool> {
        let sink = self.0.clone();
        Box::pin(async move { sink.emit(event, payload).await })
    }
}

/// What [`register_with_engines`] created.
pub struct Registered {
    pub service: Arc<RuntimeService>,
    pub engines: Arc<Engines>,
}

/// Must be called inside a tokio runtime (the engines start their timer pump).
pub fn register(registry: &mut Registry, service: Arc<RuntimeService>) {
    let _ = register_with_engines(registry, service);
}

/// [`register`] with the app database of the sidecar (core's `MainDb`): the engines answer their data ports from it
/// once the app sends `runtime:data.init` (see [`crate::host_ports::data`]).
pub fn register_with_db(registry: &mut Registry, service: Arc<RuntimeService>, db: Arc<MainDb>) -> Registered {
    register_with_data(registry, service, Arc::new(DataPorts::new(db)))
}

/// [`register`], and give the caller the engines (tests, the Tauri shell).
pub fn register_with_engines(registry: &mut Registry, service: Arc<RuntimeService>) -> Registered {
    register_with_data(registry, service, Arc::new(DataPorts::none()))
}

/// [`register_with_engines`] with the given data ports.
pub fn register_with_data(registry: &mut Registry, service: Arc<RuntimeService>, data: Arc<DataPorts>) -> Registered {
    let link = Arc::new(HostLink::default());
    let engines = Arc::new(Engines::with_data(Arc::clone(&service), Arc::clone(&link), data));
    for method in METHODS {
        let service = service.clone();
        let engines = engines.clone();
        let link = link.clone();
        registry.register(method, move |call| {
            let service = service.clone();
            let engines = engines.clone();
            let link = link.clone();
            async move {
                link.attach(Arc::new(BridgeSink(call.events.clone())));
                let reply = service.call(&call.method, &call.params).map_err(|e| {
                    if e.code == METHOD_NOT_FOUND {
                        RpcError::new(e.code, e.message)
                    } else {
                        RpcError::invalid_params(e.message)
                    }
                })?;
                // Redaction values reach the engines' redactors too, so engine texts are redacted the same way.
                if let Some(name @ ("registerSecretValues" | "registerPublicValues")) =
                    call.method.strip_prefix("runtime:redaction.")
                {
                    engines.register_redaction(name, &call.params);
                }
                Ok(reply)
            }
        });
    }
    for method in ENGINE_METHODS {
        let engines = engines.clone();
        let link = link.clone();
        registry.register(method, move |call| {
            let engines = engines.clone();
            let link = link.clone();
            async move {
                link.attach(Arc::new(BridgeSink(call.events.clone())));
                engines.call(&call.method, call.params).await.map_err(rpc_error)
            }
        });
    }
    Registered { service, engines }
}

fn rpc_error(e: EngineError) -> RpcError {
    RpcError::new(e.code, e.message)
}
