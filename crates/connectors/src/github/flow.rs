use super::http::{HttpError, HttpRequest, SharedHttp};
use crate::text::{text, text_with};
use serde_json::{Map, Value};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
pub const ACCESS_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const SLOW_DOWN_MS: f64 = 5_000.0;
pub const ABORTED: &str = "This operation was aborted";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Denied,
    Expired,
    DeviceFlowDisabled,
    ClientUnknown,
    RefreshRejected,
    Unreachable,
    Unexpected,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GitHubError {
    Flow { failure: Failure, message: String },
    Aborted,
    Other(String),
}

impl GitHubError {
    pub fn message(&self) -> String {
        match self {
            Self::Flow { message, .. } | Self::Other(message) => message.clone(),
            Self::Aborted => ABORTED.to_owned(),
        }
    }

    pub fn is_flow(&self) -> bool {
        matches!(self, Self::Flow { .. })
    }

    pub fn failure(&self) -> Option<Failure> {
        match self {
            Self::Flow { failure, .. } => Some(*failure),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_at: f64,
    pub interval_ms: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TokenSet {
    pub access_token: String,
    pub access_token_expires_at: Option<f64>,
    pub refresh_token: Option<String>,
    pub refresh_token_expires_at: Option<f64>,
}

#[derive(Debug, Default, Clone, PartialEq)]
struct OAuthAnswer {
    error: Option<String>,
    error_description: Option<String>,
    device_code: Option<String>,
    user_code: Option<String>,
    verification_uri: Option<String>,
    expires_in: Option<f64>,
    interval: Option<f64>,
    access_token: Option<String>,
    refresh_token: Option<String>,
    refresh_token_expires_in: Option<f64>,
}

fn answer_text(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).and_then(Value::as_str).filter(|value| !value.is_empty()).map(str::to_owned)
}

fn answer_count(map: &Map<String, Value>, key: &str) -> Option<f64> {
    match map.get(key)? {
        Value::Number(number) => number.as_f64().filter(|value| value.is_finite()),
        Value::String(text) if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) => text.parse::<f64>().ok(),
        _ => None,
    }
}

fn oauth_answer(value: &Value) -> Option<OAuthAnswer> {
    let map = value.as_object()?;
    Some(OAuthAnswer {
        error: answer_text(map, "error"),
        error_description: answer_text(map, "error_description"),
        device_code: answer_text(map, "device_code"),
        user_code: answer_text(map, "user_code"),
        verification_uri: answer_text(map, "verification_uri"),
        expires_in: answer_count(map, "expires_in"),
        interval: answer_count(map, "interval"),
        access_token: answer_text(map, "access_token"),
        refresh_token: answer_text(map, "refresh_token"),
        refresh_token_expires_in: answer_count(map, "refresh_token_expires_in"),
    })
}

pub fn flow_error(failure: Failure, message: String) -> GitHubError {
    GitHubError::Flow { failure, message }
}

pub fn unexpected(detail: &str) -> GitHubError {
    flow_error(Failure::Unexpected, text_with("error.connector.githubUnexpected", &[("detail", detail)]))
}

pub fn unreachable(error: &HttpError) -> GitHubError {
    match error {
        HttpError::Offline => flow_error(Failure::Unreachable, text("error.connector.githubOffline")),
        HttpError::Failed(detail) => flow_error(Failure::Unreachable, text_with("error.connector.githubUnreachable", &[("detail", detail)])),
        HttpError::Aborted => flow_error(Failure::Unreachable, text_with("error.connector.githubUnreachable", &[("detail", ABORTED)])),
    }
}

fn answer_error(code: &str, answer: Option<&OAuthAnswer>) -> GitHubError {
    match code {
        "access_denied" => flow_error(Failure::Denied, text("error.connector.githubDenied")),
        "expired_token" | "token_expired" => flow_error(Failure::Expired, text("error.connector.githubCodeExpired")),
        "device_flow_disabled" => flow_error(Failure::DeviceFlowDisabled, text("error.connector.githubDeviceFlowDisabled")),
        "incorrect_client_credentials" | "unauthorized_client" => flow_error(Failure::ClientUnknown, text("error.connector.githubClientUnknown")),
        "bad_refresh_token" => flow_error(Failure::RefreshRejected, text("error.connector.githubExpired")),
        _ => {
            let parts: Vec<&str> =
                [Some(code), answer.and_then(|answer| answer.error_description.as_deref())].into_iter().flatten().filter(|part| !part.is_empty()).collect();
            unexpected(&parts.join(": "))
        }
    }
}

fn form(fields: &[(&str, &str)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in fields {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

async fn post_form(http: &SharedHttp, url: &str, fields: &[(&str, &str)], signal: Option<&CancellationToken>) -> Result<OAuthAnswer, GitHubError> {
    let request = HttpRequest::new("POST", url)
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form(fields));
    let cancel = signal.cloned().unwrap_or_default();
    let response = match http.send(request, cancel).await {
        Ok(response) => response,
        Err(error) => {
            if signal.is_some_and(CancellationToken::is_cancelled) {
                return Err(GitHubError::Aborted);
            }
            return Err(unreachable(&error));
        }
    };
    let json = response.json().unwrap_or(Value::Null);
    oauth_answer(&json).ok_or_else(|| unexpected(&format!("HTTP {}", response.status)))
}

pub async fn request_device_code(http: &SharedHttp, client_id: &str, now: f64, signal: &CancellationToken) -> Result<DeviceCode, GitHubError> {
    let answer = post_form(http, DEVICE_CODE_URL, &[("client_id", client_id)], Some(signal)).await?;
    if let Some(code) = &answer.error {
        return Err(answer_error(code, Some(&answer)));
    }
    let (Some(device_code), Some(user_code), Some(verification_uri), Some(expires_in)) =
        (answer.device_code.clone(), answer.user_code.clone(), answer.verification_uri.clone(), answer.expires_in)
    else {
        return Err(unexpected("device code"));
    };
    if !verification_uri.starts_with("https://") {
        return Err(unexpected("device code"));
    }
    Ok(DeviceCode {
        device_code,
        user_code,
        verification_uri,
        expires_at: now + expires_in * 1_000.0,
        interval_ms: answer.interval.unwrap_or(5.0).max(1.0) * 1_000.0,
    })
}

fn token_set(answer: &OAuthAnswer, now: f64) -> Result<TokenSet, GitHubError> {
    let Some(access_token) = answer.access_token.clone() else {
        return Err(unexpected("token"));
    };
    Ok(TokenSet {
        access_token,
        access_token_expires_at: answer.expires_in.map(|seconds| now + seconds * 1_000.0),
        refresh_token: answer.refresh_token.clone(),
        refresh_token_expires_at: answer.refresh_token_expires_in.map(|seconds| now + seconds * 1_000.0),
    })
}

async fn wait(ms: f64, signal: &CancellationToken) -> Result<(), GitHubError> {
    if signal.is_cancelled() {
        return Err(GitHubError::Aborted);
    }
    let duration = Duration::from_secs_f64((ms.max(0.0)) / 1_000.0);
    tokio::select! {
        () = tokio::time::sleep(duration) => Ok(()),
        () = signal.cancelled() => Err(GitHubError::Aborted),
    }
}

pub async fn poll_device_token(
    http: &SharedHttp,
    client_id: &str,
    device: &DeviceCode,
    now: &(dyn Fn() -> f64 + Send + Sync),
    signal: &CancellationToken,
) -> Result<TokenSet, GitHubError> {
    let mut interval_ms = device.interval_ms;
    loop {
        wait(interval_ms, signal).await?;
        if now() >= device.expires_at {
            return Err(answer_error("expired_token", None));
        }
        let fields = [("client_id", client_id), ("device_code", device.device_code.as_str()), ("grant_type", DEVICE_GRANT)];
        let answer = match post_form(http, ACCESS_TOKEN_URL, &fields, Some(signal)).await {
            Ok(answer) => answer,
            Err(error) if error.failure() == Some(Failure::Unreachable) => continue,
            Err(error) => return Err(error),
        };
        match answer.error.as_deref() {
            Some("authorization_pending") => continue,
            Some("slow_down") => {
                interval_ms = match answer.interval {
                    None => interval_ms + SLOW_DOWN_MS,
                    Some(seconds) => (seconds * 1_000.0).max(interval_ms),
                };
                continue;
            }
            Some(code) => return Err(answer_error(code, Some(&answer))),
            None => return token_set(&answer, now()),
        }
    }
}

pub async fn refresh_token(http: &SharedHttp, client_id: &str, refresh_token: &str, now: &(dyn Fn() -> f64 + Send + Sync)) -> Result<TokenSet, GitHubError> {
    let fields = [("client_id", client_id), ("grant_type", "refresh_token"), ("refresh_token", refresh_token)];
    let answer = post_form(http, ACCESS_TOKEN_URL, &fields, None).await?;
    if let Some(code) = &answer.error {
        return Err(answer_error(code, Some(&answer)));
    }
    token_set(&answer, now())
}
