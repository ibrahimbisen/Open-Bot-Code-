//! The failure texts and causes of `pi-client.ts` (`#failureText`, `piRefusalReason`, `piFailureCause`) and the Pi
//! diagnostics of `agent/provider-diagnostics.ts` it uses (`isContextTooSmallFailure`, `isPiCompactionNoOp`).

use super::diagnostics::js_trim;
use super::texts;
use crate::acp_failure::{classify_failure, http_status_cause, structured_cause};
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

macro_rules! pattern {
    ($text:expr) => {{
        static CELL: OnceLock<Regex> = OnceLock::new();
        CELL.get_or_init(|| Regex::new($text).expect("pattern"))
    }};
}

/// `PI_REFUSAL_REASON_LIMIT` (UTF-16 units).
const PI_REFUSAL_REASON_LIMIT: usize = 120;

/// `isContextTooSmallFailure(message)`.
pub fn is_context_too_small_failure(message: &str) -> bool {
    pattern!(r"(?i)(?-u:\b)cannot be reduced further without losing the latest exchange(?-u:\b)|(?-u:\b)nothing to compact yet(?-u:\b)|(?-u:\b)nothing to compact \(session too small\)|(?-u:\b)greater than the context length(?-u:\b)|(?-u:\b)longer than the context length(?-u:\b)|(?-u:\b)exceeds the available context size(?-u:\b)|(?-u:\b)exceed_context_size_error(?-u:\b)|(?-u:\b)context_length_exceeded(?-u:\b)|(?-u:\b)leaves no room for generation(?-u:\b)")
        .is_match(message)
}

/// `isPiCompactionNoOp(message)`.
pub fn is_pi_compaction_no_op(message: &str) -> bool {
    pattern!(r"(?i)^\s*(?:nothing to compact \(session too small\)|already compacted)\s*$").is_match(message)
}

fn provider_stop() -> &'static Regex {
    pattern!(r"^(?:Provider finish_reason: error(?-u:\b)|Stream ended without finish_reason(?-u:\b)|Provider returned (?:an? )?error(?-u:\b))")
}

/// What `#failureText` decides, before the redaction of a plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailureText {
    /// A fixed text (key provider refusals, the model service refusal).
    Fixed(String),
    /// The chat does not fit the context window (`#contextTooSmall`).
    ContextTooSmall,
    /// The provider's own text (`this.#redact(message ?? "Pi model request failed.")`).
    Plain(String),
}

/// `#failureText(message)`; `redact` is the client's `#redact`.
pub fn failure_text(provider: &str, message: Option<&str>, redact: &dyn Fn(&str) -> String) -> FailureText {
    if let Some(message) = message.filter(|message| !message.is_empty())
        && provider != "pi"
    {
        let name = texts::provider_name(provider);
        if pattern!(r"^401(?-u:\b)").is_match(message) {
            return FailureText::Fixed(texts::with(texts::KEY_PROVIDER_REFUSED, &[("provider", name)]));
        }
        if pattern!(r"^402(?-u:\b)").is_match(message) && pattern!(r"(?i)(?-u:\b)can only afford(?-u:\b)").is_match(message) {
            return FailureText::Fixed(texts::with(texts::KEY_PROVIDER_LOW_CREDIT, &[("provider", name)]));
        }
        if pattern!(r"^402(?-u:\b)").is_match(message) {
            return FailureText::Fixed(texts::with(texts::KEY_PROVIDER_NO_BALANCE, &[("provider", name)]));
        }
    }
    if let Some(message) = message
        && let Some(caps) = pattern!(r"^403(?-u:\b):?\s*([\s\S]*)$").captures(message)
    {
        let body = caps.get(1).map_or("", |m| m.as_str());
        return FailureText::Fixed(match pi_refusal_reason(&redact(body)) {
            Some(reason) => texts::with(texts::MODEL_SERVICE_REFUSED_REASON, &[("reason", &reason)]),
            None => texts::MODEL_SERVICE_REFUSED.to_string(),
        });
    }
    if let Some(message) = message.filter(|message| !message.is_empty())
        && is_context_too_small_failure(message)
    {
        return FailureText::ContextTooSmall;
    }
    FailureText::Plain(redact(message.unwrap_or("Pi model request failed.")))
}

