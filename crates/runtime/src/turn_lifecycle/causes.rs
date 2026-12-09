//! Failure classification that the turn loop needs: `classifyFailure` of the telemetry package for a provider error
//! record, and the usage-limit diagnostics of `provider-diagnostics.ts`.
use super::util::gs;
use crate::js_text::js_regex;
use crate::provider_errors::classify_failure_text;
use fancy_regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

const CAUSE_CODES: [&str; 26] = [
    "invalid_upload_request",
    "authentication",
    "permission",
    "rate_limit",
    "usage_limit",
    "billing",
    "network",
    "timeout",
    "stalled",
    "storage",
    "not_found",
    "conflict",
    "provider_unavailable",
    "context_too_long",
    "model_not_found",
    "invalid_request",
    "content_blocked",
    "turn_limit",
    "empty_answer",
    "provider_internal_error",
    "provider_exited",
    "attachment_type_unsupported",
    "attachment_too_large",
    "attachment_upload_failed",
    "cancelled",
    "unknown",
];

/// `isCauseCode`.
pub fn is_cause_code(value: &str) -> bool {
    CAUSE_CODES.contains(&value)
}

fn structured_cause(key: &str) -> Option<&'static str> {
    Some(match key {
        "invalid_upload_request" => "invalid_upload_request",
        "usageLimitExceeded" => "usage_limit",
        "contextWindowExceeded" | "context_length_exceeded" => "context_too_long",
        "invalid_request_error" => "invalid_request",
        "model_not_found" => "model_not_found",
        "unauthorized" | "authentication_error" => "authentication",
        "rate_limit_exceeded" | "rate_limit_error" | "rateLimitExceeded" => "rate_limit",
        "serverOverloaded" | "internalServerError" | "flexUnavailable" => "provider_unavailable",
        "insufficient_quota" => "billing",
        "ECONNREFUSED" | "ECONNRESET" | "ENOTFOUND" => "network",
        "ETIMEDOUT" => "timeout",
        "ENOSPC" => "storage",
        "EACCES" => "permission",
        "ENOENT" => "not_found",
        "EPIPE" => "provider_exited",
        "ABORT_ERR" => "cancelled",
        _ => return None,
    })
}

fn codex_failure_cause(info: &Value) -> Option<&'static str> {
    let failure = ["httpConnectionFailed", "responseStreamConnectionFailed", "responseStreamDisconnected", "responseTooManyFailedAttempts"]
        .iter()
        .filter_map(|key| info.get(*key))
        .find(|v| v.is_object())?;
    let Some(status) = failure.get("httpStatusCode").and_then(Value::as_f64) else { return Some("network") };
    match status as i64 {
        429 => Some("rate_limit"),
        401 => Some("authentication"),
        408 => Some("timeout"),
        s if s >= 500 => Some("provider_unavailable"),
        _ => None,
    }
}

/// `classifyFailure(error)` for an error record (`Some`) or a plain message.
pub fn classify_failure(error: Option<&Value>, message: &str) -> String {
    let Some(record) = error.filter(|e| e.is_object()) else { return classify_failure_text(message).to_string() };
    for key in [record.get("codexErrorInfo"), record.get("code")].into_iter().flatten() {
        if let Some(text) = key.as_str() {
            if is_cause_code(text) {
                return text.to_string();
            }
            if let Some(cause) = structured_cause(text) {
                return cause.to_string();
            }
        }
        if key.is_object() {
            if let Some(cause) = codex_failure_cause(key) {
                return cause.to_string();
            }
        }
    }
    if let Some(nested) = record.get("error").filter(|e| e.is_object()) {
        let cause = classify_failure(Some(nested), "");
        if cause != "unknown" {
            return cause;
        }
    }
    match record.get("message").and_then(Value::as_str) {
        Some(text) => classify_failure_text(text).to_string(),
        None => "unknown".to_string(),
    }
}

fn rx(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| js_regex(pattern, true, true))
}

fn found(cell: &'static OnceLock<Regex>, pattern: &str, text: &str) -> bool {
    rx(cell, pattern).is_match(text).unwrap_or(false)
}

/// `isBalanceDiagnostic`.
pub fn is_balance_diagnostic(message: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    found(&R, r"\b(?:credits?|balance|quota|billing)\b", message)
}

