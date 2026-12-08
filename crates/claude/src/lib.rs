//! codebot-claude: drives the `claude` CLI over stream-json with the control protocol (no Node SDK).
//! See docs/rust-migration/claude-control-protocol.md.
pub mod client;
pub mod mcp;
pub mod normalize;
pub mod protocol;
pub mod replay;
pub mod scenarios;
pub mod sessions;
pub mod trace;

pub use client::{
    CanUseToolRequest, ClaudeSession, Event, Handler, HookRegistration, LaunchOptions, PermissionDecision,
};
pub use protocol::{Inbound, ProtocolError};
