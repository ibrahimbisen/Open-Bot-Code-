//! The account service client of the feedback tools: `feedbackSender` of `src/main/feedback.ts`, with the error
//! decoding of `CentralAuthManager` (`AuthApiError.fromResponseEffect`, `parseRetryAfterSeconds`, `authApiRateLimit`,
//! `authApiErrorCode`) and the response handling of its `#requestEffect`.
//!
//! The session (the bearer token, TLS, the 10 second deadline, ending a revoked session) belongs to the account
//! service port, [`AuthTransport`]: this module builds the requests and reads the answers.

use super::feedback::{AgentFeedback, Feedback, SendResult, SimilarIssue, WithdrawResult};
use super::{BoxFuture, source_text};
use crate::routine_timer::parse_iso;
use crate::tools::ToolError;
use serde_json::{Value, json};
use std::sync::Arc;

/// A raw answer of the account service.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthResponse {
    pub status: u16,
    /// The `Retry-After` header.
    pub retry_after: Option<String>,
    pub body: Vec<u8>,
}

/// `AuthApiError`: an answer that was not ok.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthApiError {
    pub status: u16,
    pub code: String,
    pub message: String,
    pub retry_after_seconds: Option<f64>,
}

impl AuthApiError {
    /// `AuthApiError.fromResponseEffect(response)` at `now_ms`.
    pub fn from_response(response: &AuthResponse, now_ms: f64) -> AuthApiError {
        let retry_after_seconds =
            parse_retry_after_seconds(response.retry_after.as_deref(), now_ms);
        let value: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
        let error = value
            .as_object()
            .and_then(|v| v.get("error"))
            .and_then(Value::as_object);
        if let Some(error) = error
            && let (Some(code), Some(message)) = (
                error.get("code").and_then(Value::as_str),
                error.get("message").and_then(Value::as_str),
            )
        {
            return AuthApiError {
                status: response.status,
                code: code.into(),
                message: message.into(),
                retry_after_seconds,
            };
        }
        AuthApiError {
            status: response.status,
            code: "auth_api_error".into(),
            message: source_text("error.auth.serviceError", &[]),
            retry_after_seconds,
        }
    }
}

/// Why a request failed: an answer that was not ok, or a failure before one (no session, network, deadline, an
/// answer that is not JSON) with its message.
#[derive(Debug, Clone, PartialEq)]
pub enum AuthFailure {
    Api(AuthApiError),
    Other(String),
}

impl AuthFailure {
    pub fn message(&self) -> String {
        match self {
            AuthFailure::Api(error) => error.message.clone(),
            AuthFailure::Other(message) => message.clone(),
        }
    }

    /// `authApiRateLimit(error)`.
    fn rate_limit(&self) -> Option<(&str, Option<f64>)> {
        match self {
            AuthFailure::Api(error) if error.status == 429 => {
                Some((&error.code, error.retry_after_seconds))
            }
            _ => None,
        }
    }

    /// `authApiErrorCode(error)`.
    fn code(&self) -> Option<&str> {
        match self {
            AuthFailure::Api(error) => Some(&error.code),
            AuthFailure::Other(_) => None,
        }
    }
}

/// The account service session (`CentralAuthManager`).
pub trait AuthTransport: Send + Sync {
    /// `auth.getState().status === "signed_in"`.
    fn signed_in(&self) -> bool;
    /// `POST path` with a JSON body, the `Content-Type: application/json` header and the session's bearer token.
    /// Without a session: `Err(AuthFailure::Api)` with status 401, code `unauthorized` and the
    /// `error.auth.signInRequired` text. A failure before an answer is `Err(AuthFailure::Other)`. A 401 answer also
    /// ends a revoked session (`#endRevokedSession`); that is the transport's work.
    fn post_json<'a>(
        &'a self,
        path: &'a str,
        body: String,
    ) -> BoxFuture<'a, Result<AuthResponse, AuthFailure>>;
    fn now_ms(&self) -> f64;
}

