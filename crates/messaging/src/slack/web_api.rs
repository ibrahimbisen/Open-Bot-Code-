//! The Slack Web API client (`slack-web-api.ts`): form-encoded calls with the bot token, a wait and retry on
//! HTTP 429, auth errors turned into `invalid_token`, and uploads and downloads only to and from trusted hosts.
use crate::http::{FileFetch, HttpBody, HttpClient, HttpError, HttpRequest, HttpResponse, Method};
use crate::types::{AdapterError, AdapterResult, ConnectionState};
use serde_json::{Map, Value};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

pub const SLACK_API_ORIGIN: &str = "https://slack.com";
const AUTH_ERRORS: [&str; 5] = [
    "invalid_auth",
    "not_authed",
    "token_revoked",
    "token_expired",
    "account_inactive",
];
pub const RATE_LIMIT_RETRIES: u32 = 3;
const RATE_LIMIT_NOTICE_MS: u64 = 5_000;
const REDIRECT_LIMIT: usize = 3;
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(120);

pub type Delay = Arc<dyn Fn(u64) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

pub fn slack_error(method: &str, code: &str) -> AdapterError {
    AdapterError::Slack {
        method: method.to_string(),
        code: code.to_string(),
    }
}

pub struct SlackWebApi {
    token: String,
    origin: String,
    http: HttpClient,
    rate_limited: Arc<dyn Fn(String) + Send + Sync>,
    delay: Option<Delay>,
}

pub struct AuthTest {
    pub payload: Map<String, Value>,
    pub scopes: Vec<String>,
}

fn transport(error: HttpError) -> AdapterError {
    AdapterError::other(error.to_string())
}

/// The transport failure (`transport`) behind an error of this client: Slack was not reached, or did not answer in
/// time (offline, DNS, a refused connection, a proxy, a timeout), so nothing is known about the token. `None` for an
/// answer of Slack.
pub fn transport_failure(error: &AdapterError) -> Option<HttpError> {
    let AdapterError::Other(detail) = error else {
        return None;
    };
    if *detail == HttpError::Timeout.to_string() {
        return Some(HttpError::Timeout);
    }
    let prefix = HttpError::Transport(String::new()).to_string();
    detail
        .strip_prefix(&prefix)
        .map(|cause| HttpError::Transport(cause.to_string()))
}

impl SlackWebApi {
    pub fn new(
        token: &str,
        origin: Option<&str>,
        rate_limited: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Self {
        Self {
            token: token.to_string(),
            origin: origin
                .unwrap_or(SLACK_API_ORIGIN)
                .trim_end_matches('/')
                .to_string(),
            http: HttpClient::new(),
            rate_limited,
            delay: None,
        }
    }

    /// Replaces the wait of the 429 retry (tests do not want to sleep).
    pub fn with_delay(mut self, delay: Delay) -> Self {
        self.delay = Some(delay);
        self
    }

    pub async fn call(
        &self,
        method: &str,
        params: Value,
        retries: Option<u32>,
    ) -> AdapterResult<Map<String, Value>> {
        let (payload, _) = self
            .send(method, form(&params), retries.unwrap_or(RATE_LIMIT_RETRIES))
            .await?;
        Ok(payload)
    }

    pub async fn auth_test(&self) -> AdapterResult<AuthTest> {
        let (payload, response) = self
            .send("auth.test", Vec::new(), RATE_LIMIT_RETRIES)
            .await?;
        let scopes = response
            .header("x-oauth-scopes")
            .unwrap_or("")
            .split(',')
            .map(|s| crate::js::js_trim(s).to_string())
            .filter(|s| !s.is_empty())
            .collect();
        Ok(AuthTest { payload, scopes })
    }

    async fn send(
        &self,
        method: &str,
        body: Vec<(String, String)>,
        retries: u32,
    ) -> AdapterResult<(Map<String, Value>, HttpResponse)> {
        let mut attempt = 0u32;
        loop {
            let mut request =
                HttpRequest::new(Method::Post, format!("{}/api/{method}", self.origin))
                    .timeout(CALL_TIMEOUT)
                    .body(HttpBody::Form(body.clone()));
            if !self.token.is_empty() {
                request = request.header("Authorization", format!("Bearer {}", self.token));
            }
            let response = self.http.send(request).await.map_err(transport)?;
            if response.status == 429 && attempt < retries {
                let seconds = response
                    .header("retry-after")
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .unwrap_or(1.0);
                let wait_ms = (seconds.max(1.0) * 1000.0) as u64;
                if wait_ms > RATE_LIMIT_NOTICE_MS {
                    (self.rate_limited)(crate::js::iso_from_ms(
                        crate::js::now_ms() + wait_ms as i64,
                    ));
                }
                match &self.delay {
                    Some(delay) => delay(wait_ms).await,
                    None => tokio::time::sleep(Duration::from_millis(wait_ms)).await,
                }
                attempt += 1;
                continue;
            }
            let payload = payload(method, &response)?;
            return Ok((payload, response));
        }
    }

    /// Posts the bytes of a file to the one-time URL that `files.getUploadURLExternal` gave.
    pub async fn upload_bytes(
        &self,
        upload_url: &str,
        bytes: Vec<u8>,
        mime_type: &str,
    ) -> AdapterResult<()> {
        if !self.trusted(upload_url) {
            return Err(slack_error("files.upload", "untrusted_upload_url"));
        }
        let content_type = if mime_type.is_empty() {
            "application/octet-stream"
        } else {
            mime_type
        };
        let request = HttpRequest::new(Method::Post, upload_url)
            .timeout(TRANSFER_TIMEOUT)
            .body(HttpBody::Bytes {
                data: bytes,
                content_type: content_type.to_string(),
            });
        let response = self.http.send(request).await.map_err(transport)?;
        if (200..300).contains(&response.status) {
            Ok(())
        } else {
            Err(slack_error(
                "files.upload",
                &format!("http_{}", response.status),
            ))
        }
    }

    /// Downloads a file the bot may read. Each hop (3 at most) must be a trusted URL; the token goes only there.
    pub async fn download(
        &self,
        url: &str,
        destination: &Path,
        max_bytes: u64,
    ) -> AdapterResult<()> {
        let mut current = url.to_string();
        let mut redirects = 0usize;
        loop {
            if !self.trusted(&current) {
                return Err(slack_error("files.download", "untrusted_file_url"));
            }
            let headers = vec![(
                "Authorization".to_string(),
                format!("Bearer {}", self.token),
            )];
            match self
                .http
                .fetch_to_file(&current, headers, destination, max_bytes, TRANSFER_TIMEOUT)
                .await
                .map_err(transport)?
            {
                FileFetch::Done => return Ok(()),
                FileFetch::TooLarge => return Err(slack_error("files.download", "too_large")),
                FileFetch::Status(status) => {
                    return Err(slack_error("files.download", &format!("http_{status}")));
                }
                FileFetch::Redirect(location) => {
                    if redirects >= REDIRECT_LIMIT {
                        return Err(slack_error("files.download", "redirect"));
                    }
                    redirects += 1;
                    let base = url::Url::parse(&current)
                        .map_err(|_| slack_error("files.download", "redirect"))?;
                    current = base
                        .join(&location)
                        .map_err(|_| slack_error("files.download", "redirect"))?
                        .to_string();
                }
            }
        }
    }

    fn trusted(&self, value: &str) -> bool {
        let Ok(url) = url::Url::parse(value) else {
            return false;
        };
        if self.origin != SLACK_API_ORIGIN {
            return url::Url::parse(&self.origin).is_ok_and(|own| own.origin() == url.origin());
        }
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|host| host == "slack.com" || host.ends_with(".slack.com"))
    }
}

