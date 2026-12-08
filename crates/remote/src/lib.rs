//! codebot-remote: plan section S10. Computer Use client (cua-driver daemon) and the Sunshine/Moonlight
//! remote desktop launcher. UI stays in TypeScript: permission prompts are plain data (`permissions`).
//!
//! TODO (new uncommitted TS features, not ported; add behind the same host once they are reviewed and committed):
//! - adaptive stream quality: `src/main/remote-desktop-stream-watch.ts`
//! - clipboard both ways: `src/main/remote-desktop-copy.ts`
//! - file transfer: `src/main/remote-desktop-files.ts`
//! - viewer permissions / power: `src/main/remote-desktop-power.ts`, gateway `viewerPermits`
//!
//! The host pushes `remote` events and takes new methods by name, so these can be added without changing callers.

pub mod cua;
pub mod daemon;
pub mod host;
pub mod lock;
pub mod permissions;
pub mod process;
pub mod sunshine;
