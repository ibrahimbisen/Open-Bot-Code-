//! Failure text and cause classification used by the ACP turn events, ported from
//! `classifyFailure` (`packages/telemetry/src/events.ts`) and `acpFailureCause`
//! (`src/backend/acp-client.ts`). Conformance: `tests/acp_updates.rs` and `tests/acp_helpers.rs`.

use std::sync::OnceLock;

use fancy_regex::Regex;
use serde_json::Value;

use crate::acp_flavor::{Flavor, FlavorError, RequestError, failure_cause};

fn patterns() -> &'static Vec<(&'static str, Regex)> {
    static CELL: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    CELL.get_or_init(|| {
        let list: [(&str, &str); 18] = [
            ("invalid_upload_request", r"(?i)\binvalid upload request\b"),
            ("authentication", r"(?i)\b(?:401 unauthorized|invalid[ _]api[ _]key|api key not valid|API_KEY_INVALID|not authenticated|UNAUTHENTICATED|authentication failed|authentication_error|token (?:has )?expired|sign in again|log in again)\b"),
            ("rate_limit", r"(?i)\b(?:rate[ _-]?limit(?:ed|ing|_error|_exceeded)?|too many requests|RESOURCE_EXHAUSTED|resource has been exhausted)\b"),
            ("billing", r"(?i)\b(?:insufficient[ _](?:funds|balance|quota|credits?)|payment required|payment (?:is )?past due|credits? (?:exhausted|depleted)|out of credits)\b"),
            ("usage_limit", r"(?i)\b(?:usage limit|hit your (?:weekly |session |\d+-hour )?limit|(?:hit|reached) your (?:weekly|session|\d+-hour) (?!(?:spend|rate|context|tokens?|requests?)\b)[\w-]+ limit|hit your (?:[\w']+ ){0,2}spend limit|quota (?:exceeded|reached|exhausted)|free[ _-]usage[ _-]exhausted|key limit exceeded|credits? balance (?:is )?too low)\b"),
            ("timeout", r"(?i)\b(?:timed? out|ETIMEDOUT|gateway time-?out|deadline exceeded|DEADLINE_EXCEEDED)\b"),
            ("network", r"(?i)\b(?:fetch failed|failed to fetch|network request failed|connection error|socket hang up|stream disconnected|error sending request|(?:unable to|failed to|could not|cannot) connect(?!\s+to\s+(?:the\s+)?MCP\b)|ECONNRESET|ECONNREFUSED|ECONNABORTED|ENOTFOUND|EAI_AGAIN)\b"),
            ("storage", r"(?i)\b(?:ENOSPC|SQLITE_FULL|disk full)\b"),
            ("permission", r"(?i)\b(?:EACCES|permission denied|403 forbidden)\b"),
            ("provider_unavailable", r"(?i)\b(?:service unavailable|bad gateway|internal server error|overloaded(?:_error)?|server_error|api_error|server had an error|high demand|temporarily unavailable|upstream connect error)\b"),
            ("provider_unavailable", r"\bUNAVAILABLE\b"),
            ("provider_unavailable", r"(?i)\b(?:API Error|status(?: code)?|HTTP(?:/[\d.]+)?)\W{0,4}5\d\d\b"),
            ("context_too_long", r"(?i)\b(?:context[ _-]?(?:length|window)[ _-]?exceeded|context[ _-]overflow|exceeds the context window|maximum context length|prompt is too long|too many (?:input )?tokens(?![^.]{0,40}\b(?:wait|per (?:minute|second|day)))|input token count\b.{0,80}\bexceeds)\b"),
            ("content_blocked", r"(?i)\b(?:content[ _-]?filter(?:ed)?|requires moderation|was flagged|safety (?:filter|block))\b"),
            ("model_not_found", r"(?i)\b(?:model[ _]not[ _]found|unknown model|no such model|not a valid model|no endpoints found|model\b(?![.:]\S)(?:[^.,;:\n]|[.:](?=\S)){0,60}\b(?:not found|does not exist|is not supported))\b"),
            ("model_not_found", r"(?i)\bmodels/\S+ is not found\b|\bmodel\b(?:\s+\S+)?\s+(?:(?:was|is|has been) retired|is no longer (?:available|supported))\b"),
            ("empty_answer", r"(?i)\b(?:empty response|no visible content|reasoning_only)\b"),
            ("cancelled", r"(?i)\b(?:turn|request|operation) (?:was )?cancell?ed\b"),
        ];
        list.iter().map(|(cause, pattern)| (*cause, Regex::new(pattern).expect("failure pattern"))).collect()
    })
}

