//! The thread lifecycle channels: `agent:tasks:*`, `agent:clear-context`, `agent:delete-history`, `agent:compact-context`.
//!
//! Owner: REV-THREADS. Each channel is added to [`METHODS`] when its handler is registered here (the Tauri shell passes
//! only these names to the core).
use crate::host::AgentHost;
use codebot_bridge::server::Registry;
use std::sync::Arc;

pub const METHODS: &[&str] = &[];

pub fn register(_registry: &mut Registry, _host: &Arc<AgentHost>) {}