/// `isPlanLimitDiagnostic`.
pub fn is_plan_limit_diagnostic(message: &str) -> bool {
    static RESET: OnceLock<Regex> = OnceLock::new();
    static A: OnceLock<Regex> = OnceLock::new();
    static B: OnceLock<Regex> = OnceLock::new();
    static C: OnceLock<Regex> = OnceLock::new();
    static D: OnceLock<Regex> = OnceLock::new();
    static E: OnceLock<Regex> = OnceLock::new();
    static F: OnceLock<Regex> = OnceLock::new();
    static G: OnceLock<Regex> = OnceLock::new();
    if is_balance_diagnostic(message) && !found(&RESET, r"\b(?:try again at|limit · resets)\b", message) {
        return false;
    }
    found(&A, r"\bhit your (?:(?:session|weekly|usage|plan|opus|sonnet|fable|\d+-hour) )*limit\b", message)
        || found(&B, r"\b(?:hit|reached) your (?:session|weekly|\d+-hour) (?!(?:spend|rate|context|tokens?|requests?)\b)[\w-]+ limit\b", message)
        || found(&C, r"\b(?:session|weekly) (?:usage )?limit\b.{0,80}\b(?:reached|resets?)\b", message)
        || found(&D, r"\b(?:GoUsageLimitError|Go usage limit exceeded)\b", message)
        || found(&E, r"\busage limit reached for \d+ ?hours?\b", message)
        || found(&F, r"\b(?:daily|weekly|monthly) limit exhausted\b", message)
        || found(&G, r"\bsubscription:free-usage-exhausted\b", message)
}

/// `isUsageLimitDiagnostic`.
pub fn is_usage_limit_diagnostic(message: &str) -> bool {
    static A: OnceLock<Regex> = OnceLock::new();
    static B: OnceLock<Regex> = OnceLock::new();
    static C: OnceLock<Regex> = OnceLock::new();
    static D: OnceLock<Regex> = OnceLock::new();
    found(&A, r"\binsufficient[_ -]?(?:quota|credits?)\b", message)
        || found(&B, r"\b(?:quota|credits?|credit balance|usage balance|usage limits?)\b.{0,80}\b(?:exhausted|depleted|exceeded|insufficient|reached|too low)\b", message)
        || found(&C, r"\b(?:exhausted|depleted|exceeded|insufficient|reached)\b.{0,80}\b(?:quota|credits?|credit balance|usage balance|usage limits?)\b", message)
        || found(&D, r"\bbilling hard limit (?:has been )?reached\b", message)
        || is_plan_limit_diagnostic(message)
}

/// `isCodexAccountSettingsFailure`.
pub fn is_codex_account_settings_failure(message: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    found(&R, r"\bfailed to (?:re)?load workspace requirements\b", message)
}

/// The cases where `userErrorMessage(message, "")` can be the empty fallback. The loop does not decide them: it hands
/// the event to the TypeScript loop instead.
pub fn may_have_no_user_text(message: &str) -> bool {
    static PREFIX: OnceLock<Regex> = OnceLock::new();
    static TECH: OnceLock<Regex> = OnceLock::new();
    message.trim().is_empty()
        || crate::js_text::utf16_len(message) > 400
        || PREFIX.get_or_init(|| js_regex(r"^(?:TypeError|SyntaxError|ReferenceError|RangeError):", true, false)).is_match(message).unwrap_or(true)
        || TECH
            .get_or_init(|| js_regex(r"(?:\bSQLITE_\w+|\bERR_\w+|^E[A-Z_]+:|^Command failed|^spawn |\n\s*at |\[object Object\]|^\s*[<{\[]|/(?:Users|home|tmp|private|var|etc|usr)/|[A-Za-z]:\\)", true, false))
            .is_match(message)
            .unwrap_or(true)
}

/// `accountLink(params)`: the sign-in link of a Google account error, or `None`.
pub fn account_link(params: &Value) -> Option<String> {
    let link = gs(params, "link").filter(|l| !l.is_empty())?;
    let rest = link.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    (host == "accounts.google.com").then(|| link.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifies_records_and_text() {
        assert_eq!(classify_failure(Some(&json!({"codexErrorInfo": "usageLimitExceeded"})), ""), "usage_limit");
        assert_eq!(classify_failure(Some(&json!({"message": "The server failed to respond."})), ""), "unknown");
        assert_eq!(classify_failure(Some(&json!({"codexErrorInfo": {"httpConnectionFailed": {"httpStatusCode": 429}}})), ""), "rate_limit");
        assert_eq!(classify_failure(None, "ECONNRESET happened"), "network");
        assert_eq!(classify_failure(Some(&json!({"error": {"code": "ETIMEDOUT"}})), ""), "timeout");
    }

    #[test]
    fn usage_limit_text() {
        assert!(is_usage_limit_diagnostic("You exceeded your current quota"));
        assert!(!is_usage_limit_diagnostic("The server failed to respond."));
        assert!(is_plan_limit_diagnostic("You hit your weekly limit. Try again at 5pm"));
    }

    #[test]
    fn account_links() {
        assert_eq!(account_link(&json!({"link": "https://accounts.google.com/x?y=1"})).as_deref(), Some("https://accounts.google.com/x?y=1"));
        assert_eq!(account_link(&json!({"link": "https://evil.example/accounts.google.com"})), None);
        assert_eq!(account_link(&json!({"link": "http://accounts.google.com/"})), None);
    }
}
