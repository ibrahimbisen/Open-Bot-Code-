//! Prompts and approvals: `agent:respond-to-prompt`, `agent:respond-to-approval`, `agent:read-pending-approval`, `agent:list-pending-prompts`, `agent:respond-to-browser-secret`, `agent:respond-to-browser-takeover`.
//!
//! Owner: RT-WIRE3. Each channel is added to [`METHODS`] when its handler is registered here (the Tauri shell passes
//! only these names to the core).
use crate::host::AgentHost;
use codebot_bridge::server::Registry;
use std::sync::Arc;

pub const METHODS: &[&str] = &[];

pub fn register(_registry: &mut Registry, _host: &Arc<AgentHost>) {}