/// `URLSearchParams` of the TypeScript: strings as they are, other values as JSON, null and missing skipped.
fn form(params: &Value) -> Vec<(String, String)> {
    params
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, value)| !value.is_null())
        .map(|(key, value)| {
            (
                key.clone(),
                value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_string),
            )
        })
        .collect()
}

fn payload(method: &str, response: &HttpResponse) -> AdapterResult<Map<String, Value>> {
    let Some(Value::Object(payload)) = response.json() else {
        return Err(slack_error(method, &format!("http_{}", response.status)));
    };
    if payload.get("ok") != Some(&Value::Bool(true)) {
        let code = payload
            .get("error")
            .and_then(Value::as_str)
            .map_or_else(|| format!("http_{}", response.status), str::to_string);
        return Err(if AUTH_ERRORS.contains(&code.as_str()) {
            AdapterError::Connection(ConnectionState::InvalidToken)
        } else {
            slack_error(method, &code)
        });
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn form_encodes_like_url_search_params() {
        let pairs = form(&json!({"a": "x", "b": 5, "c": true, "d": null, "e": [{"id": "F1"}]}));
        assert_eq!(
            pairs,
            vec![
                ("a".to_string(), "x".to_string()),
                ("b".to_string(), "5".to_string()),
                ("c".to_string(), "true".to_string()),
                ("e".to_string(), r#"[{"id":"F1"}]"#.to_string()),
            ]
        );
    }

    #[test]
    fn transport_failures_are_told_apart_from_answers_of_slack() {
        assert_eq!(
            transport_failure(&transport(HttpError::Timeout)),
            Some(HttpError::Timeout)
        );
        let refused = HttpError::Transport("io: Connection refused (os error 61)".into());
        assert_eq!(
            transport_failure(&transport(refused.clone())),
            Some(refused)
        );
        for answered in [
            slack_error("auth.test", "invalid_auth"),
            slack_error("auth.test", "http_502"),
            AdapterError::Connection(ConnectionState::InvalidToken),
            AdapterError::other("the request timed out later"),
            AdapterError::other("unreachable"),
        ] {
            assert_eq!(transport_failure(&answered), None, "{answered:?}");
        }
    }

    #[test]
    fn trusted_hosts() {
        let api = SlackWebApi::new("t", None, Arc::new(|_| {}));
        assert!(api.trusted("https://files.slack.com/x") && api.trusted("https://slack.com/x"));
        assert!(
            !api.trusted("http://files.slack.com/x")
                && !api.trusted("https://evilslack.com/x")
                && !api.trusted("https://slack.com.evil.io/x")
        );
        let local = SlackWebApi::new("t", Some("http://127.0.0.1:9"), Arc::new(|_| {}));
        assert!(local.trusted("http://127.0.0.1:9/f") && !local.trusted("http://127.0.0.1:10/f"));
    }
}
