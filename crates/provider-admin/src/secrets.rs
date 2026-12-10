//! The secrets of this crate's log and status texts (`registerSecretValue` / `redactText` of `@codebot/logging`):
//! the keys that the credential store reads or saves are removed from the texts that it shows or logs.
use codebot_runtime::redaction::Redactor;
use std::sync::{LazyLock, Mutex, PoisonError};

static REDACTOR: LazyLock<Mutex<Redactor>> = LazyLock::new(|| Mutex::new(Redactor::new()));

/// `registerSecretValue(value)`.
pub fn register(value: &str) {
    REDACTOR.lock().unwrap_or_else(PoisonError::into_inner).register_secret_value(value, false);
}

/// `redactText(text)` with the secrets registered so far.
pub fn redact(text: &str) -> String {
    REDACTOR.lock().unwrap_or_else(PoisonError::into_inner).redact_text(text)
}
