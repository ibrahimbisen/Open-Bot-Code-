//! codebot-bridge: the stdio JSON-RPC server behind the `codebot-core` sidecar.
//!
//! Modules:
//! - `protocol`: message types and error codes.
//! - `framing`: newline-delimited frames with a size limit.
//! - `runtime`: the tokio runtime pattern (see `docs/rust-migration/runtime-pattern.md`).
//! - `server`: request routing, cancellation, backpressure, shutdown.
//! - `sidecar`: the process main loop shared by the `codebot-core` binary (crate `codebot-core`).
//! - `handlers`: built-in `ping`, `echo` and debug endpoints.
//! - `stub` and `conformance`: fixture replay (see `tests/conformance`).
pub mod conformance;
pub mod framing;
pub mod handlers;
pub mod protocol;
pub mod runtime;
pub mod server;
pub mod sidecar;
pub mod stub;
