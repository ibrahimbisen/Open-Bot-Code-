//! `backgroundProcesses` (`IPC_ENDPOINTS.backgroundProcesses`), owner RT-WIRE3. Electron: `src/main/ipc/background-process-handlers.ts`.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group};
use codebot_bridge::server::Registry;

pub const GROUP: Group = Group { name: "backgroundProcesses", requests: &[], remote: &[], events: &[], register };

fn register(_registry: &mut Registry, _context: &Context) {}
