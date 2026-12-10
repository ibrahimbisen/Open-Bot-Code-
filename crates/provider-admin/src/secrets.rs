//! The secrets of this crate's log and status texts (`registerSecretValue` / `redactText` of `@codebot/logging`):
//! the keys that the credential store reads or saves are removed from the texts that it shows or logs. They go to
//! the registry of the process (`codebot_runtime::redaction`), as in Electron, so the shell's logs and browser texts
//! hide them too.

/// `registerSecretValue(value)`.
pub fn register(value: &str) {
    codebot_runtime::redaction::register_secret_value(value, false);
}

/// `redactText(text)` with the secrets of the process.
pub fn redact(text: &str) -> String {
    codebot_runtime::redaction::redact_text(text)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_registered_key_is_hidden_by_the_process_registry() {
        let key = "sk-prov-admin-rp017-0123456789abcdef";
        super::register(key);
        let text = format!("failed with {key}");
        assert!(!codebot_runtime::redaction::redact_text(&text).contains(key));
        assert!(!super::redact(&text).contains(key));
    }
}
