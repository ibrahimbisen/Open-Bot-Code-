//! The thin adapter to the services that other streams own (manager, 2026-12-10): the agent service (its event
//! channel), the remote servers and the app's secret cipher. Until CORE3's shared service registry has their traits,
//! each call here answers as the app does while that service is not ready, and the handlers of this crate call only
//! this adapter, so the switch to the registry changes this file alone.
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use codebot_bridge::server::EventSink;
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// `LOCAL_SERVER_ID`.
pub const LOCAL_SERVER_ID: &str = "local";
/// The channel of `IPC_ENDPOINTS.agent.scopedEvent`.
pub const AGENT_EVENT: &str = "agent:event";

#[derive(Default)]
pub struct Services {
    sink: Arc<Mutex<Option<EventSink>>>,
    queue: OnceLock<mpsc::UnboundedSender<(String, Value)>>,
}

impl Services {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Keeps the event sink of the newest call (the core has one client: the shell) and starts the forwarder that
    /// sends the events in order. Runs inside the runtime.
    pub fn remember(&self, sink: &EventSink) {
        *self.sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(sink.clone());
        self.queue.get_or_init(|| {
            let (sender, mut events) = mpsc::unbounded_channel::<(String, Value)>();
            let target = Arc::clone(&self.sink);
            tokio::spawn(async move {
                while let Some((event, payload)) = events.recv().await {
                    let sink = target.lock().unwrap_or_else(PoisonError::into_inner).clone();
                    if let Some(sink) = sink {
                        sink.emit(event, payload).await;
                    }
                }
            });
            sender
        });
    }

    /// `AgentService.#emit(event)` for the local server: the renderer gets `agent:event` with
    /// `{ serverId: "local", event }` (`forwardAgentEvent` in renderer-forwarders.ts). Before the first call there is
    /// no window to send to, and the event is dropped, as Electron drops it without a main window.
    pub fn agent_event(&self, event: Value) {
        if let Some(queue) = self.queue.get() {
            let _ = queue.send((AGENT_EVENT.to_owned(), json!({ "serverId": LOCAL_SERVER_ID, "event": event })));
        }
    }

    /// `RemoteServerManager.supportsCapability(serverId, capability)`: the app has no remote server connection yet,
    /// so no server has a capability.
    pub fn remote_supports(&self, _server_id: &str, _capability: &str) -> bool {
        false
    }
}
