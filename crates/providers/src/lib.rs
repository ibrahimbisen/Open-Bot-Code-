//! codebot-providers: Rust clients for provider CLIs (WP3).
//!
//! - [`rpc`]: newline-delimited JSON-RPC peer over any async reader/writer.
//! - [`process`]: CLI spawn targets (Windows launcher scripts), environment, supervision, tree kill.
//! - [`codex`]: client for `codex app-server`.
//! - [`pipe`]: raw line pipe to a CLI process (the app keeps the ACP facade).
//! - [`acp`]: Agent Client Protocol client (stdio JSON-RPC).
//! - [`releases`]: runtime release digest verification and the version blocklist.

pub mod acp;
pub mod codex;
pub mod models;
pub mod pipe;
pub mod process;
pub mod releases;
pub mod rpc;
