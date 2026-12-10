//! `slashCommands` (`IPC_ENDPOINTS.slashCommands`), owner CLIENT. Electron: `src/main/ipc/slash-command-handlers.ts`.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group};
use codebot_bridge::server::Registry;

pub const GROUP: Group = Group { name: "slashCommands", requests: &[], remote: &[], events: &[], register };

fn register(_registry: &mut Registry, _context: &Context) {}
