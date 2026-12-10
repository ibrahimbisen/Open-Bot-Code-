//! `agentAdmin` (`IPC_ENDPOINTS.agentAdmin`), owner PREFS. Electron: `src/main/ipc/agent-admin-handlers.ts`.
//! The handlers and stores are in `crate::prefs`.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group};
use codebot_bridge::server::Registry;

pub const GROUP: Group = Group {
    name: "agentAdmin",
    requests: &[
        "agent:admin:get-host-settings",
        "agent:admin:update-host-settings",
        "agent:admin:get-backup-models",
        "agent:admin:update-backup-models",
        "agent:admin:get-new-chat",
        "agent:admin:update-new-chat",
        "agent:admin:get-plan-card",
        "agent:admin:update-plan-card",
        "agent:admin:get-builtin-memory",
        "agent:admin:update-builtin-memory",
        "agent:admin:get-fast-mode",
        "agent:admin:update-fast-mode",
        "agent:admin:get-agent-defaults",
        "agent:admin:update-agent-defaults",
        "agent:admin:set-agent-default-choice",
        "agent:admin:get-browser-computer-sharing",
        "agent:admin:set-browser-computer-sharing",
        "agent:admin:get-settings",
        "agent:admin:update-settings",
    ],
    remote: &[],
    // The approval listener of src/main/index.ts (`app:approval-automation`) after `update-settings` changed a grant.
    events: &["app:approval-automation"],
    register,
};

fn register(registry: &mut Registry, context: &Context) {
    if let Some(prefs) = &context.core.prefs {
        crate::prefs::register(registry, prefs, GROUP.requests);
    }
}