/// `parseRetryAfterSeconds(value)`: whole seconds, or an HTTP date (`Date.parse`) still in the future.
pub fn parse_retry_after_seconds(value: Option<&str>, now_ms: f64) -> Option<f64> {
    let trimmed = crate::js_text::js_trim(value?);
    if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        let seconds: f64 = trimmed.parse().ok()?;
        return (seconds > 0.0).then_some(seconds);
    }
    let retry_at = http_date_ms(trimmed).unwrap_or_else(|| parse_iso(trimmed));
    if !retry_at.is_finite() {
        return None;
    }
    let seconds = ((retry_at - now_ms) / 1000.0).ceil();
    (seconds > 0.0).then_some(seconds)
}

/// The IMF-fixdate form of an HTTP date (`Sun, 06 Nov 1994 08:49:37 GMT`), the form `Retry-After` uses.
fn http_date_ms(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.split(' ').collect();
    let [weekday, day, month, year, time, "GMT"] = parts.as_slice() else {
        return None;
    };
    if !weekday.ends_with(',') {
        return None;
    }
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = MONTHS.iter().position(|m| m == month)? + 1;
    let (day, year): (u32, u32) = (day.parse().ok()?, year.parse().ok()?);
    let iso = format!("{year:04}-{month:02}-{day:02}T{time}Z");
    let ms = parse_iso(&iso);
    ms.is_finite().then_some(ms)
}

/// `feedbackSender(auth)`.
pub struct FeedbackSender {
    auth: Arc<dyn AuthTransport>,
}

impl FeedbackSender {
    pub fn new(auth: Arc<dyn AuthTransport>) -> Self {
        Self { auth }
    }

    /// `#requestEffect` after the request: a not-ok answer is an [`AuthApiError`], 204 is `undefined` (`None`), the
    /// rest is JSON.
    async fn post(&self, path: &str, body: Value) -> Result<Option<Value>, AuthFailure> {
        let response = self.auth.post_json(path, body.to_string()).await?;
        if !(200..300).contains(&response.status) {
            return Err(AuthFailure::Api(AuthApiError::from_response(
                &response,
                self.auth.now_ms(),
            )));
        }
        if response.status == 204 {
            return Ok(None);
        }
        serde_json::from_slice(&response.body)
            .map(Some)
            .map_err(|_| AuthFailure::Other(json_parse_message(&response.body)))
    }
}

/// The message of the `SyntaxError` that `response.json()` throws, in the form V8 gives for the usual cases.
fn json_parse_message(body: &[u8]) -> String {
    if body.iter().all(u8::is_ascii_whitespace) {
        return "Unexpected end of JSON input".into();
    }
    "The account service did not answer with JSON.".into()
}

/// `decodeRecord(value, label)`.
fn decode_record<'a>(
    value: Option<&'a Value>,
    label: &str,
) -> Result<&'a serde_json::Map<String, Value>, String> {
    value
        .and_then(Value::as_object)
        .ok_or_else(|| format!("Invalid {label}."))
}

fn required_string(record: &serde_json::Map<String, Value>, field: &str) -> Result<String, String> {
    record
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("Invalid {field}."))
}

fn required_number(record: &serde_json::Map<String, Value>, field: &str) -> Result<f64, String> {
    record
        .get(field)
        .and_then(Value::as_f64)
        .ok_or_else(|| format!("Invalid {field}."))
}

/// `similarIssues(value)`.
pub fn similar_issues(value: Option<&Value>) -> Result<Vec<SimilarIssue>, String> {
    let answer = decode_record(value, "Similar issues")?;
    let Some(issues) = answer.get("issues").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in issues {
        let Some(entry) = entry.as_object() else {
            continue;
        };
        out.push(SimilarIssue {
            number: required_number(entry, "number")?,
            title: required_string(entry, "title")?,
            url: required_string(entry, "url")?,
            summary: entry
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        });
    }
    Ok(out)
}

impl AgentFeedback for FeedbackSender {
    fn signed_in(&self) -> bool {
        self.auth.signed_in()
    }

