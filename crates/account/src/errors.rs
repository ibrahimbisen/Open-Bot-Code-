//! The failures of the account code with the JavaScript error each one is in the Electron app, and the text and
//! reference the renderer gets for it (`withReference` in `trusted-ipc.ts`, `errorReference` of `@codebot/user-errors`).
//!
//! `runCauseEffect` throws the cause of a `CentralAuthOperationError`, so the renderer sees that cause: an
//! `AuthApiError` (reference `http/<status>/<code>` or the service's own), an `Error` (no reference), a `TypeError`
//! (`fetch failed`, never carried), the `TimeoutError` `DOMException` (reference `error/TimeoutError`), the
//! `SyntaxError` of `response.json()` and a `ZodError` (reference `error/ZodError`).
use codebot_bridge::protocol::RpcError;
use serde_json::{Map, Value, json};

use crate::js;
use crate::texts;

/// `AuthApiError`.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiError {
    pub status: u16,
    pub code: String,
    pub message: String,
    pub retry_after_seconds: Option<f64>,
    pub reference: Option<String>,
}

impl ApiError {
    pub fn new(status: u16, code: &str, message: &str) -> Self {
        Self { status, code: code.to_owned(), message: message.to_owned(), retry_after_seconds: None, reference: None }
    }

    /// `new AuthApiError(401, "unauthorized", sourceText("error.auth.signInRequired"))`.
    pub fn sign_in_required() -> Self {
        Self::new(401, "unauthorized", texts::SIGN_IN_REQUIRED)
    }

    /// `errorReference(error)`: the service's own reference, else `http/<status>/<code>`.
    pub fn error_reference(&self) -> Option<String> {
        self.reference.clone().or_else(|| js::reference_from(&["http", &self.status.to_string(), &self.code]))
    }