fn status_pattern() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"(?i)\b(?:API Error|status(?: code)?|HTTP(?:/[\d.]+)?)\W{0,4}([1-4]\d\d)\b").expect("status pattern"))
}

fn invalid_request_pattern() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"(?i)\b(?:invalid[ _]request(?:_error)?|bad request|INVALID_ARGUMENT)\b").expect("pattern"))
}

/// `httpStatusCause`.
pub fn http_status_cause(status: i64) -> Option<&'static str> {
    match status {
        0 => Some("network"),
        400 | 422 => Some("invalid_request"),
        401 => Some("authentication"),
        402 => Some("billing"),
        403 => Some("permission"),
        404 => Some("not_found"),
        408 | 504 => Some("timeout"),
        409 => Some("conflict"),
        410 => Some("model_not_found"),
        413 => Some("context_too_long"),
        429 => Some("rate_limit"),
        500..=599 => Some("provider_unavailable"),
        _ => None,
    }
}

/// `classifyFailure` for an error message (the structured `code` forms are not used by ACP errors).
pub fn classify_failure(message: &str) -> &'static str {
    for (cause, pattern) in patterns() {
        if pattern.is_match(message).unwrap_or(false) {
            return cause;
        }
    }
    if let Ok(Some(caps)) = status_pattern().captures(message)
        && let Some(cause) = caps.get(1).and_then(|m| m.as_str().parse::<i64>().ok()).and_then(http_status_cause)
    {
        return cause;
    }
    if invalid_request_pattern().is_match(message).unwrap_or(false) {
        return "invalid_request";
    }
    "unknown"
}

/// `structuredCause`: a structured cause wins unless it is a vague refusal and the text says more.
pub fn structured_cause(structured: Option<&'static str>, text: &'static str) -> &'static str {
    match structured {
        None => text,
        Some(s) if text != "unknown" && matches!(s, "invalid_request" | "permission" | "not_found") => text,
        Some(s) => s,
    }
}

fn failure_detail(error: &RequestError) -> Option<&str> {
    let data = error.data.as_ref()?;
    let detail = match data {
        Value::String(text) => Some(text.as_str()),
        Value::Object(map) => ["details", "detail", "message", "error"]
            .iter()
            .find_map(|key| map.get(*key).filter(|v| !v.is_null()))
            .and_then(Value::as_str),
        _ => None,
    };
    detail.filter(|d| !d.is_empty())
}

/// `failureText`: `RequestError: message`, plus the data detail when the message lacks it.
pub fn failure_text(error: &FlavorError) -> String {
    match error {
        FlavorError::Request(e) => {
            let base = format!("RequestError: {}", e.message);
            match failure_detail(e) {
                Some(detail) if !e.message.contains(detail) => format!("{base}: {detail}"),
                _ => base,
            }
        }
        FlavorError::Refusal => "refusal".into(),
        FlavorError::Other(text) => (*text).into(),
    }
}

fn data_http_status(data: Option<&Value>) -> Option<i64> {
    let map = data?.as_object()?;
    for key in ["http_status", "httpStatus", "statusCode", "status"] {
        match map.get(key) {
            Some(Value::Number(n)) if n.is_i64() => return n.as_i64(),
            Some(Value::String(s)) if (1..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) => {
                return s.parse().ok();
            }
            _ => {}
        }
    }
    None
}

fn text_cause(raw: &'static str, sentence: &str) -> &'static str {
    if raw == "unknown" { classify_failure(sentence) } else { raw }
}

/// `acpFailureCause`: the telemetry cause code of a failed turn.
pub fn acp_failure_cause(error: &FlavorError, flavor: Flavor, sentence: &str, answer: &str) -> &'static str {
    if let FlavorError::Request(e) = error {
        if e.code == -32000 {
            return "authentication";
        }
        let status = data_http_status(e.data.as_ref());
        let structured = failure_cause(flavor, error, answer).or_else(|| status.and_then(http_status_cause));
        let cause = structured_cause(structured, text_cause(classify_failure(&failure_text(error)), sentence));
        if cause != "unknown" {
            return cause;
        }
        return match e.code {
            -32602..=-32600 => "invalid_request",
            -32002 => "not_found",
            -32603 => "provider_internal_error",
            _ => "unknown",
        };
    }
    if let Some(cause) = failure_cause(flavor, error, answer) {
        return cause;
    }
    match error {
        FlavorError::Other("max_tokens" | "max_turn_requests") => return "turn_limit",
        FlavorError::Refusal => return "content_blocked",
        _ => {}
    }
    let message = match error {
        FlavorError::Other(text) => *text,
        _ => "",
    };
    text_cause(classify_failure(message), sentence)
}
