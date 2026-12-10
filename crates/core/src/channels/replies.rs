//! `replies` (`IPC_ENDPOINTS.replies`), owner PREFS. Electron: `src/main/ipc/reply-handlers.ts`. The handlers and
//! stores are in `crate::prefs`.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group};
use codebot_bridge::server::Registry;

pub const GROUP: Group = Group {
    name: "replies",
    requests: &[
        "replies:get-rule",
        "replies:set-rule",
        "replies:get-working-style",
        "replies:set-working-style",
        "replies:read-turn-steps",
    ],
    remote: &[],
    events: &[],
    register,
};

fn register(registry: &mut Registry, context: &Context) {
    if let Some(prefs) = &context.core.prefs {
        crate::prefs::register(registry, prefs, GROUP.requests);
    }
}
