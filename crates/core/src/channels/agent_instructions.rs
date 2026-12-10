//! `agentInstructions` (`IPC_ENDPOINTS.agentInstructions`), owner PREFS. Electron: `src/main/ipc/agent-instructions-handlers.ts`.
//! The handlers are in `crate::prefs`.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group};
use codebot_bridge::server::Registry;

pub const GROUP: Group = Group {
    name: "agentInstructions",
    requests: &["agent:instructions:read", "agent:instructions:save", "agent:instructions:reveal"],
    remote: &[],
    events: &[],
    register,
};

fn register(registry: &mut Registry, context: &Context) {
    if let Some(prefs) = &context.core.prefs {
        crate::prefs::register(registry, prefs, GROUP.requests);
    }
}
