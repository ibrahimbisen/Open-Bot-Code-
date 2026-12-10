//! `agentImport` (`IPC_ENDPOINTS.agentImport`), owner CATALOG. Electron: `src/main/ipc/agent-import-handlers.ts`.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group};
use codebot_bridge::server::Registry;

pub const GROUP: Group = Group { name: "agentImport", requests: &[], remote: &[], events: &[], register };

fn register(_registry: &mut Registry, _context: &Context) {}
