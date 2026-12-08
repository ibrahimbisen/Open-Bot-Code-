//! codebot-catalog: Rust port of the leaf domain services of the app (plan section 3, row S5, part 2).
//!
//! - `skills`: SKILL.md frontmatter, skill packages (zip), home and workspace skill folders.
//! - `plugins`: plugin catalog loading and matching (`resources/plugin-catalog`).
//! - `agents`: agent template snapshot checks and avatar image sniffing.
//! - `memory`: memory text/site rules and the agent memory store (read and search side, over rusqlite).
//! - `password`: 1Password (`op`) and Proton Pass (`pass-cli`) CLI wrappers and the vault website rules.
//! - `dispatch`: the `catalog:*` request methods used by the bridge and by the conformance fixtures.
pub mod agents;
pub mod dispatch;
pub mod memory;
pub mod password;
pub mod plugins;
pub mod skills;

/// An error with a stable code (JSON-RPC style) and the English text the TypeScript code shows.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogError {
    pub code: i64,
    pub message: String,
}

pub const INVALID_PARAMS: i64 = -32602;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const FAILED: i64 = -32000;

impl CatalogError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(FAILED, message)
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }
}

impl std::fmt::Display for CatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for CatalogError {}

/// JavaScript `String.length`: UTF-16 code units. The TS limits are in these units.
pub fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}
