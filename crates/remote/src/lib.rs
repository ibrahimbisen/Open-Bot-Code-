//! codebot-remote: plan section S10. Computer Use client (cua-driver daemon) and the Sunshine/Moonlight
//! remote desktop launcher. UI stays in TypeScript: permission prompts are plain data (`permissions`).
//!
//! Added later (WS-B, 2026-12-10): adaptive stream quality, `stream_watch` (`src/main/remote-desktop-stream-watch.ts`, the viewer script; the remote
//! screen gateway that serves it is not ported yet: `codebot_host::ports::IdleRemoteScreen`).
//!
//! Not ported on purpose (new uncommitted TS features, not in this branch; add behind the same host once they are reviewed and committed):
//! - clipboard both ways: `src/main/remote-desktop-copy.ts`
//! - file transfer: `src/main/remote-desktop-files.ts`
//! - viewer permissions / power: `src/main/remote-desktop-power.ts`, gateway `viewerPermits`
//!
//! The host pushes `remote` events and takes new methods by name, so these can be added without changing callers.

pub mod api;
pub mod compact;
pub mod cua;
pub mod daemon;
pub mod highlight;
pub mod host;
pub mod http;
pub mod jsjson;
pub mod lock;
pub mod mcp;
pub mod permissions;
pub mod process;
pub mod short_path;
pub mod structured_text;
pub mod stream_watch;
pub mod supervisor;
pub mod tap;
pub mod sunshine;
