//! The channels of the agents: `ChannelService` (`src/backend/channel-service.ts`) over the channel store
//! (`channel-store.ts`), and the channels `agent:channels:*` (10).
//!
//! Owner: AGENT-TASKS. Each channel is added to [`METHODS`] when its handler is registered here (the Tauri shell passes
//! only these names to the core).
use crate::host::AgentHost;
use codebot_bridge::server::Registry;
use std::sync::Arc;

pub const METHODS: &[&str] = &[];

pub fn register(_registry: &mut Registry, _host: &Arc<AgentHost>) {}

/// The state of the channel part of one host (the private fields of `ChannelService`).
#[derive(Default)]
pub struct Channels {}