    /// The reference of an issue (`authApiIssue`, `serviceUnavailableText`): the service's own reference, else
    /// `auth/http/<status>/<code>`.
    pub fn issue_reference(&self) -> Option<String> {
        self.reference.clone().or_else(|| js::reference_from(&["auth", "http", &self.status.to_string(), &self.code]))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AuthError {
    Api(ApiError),
    /// `NetworkBlockedError` (an `Error`): a filter page or an intercepted TLS certificate.
    NetworkBlocked(String),
    /// `TypeError("fetch failed")` with the Chromium net error name of its cause.
    Fetch(Option<String>),
    /// The `TimeoutError` `DOMException` of `AbortSignal.timeout`.
    Timeout,
    /// The `SyntaxError` of `response.json()`, with V8's message.
    Syntax(String),
    /// An `Error` with this message.
    Message(String),
    /// A `ZodError` with its message.
    Zod(String),
    /// The error of another service of the app (the host), with the reference the renderer gets.
    Reported { message: String, reference: Option<String> },
}

pub const TIMEOUT_MESSAGE: &str = "The operation was aborted due to timeout";

impl AuthError {
    pub fn message(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }

    pub fn api(&self) -> Option<&ApiError> {
        match self {
            Self::Api(api) => Some(api),
            _ => None,
        }
    }

    pub fn is_api_status(&self, status: u16) -> bool {
        self.api().is_some_and(|api| api.status == status)
    }

    /// `error.message` of the JavaScript error.
    pub fn text(&self) -> String {
        match self {
            Self::Api(api) => api.message.clone(),
            Self::NetworkBlocked(text) | Self::Syntax(text) | Self::Message(text) | Self::Zod(text) => text.clone(),
            Self::Fetch(_) => "fetch failed".to_owned(),
            Self::Timeout => TIMEOUT_MESSAGE.to_owned(),
            Self::Reported { message, .. } => message.clone(),
        }
    }

    /// `error.name` when it is a runtime error type that `withReference` never carries.
    fn runtime_name(&self) -> Option<&'static str> {
        match self {
            Self::Fetch(_) => Some("TypeError"),
            Self::Syntax(_) => Some("SyntaxError"),
            _ => None,
        }
    }

    /// `errorReference(error)` of `@codebot/user-errors` for this error.
    pub fn error_reference(&self) -> Option<String> {
        match self {
            Self::Api(api) => api.error_reference(),
            Self::Timeout => Some("error/TimeoutError".to_owned()),
            Self::Zod(text) => js::message_reference(text).or_else(|| Some("error/ZodError".to_owned())),
            Self::NetworkBlocked(text) | Self::Message(text) => js::message_reference(text),
            Self::Fetch(_) | Self::Syntax(_) => None,
            Self::Reported { reference, .. } => reference.clone(),
        }
    }

    /// The error the renderer gets: Electron's `withReference` text (`Error[ref:<reference>]: <message>`) through
    /// `data.reference`, and the name of a runtime error (`TypeError: fetch failed`) through `data.errorName`.
    pub fn to_rpc(&self) -> RpcError {
        let mut error = RpcError::internal(self.text());
        let mut data = Map::new();
        if let Some(name) = self.runtime_name() {
            data.insert("errorName".to_owned(), json!(name));
        } else if let Some(reference) = self.error_reference() {
            data.insert("reference".to_owned(), json!(reference));
        }
        if let Self::Api(api) = self {
            data.insert("status".to_owned(), json!(api.status));
            data.insert("code".to_owned(), json!(api.code));
        }
        if !data.is_empty() {
            error.data = Some(Value::Object(data));
        }
        error
    }
}

impl From<ApiError> for AuthError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

/// `authApiIssue(error)`: `{ code, message, retryAfterSeconds?, reference? }`.
pub fn auth_api_issue(error: &ApiError) -> Value {
    let mut issue = Map::new();
    issue.insert("code".to_owned(), json!(error.code));
    issue.insert("message".to_owned(), json!(error.message));
    if let Some(seconds) = error.retry_after_seconds {
        issue.insert("retryAfterSeconds".to_owned(), js::number(seconds));
    }
    if let Some(reference) = error.issue_reference() {
        issue.insert("reference".to_owned(), json!(reference));
    }
    Value::Object(issue)
}

/// `centralAuthIssue(error, fallbackCode, fallbackMessage)`.
pub fn central_auth_issue(error: &AuthError, fallback_code: &str) -> Value {
    match error {
        AuthError::NetworkBlocked(text) => json!({ "code": "network_blocked", "message": text }),
        AuthError::Api(api) => auth_api_issue(api),
        other => json!({ "code": fallback_code, "message": other.text() }),
    }
}

/// `serviceUnavailableText(error)`: the text and reference of the unavailable state.
pub fn service_unavailable_text(error: &AuthError) -> (String, Option<String>) {
    match error {
        AuthError::Api(api) => (texts::service_status(api.status), api.issue_reference()),
        AuthError::Timeout => (texts::SERVICE_TIMEOUT.to_owned(), Some("auth/timeout".to_owned())),
        AuthError::Fetch(code) => {
            let errno = code.as_deref().filter(|code| is_errno_like(code));
            (texts::SERVICE_UNREACHABLE.to_owned(), js::reference_from(&["auth", "network", errno.unwrap_or("")]))
        }
        AuthError::Syntax(_)
        | AuthError::Message(_)
        | AuthError::Zod(_)
        | AuthError::NetworkBlocked(_)
        | AuthError::Reported { .. } => {
            (texts::SERVICE_UNAVAILABLE.to_owned(), Some("auth/unavailable".to_owned()))
        }
    }
}

/// `/^E[A-Z0-9_]+$/u`.
fn is_errno_like(code: &str) -> bool {
    code.len() > 1 && code.starts_with('E') && code[1..].chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_errors_carry_the_http_reference() {
        let error = AuthError::Api(ApiError::sign_in_required());
        let rpc = error.to_rpc();
        assert_eq!(rpc.message, texts::SIGN_IN_REQUIRED);
        assert_eq!(rpc.data.unwrap()["reference"], "http/401/unauthorized");
        let mut own = ApiError::new(409, "conflict here", "x");
        assert_eq!(own.error_reference().as_deref(), Some("http/409"));
        own.reference = Some("auth/own".into());
        assert_eq!(own.error_reference().as_deref(), Some("auth/own"));
    }

    #[test]
    fn runtime_errors_keep_their_name_and_no_reference() {
        let rpc = AuthError::Fetch(Some("ERR_CONNECTION_REFUSED".into())).to_rpc();
        assert_eq!(rpc.message, "fetch failed");
        assert_eq!(rpc.data.unwrap(), json!({ "errorName": "TypeError" }));
        let timeout = AuthError::Timeout.to_rpc();
        assert_eq!(timeout.message, TIMEOUT_MESSAGE);
        assert_eq!(timeout.data.unwrap()["reference"], "error/TimeoutError");
        assert!(AuthError::message("Invalid id.").to_rpc().data.is_none());
    }

    #[test]
    fn unavailable_texts_follow_the_cause() {
        let (text, reference) = service_unavailable_text(&AuthError::Fetch(Some("ERR_CONNECTION_REFUSED".into())));
        assert_eq!(text, texts::SERVICE_UNREACHABLE);
        assert_eq!(reference.as_deref(), Some("auth/network/ERR_CONNECTION_REFUSED"));
        assert_eq!(service_unavailable_text(&AuthError::Fetch(None)).1.as_deref(), Some("auth/network"));
        let mut api = ApiError::new(503, "auth_api_error", texts::SERVICE_ERROR);
        api.retry_after_seconds = Some(5.0);
        assert_eq!(
            service_unavailable_text(&AuthError::Api(api)),
            (texts::service_status(503), Some("auth/http/503/auth_api_error".to_owned()))
        );
        assert_eq!(service_unavailable_text(&AuthError::Timeout).1.as_deref(), Some("auth/timeout"));
    }
}
