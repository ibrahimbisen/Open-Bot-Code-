//! Signal sessions and sender keys: a Rust port of CodeBot's clean-room TypeScript module
//! (`packages/whatsapp/src/signal/`, written from `packages/whatsapp/docs/signal-protocol-notes.md`).
//! This port was written from that TypeScript only; it reads no libsignal-derived code.
//! Records serialize to the same bytes as the TypeScript, so a device store works with both.
pub mod address;
pub mod group_cipher;
pub mod kdf;
pub mod messages;
pub mod protobuf;
pub mod sender_key_record;
pub mod session_builder;
pub mod session_cipher;
pub mod session_record;

use crate::crypto::CryptoError;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignalError {
    /// `MessageCounterError`.
    #[error("Key used already or never filled")]
    MessageCounter,
    /// `NoSessionError`.
    #[error("No session record for {0}")]
    NoSession(String),
    /// `InvalidSignedPreKeyError`.
    #[error("Invalid signature on the signed prekey of the bundle")]
    InvalidSignedPreKey,
    #[error("Bad MAC")]
    BadMac,
    #[error("{0}")]
    Protobuf(String),
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}

impl SignalError {
    pub fn invalid(text: impl Into<String>) -> Self {
        SignalError::Invalid(text.into())
    }
}
