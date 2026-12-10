//! `hostAdmin` (`IPC_ENDPOINTS.hostAdmin`), owner HOSTADMIN. Electron: `src/main/ipc/host-admin-handlers.ts`.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group};
use codebot_bridge::server::Registry;

pub const GROUP: Group = Group { name: "hostAdmin", requests: &[], remote: &[], events: &[], register };

fn register(_registry: &mut Registry, _context: &Context) {}