    fn similar<'a>(&'a self, title: &'a str) -> BoxFuture<'a, Vec<SimilarIssue>> {
        Box::pin(async move {
            if !self.auth.signed_in() {
                return Vec::new();
            }
            // Any failure is logged in TypeScript and means "no similar issues".
            match self
                .post("/v1/feedback/similar", json!({ "title": title }))
                .await
            {
                Ok(value) => similar_issues(value.as_ref()).unwrap_or_default(),
                Err(_) => Vec::new(),
            }
        })
    }

    fn send<'a>(&'a self, feedback: &'a Feedback) -> BoxFuture<'a, Result<SendResult, ToolError>> {
        Box::pin(async move {
            if !self.auth.signed_in() {
                return Ok(SendResult::SignedOut);
            }
            match self.post("/v1/feedback", feedback.to_json()).await {
                Ok(value) => {
                    let issue =
                        decode_record(value.as_ref(), "Feedback").map_err(ToolError::Failed)?;
                    Ok(SendResult::Sent {
                        url: required_string(issue, "url").map_err(ToolError::Failed)?,
                        number: required_number(issue, "number").map_err(ToolError::Failed)?,
                        comment: issue.get("comment") == Some(&Value::Bool(true)),
                    })
                }
                Err(failure) => match failure.rate_limit() {
                    Some((code, retry_after_seconds)) => Ok(SendResult::Limited {
                        daily: code == "feedback_daily_limit",
                        retry_after_seconds,
                    }),
                    None => Err(ToolError::Failed(failure.message())),
                },
            }
        })
    }

    fn withdraw(&self, number: i64) -> BoxFuture<'_, Result<WithdrawResult, ToolError>> {
        Box::pin(async move {
            if !self.auth.signed_in() {
                return Ok(WithdrawResult::SignedOut);
            }
            match self
                .post("/v1/feedback/withdraw", json!({ "number": number }))
                .await
            {
                Ok(value) => {
                    decode_record(value.as_ref(), "Withdrawn feedback")
                        .map_err(ToolError::Failed)?;
                    Ok(WithdrawResult::Withdrawn)
                }
                Err(failure) => Ok(match failure.code() {
                    Some("feedback_not_yours") => WithdrawResult::NotYours,
                    Some(
                        "feedback_withdraw_unavailable"
                        | "github_app_unavailable"
                        | "feedback_unavailable",
                    ) => WithdrawResult::Unavailable,
                    Some("feedback_moved") => WithdrawResult::Moved,
                    _ => match failure.rate_limit() {
                        Some((_, retry_after_seconds)) => WithdrawResult::Limited {
                            retry_after_seconds,
                        },
                        None => return Err(ToolError::Failed(failure.message())),
                    },
                }),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_after_reads_seconds_and_dates() {
        let now = parse_iso("1994-11-06T08:49:00.000Z");
        assert_eq!(parse_retry_after_seconds(Some(" 30 "), now), Some(30.0));
        assert_eq!(parse_retry_after_seconds(Some("0"), now), None);
        assert_eq!(parse_retry_after_seconds(None, now), None);
        assert_eq!(
            parse_retry_after_seconds(Some("Sun, 06 Nov 1994 08:49:37 GMT"), now),
            Some(37.0)
        );
        assert_eq!(
            parse_retry_after_seconds(Some("Sun, 06 Nov 1994 08:48:37 GMT"), now),
            None
        );
        assert_eq!(parse_retry_after_seconds(Some("soon"), now), None);
    }

    #[test]
    fn errors_read_the_service_code() {
        let response = AuthResponse {
            status: 429,
            retry_after: Some("61".into()),
            body: br#"{"error":{"code":"feedback_daily_limit","message":"Limit."}}"#.to_vec(),
        };
        let error = AuthApiError::from_response(&response, 0.0);
        assert_eq!(
            (
                error.code.as_str(),
                error.message.as_str(),
                error.retry_after_seconds
            ),
            ("feedback_daily_limit", "Limit.", Some(61.0))
        );
        let plain = AuthApiError::from_response(
            &AuthResponse {
                status: 500,
                retry_after: None,
                body: b"oops".to_vec(),
            },
            0.0,
        );
        assert_eq!(
            (plain.code.as_str(), plain.message.as_str()),
            ("auth_api_error", "The account service returned an error.")
        );
    }
}
