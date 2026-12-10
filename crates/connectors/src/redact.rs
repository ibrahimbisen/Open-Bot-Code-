use codebot_runtime::redaction;

pub fn register_secret(value: &str) {
    redaction::register_secret_value(value, false);
}

pub fn register_short_secret(value: &str) {
    redaction::register_secret_value(value, true);
}

pub fn redact_text(text: &str) -> String {
    redaction::redact_text(text)
}
