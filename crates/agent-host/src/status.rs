//! `agent:get-status`, `agent:get-runtime-snapshot`, `agent:list`, `agent:list-models`, `agent:get-usage`, `agent:get-analytics`, `host:get-analytics`, `agent:list-installed-skills`.
//!
//! Owner: RT-WIRE3. Each channel is added to [`METHODS`] when its handler is registered here (the Tauri shell passes
//! only these names to the core).
use crate::host::AgentHost;
use codebot_bridge::server::Registry;
use std::sync::Arc;

pub const METHODS: &[&str] = &[];

pub fn register(_registry: &mut Registry, _host: &Arc<AgentHost>) {}
