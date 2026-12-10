//! `attachmentImports` (`IPC_ENDPOINTS.attachmentImports`), owner REV-BD. Electron: `src/main/ipc/attachment-handlers.ts`.
//! The checks and the uploads are in `crate::agent_groups::attachments`. The event `agent:attachment-import-progress`
//! is not ported yet.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::agent_attachments::register_attachments;
use super::{Context, Group};
use codebot_bridge::server::Registry;

const REQUESTS: &[&str] = &["agent:import-attachments"];

pub const GROUP: Group = Group { name: "attachmentImports", requests: REQUESTS, remote: REQUESTS, events: &[], register };

fn register(registry: &mut Registry, context: &Context) {
    register_attachments(registry, context, GROUP.requests);
}