/// The text of the `PiErrorBody` union: `{ error: string | { message } }`, `{ message }`, `{ detail }`.
fn error_body_text(body: &str) -> Option<String> {
    let Ok(Value::Object(record)) = serde_json::from_str::<Value>(body) else { return None };
    match record.get("error") {
        Some(Value::String(text)) => return Some(text.clone()),
        Some(Value::Object(error)) => {
            if let Some(Value::String(text)) = error.get("message") {
                return Some(text.clone());
            }
        }
        _ => {}
    }
    if let Some(Value::String(text)) = record.get("message") {
        return Some(text.clone());
    }
    if let Some(Value::String(text)) = record.get("detail") {
        return Some(text.clone());
    }
    None
}

/// `piRefusalReason(body)`.
pub fn pi_refusal_reason(body: &str) -> Option<String> {
    let text = match error_body_text(js_trim(body)) {
        Some(text) => text,
        None if pattern!(r"^\s*[{\[]").is_match(body) => String::new(),
        None => body.to_string(),
    };
    let spaced = pattern!(r"\s+").replace_all(&text, " ");
    let reason = pattern!(r"[.\s]+$").replace(js_trim(&spaced), "").into_owned();
    if reason.is_empty() || pattern!(r"(?i)^status code \(no body\)$").is_match(&reason) {
        return None;
    }
    if reason.encode_utf16().count() <= PI_REFUSAL_REASON_LIMIT {
        return Some(reason);
    }
    let cut = super::rpc::utf16_slice(&reason, PI_REFUSAL_REASON_LIMIT - 1);
    Some(format!("{}…", cut.trim_end_matches(|c: char| c.is_whitespace() || c == '\u{feff}')))
}

/// `piFailureCause(message)`.
pub fn pi_failure_cause(message: Option<&str>) -> &'static str {
    let Some(message) = message.filter(|message| !message.is_empty()) else { return "unknown" };
    let status = pattern!(r"^([1-5]\d\d):? ")
        .captures(message)
        .and_then(|caps| caps.get(1))
        .and_then(|m| m.as_str().parse::<i64>().ok());
    let cause = structured_cause(status.and_then(http_status_cause), classify_failure(message));
    if cause == "unknown" && provider_stop().is_match(message) { "provider_unavailable" } else { cause }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(text: &str) -> String {
        text.to_string()
    }

    #[test]
    fn key_provider_refusals_name_the_provider() {
        assert_eq!(
            failure_text("deepseek", Some("401 Unauthorized"), &same),
            FailureText::Fixed(
                "DeepSeek refused the saved API key. Replace or remove the key in Settings, then try again.".into()
            )
        );
        assert!(matches!(failure_text("openrouter", Some("402 This request can only afford 10 tokens"), &same), FailureText::Fixed(text) if text.contains("enough credit")));
        assert_eq!(failure_text("pi", Some("401 Unauthorized"), &same), FailureText::Plain("401 Unauthorized".into()));
        assert_eq!(failure_text("pi", None, &same), FailureText::Plain("Pi model request failed.".into()));
    }

    #[test]
    fn refusals_carry_a_short_reason() {
        assert_eq!(pi_refusal_reason(r#"{"error":{"message":"Model not allowed."}}"#), Some("Model not allowed".into()));
        assert_eq!(pi_refusal_reason("{bad json"), None);
        assert_eq!(pi_refusal_reason("status code (no body)"), None);
        let long = "x".repeat(130);
        assert_eq!(pi_refusal_reason(&long).map(|r| r.encode_utf16().count()), Some(120));
        assert!(matches!(failure_text("pi", Some("403: nope"), &same), FailureText::Fixed(text) if text.contains(": nope.")));
    }

    #[test]
    fn causes_come_from_the_status_or_the_text() {
        assert_eq!(pi_failure_cause(Some("429 Too many")), "rate_limit");
        assert_eq!(pi_failure_cause(Some("Provider returned error")), "provider_unavailable");
        assert_eq!(pi_failure_cause(None), "unknown");
        assert!(is_pi_compaction_no_op(" Already compacted "));
        assert!(is_context_too_small_failure("prompt is longer than the context length"));
    }
}
