//! The headless local server child of the Rust app: the port of `src/main/local-server-child.ts` and of the parts of
//! the Electron main process that run in a child (`index.ts`, `application-services.ts`).
//!
//! The desktop app starts its own executable as each server on this computer (`LocalServers`): with
//! `CODEBOT_LOCAL_SERVER_CHILD=1`, the agent root, server name, owner secret and runtime root in the environment and
//! `--user-data-dir=<folder>`. The child runs the app's services on that folder without a window, starts the Team API
//! on a loopback port and talks with the desktop app in lines ([`protocol`]): READY when it listens, WORKING when its
//! working agents change, and the members and marketplace requests, which the desktop app answers with its account.
//!
//! Why the Tauri binary and no sidecar: one executable to sign, notarize and update, always the same version as the
//! desktop app that starts it (as Electron, which starts itself); a sidecar would link every service a second time.
//! The child never builds Tauri ([`headless`]), so it needs no display and shows no Dock icon.
pub mod child;
pub mod control;
mod deferred;
pub mod headless;
pub mod lines;
pub mod marketplace;
pub mod members;
pub mod protocol;
pub mod timezone;
pub mod working;

pub use headless::{Child, take_child};
