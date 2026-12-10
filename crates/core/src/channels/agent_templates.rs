//! `agentTemplates` (`IPC_ENDPOINTS.agentTemplates`), owner CATALOG-B. Electron:
//! `src/main/ipc/agent-template-handlers.ts`. The template service is `codebot_app_catalog::templates`. The event
//! `agent-templates:open-link` is the shell's (the deep link of a template); `take-pending-link` reads the shell's
//! pending link (`ShellEffects::take_pending_deep_link`).
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group};
use codebot_bridge::server::Registry;

pub const GROUP: Group = Group {
    name: "agentTemplates",
    requests: &[
        "agent-templates:preview",
        "agent-templates:publish",
        "agent-templates:unpublish",
        "agent-templates:get",
        "agent-templates:install",
        "agent-templates:take-pending-link",
    ],
    remote: &[],
    events: &[],
    register,
};

fn register(registry: &mut Registry, context: &Context) {
    codebot_app_catalog::templates::register(registry, &context.services);
}
