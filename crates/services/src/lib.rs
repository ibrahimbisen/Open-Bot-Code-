//! codebot-services: Rust port of the remaining leaf services (plan section 3, row S5; docs/rust-migration/services-plan.md).
//!
//! - `skill_state`: skill learning preference, managed skill sync and listing, local skill library revisions.
//! - `custom_agents`: custom agent input checks, command forms, the `custom-agents.json` store, save-if-unchanged rules.
//! - `bitwarden`: the `bw` CLI session (argument building, output parsing, error states) over a runner trait.
//! - `model_servers`: local model server (Ollama, LM Studio, vLLM) readings, GPU status, Prometheus text, host scan targets.
//! - `connectors`: GitHub app config, the encrypted connector record stores (GitHub, 1Password, Bitwarden).
//! - `dispatch`: the `services:*` request methods used by `services-probe` and the conformance fixtures.
pub mod bitwarden;
pub mod connectors;
pub mod custom_agents;
pub mod dispatch;
pub mod fsutil;
pub mod model_servers;
pub mod skill_install;
pub mod skill_source;
pub mod skill_state;

/// An error with a stable code (JSON-RPC style) and the English text the TypeScript code shows.
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceError {
    pub code: i64,
    pub message: String,
}

pub const INVALID_PARAMS: i64 = -32602;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const FAILED: i64 = -32000;

impl ServiceError {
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

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ServiceError {}

impl From<std::io::Error> for ServiceError {
    fn from(error: std::io::Error) -> Self {
        Self::failed(error.to_string())
    }
}

/// JavaScript `String.length`: UTF-16 code units. The TS limits are in these units.
pub fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Encrypts and decrypts connector and agent secrets. The app passes Electron `safeStorage` (or its Rust
/// replacement); tests pass a reversible fake. Implementations must never log the plain text.
pub trait Cipher {
    /// False when the OS has no secure storage (secrets cannot be saved).
    fn can_persist(&self) -> bool;
    fn encrypt(&self, plain: &str) -> Result<Vec<u8>, ServiceError>;
    fn decrypt(&self, sealed: &[u8]) -> Result<String, ServiceError>;
}

/// A reversible fake for tests: bytes are the text reversed, prefixed with `enc:`.
pub struct FakeCipher {
    pub persist: bool,
}

impl Cipher for FakeCipher {
    fn can_persist(&self) -> bool {
        self.persist
    }
    fn encrypt(&self, plain: &str) -> Result<Vec<u8>, ServiceError> {
        let mut bytes = plain.as_bytes().to_vec();
        bytes.reverse();
        let mut out = b"enc:".to_vec();
        out.extend(bytes);
        Ok(out)
    }
    fn decrypt(&self, sealed: &[u8]) -> Result<String, ServiceError> {
        let rest = sealed.strip_prefix(b"enc:").ok_or_else(|| ServiceError::failed("Cannot decrypt."))?;
        let mut bytes = rest.to_vec();
        bytes.reverse();
        String::from_utf8(bytes).map_err(|_| ServiceError::failed("Cannot decrypt."))
    }
}
