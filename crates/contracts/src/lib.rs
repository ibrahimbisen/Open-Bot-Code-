//! Rust types for the IPC contracts in `packages/contracts`.
//!
//! `generated.rs` is produced by `bun run gen:rust-contracts`. Do not edit it by hand.
//! `ui_blocks` is a hand port of `ui-blocks.ts` (functions, not only types).
pub mod generated;
pub mod ui_blocks;

pub use generated::*;
