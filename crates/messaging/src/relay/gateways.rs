//! The platform access of the relay ingress: the Telegram Bot API calls over the socket and the Telegram files over
//! HTTP (`telegram-files.ts`), and the Discord API proxy (`SignalIngress.discord`).
use super::ingress::{Inner, relay_unavailable, telegram_unavailable};
use super::protocol::{self, TelegramAnswer};
use crate::discord::api::{
    DiscordApi, DiscordApiRequest, DiscordUploadFile, decode_discord_api_error,
};
use crate::http::{FileFetch, HttpBody, HttpRequest, Method, MultipartFile, multipart};
use crate::telegram::gateway::{TELEGRAM_FILE_BYTES_LIMIT, TelegramCallResult, TelegramGateway};
use crate::types::{AdapterError, AdapterResult};
use async_trait::async_trait;
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;

/// `REQUEST_TIMEOUT_MS` of `telegram-files.ts`.
const FILES_TIMEOUT: Duration = Duration::from_secs(60);

/// `encodeURIComponent`.
fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn telegram_error(error_code: i64, description: &str) -> AdapterError {
    AdapterError::Telegram {
        error_code,
        description: description.to_string(),
        retry_after: None,
    }
}

fn discord_error(op: &str, code: &str, retry_after_ms: Option<u64>) -> AdapterError {
    AdapterError::Discord {
        op: op.to_string(),
        code: code.to_string(),
        retry_after_ms,
    }
}

/// A JSON number as an integer (`isNumber`; a fraction is cut off).
fn number(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    value
        .as_i64()
        .or_else(|| value.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
}

/// `TelegramGateway` of `SignalIngress`.
pub struct RelayTelegram {
    inner: Arc<Inner>,
}

impl RelayTelegram {
    pub(super) fn new(inner: Arc<Inner>) -> Self {
        Self { inner }
    }

    fn origin(&self) -> AdapterResult<String> {
        self.inner
            .lock()
            .signal_origin
            .clone()
            .ok_or_else(telegram_unavailable)
    }
}

/// Forgets a Telegram call when it ends, also when the caller stops waiting.
struct PendingCall<'a> {
    inner: &'a Inner,
    request_id: String,
}

impl Drop for PendingCall<'_> {
    fn drop(&mut self) {
        self.inner.lock().telegram_calls.remove(&self.request_id);
    }
}

#[async_trait]
impl TelegramGateway for RelayTelegram {
    fn available(&self) -> bool {
        self.inner.telegram_available()
    }

    async fn call(
        &self,
        bot_id: &str,
        method: &str,
        params: Value,
    ) -> AdapterResult<TelegramCallResult> {
        self.inner.telegram_ready().await?;
        let request_id = uuid::Uuid::new_v4().simple().to_string();
        let (answer, answered) = oneshot::channel();
        let socket = {
            let mut shared = self.inner.lock();
            let socket = shared
                .socket
                .clone()
                .filter(|socket| socket.is_open())
                .ok_or_else(telegram_unavailable)?;
            shared.telegram_calls.insert(request_id.clone(), answer);
            socket
        };
        let _pending = PendingCall {
            inner: &self.inner,
            request_id: request_id.clone(),
        };
        socket.send(protocol::telegram_call(
            &request_id,
            bot_id,
            method,
            &params,
        ));
        let answer =
            match tokio::time::timeout(self.inner.timings.telegram_call_timeout, answered).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(_)) => relay_unavailable(),
                Err(_) => TelegramAnswer::Failed {
                    error_code: 504,
                    description: "timeout".into(),
                    retry_after: None,
                },
            };
        match answer {
            TelegramAnswer::Done(result) => Ok(result),
            TelegramAnswer::Failed {
                error_code,
                description,
                retry_after,
            } => Err(AdapterError::Telegram {
                error_code,
                description,
                retry_after,
            }),
        }
    }

    /// `downloadTelegramFile`.
    async fn download(
        &self,
        file_token: &str,
        destination: &Path,
        max_bytes: u64,
    ) -> AdapterResult<()> {
        let origin = self.origin()?;
        let limit = max_bytes.min(TELEGRAM_FILE_BYTES_LIMIT);
        let url = format!(
            "{origin}{}/{}",
            protocol::TELEGRAM_FILES_PATH,
            encode_uri_component(file_token)
        );
        match self
            .inner
            .http
            .fetch_to_file(&url, Vec::new(), destination, limit, FILES_TIMEOUT)
            .await
        {
            Ok(FileFetch::Done) => Ok(()),
            Ok(FileFetch::TooLarge) => Err(telegram_error(413, "file_too_large")),
            Ok(FileFetch::Status(status)) => {
                Err(telegram_error(i64::from(status), "file_unavailable"))
            }
            Ok(FileFetch::Redirect(_)) => Err(AdapterError::other(
                "The Telegram file did not download: the relay answered with a redirect.",
            )),
            Err(error) => Err(AdapterError::other(format!(
                "The Telegram file did not download: {error}"
            ))),
        }
    }

    /// `uploadTelegramFile`.
    async fn upload(&self, upload_token: &str, path: &Path) -> AdapterResult<i64> {
        let origin = self.origin()?;
        let bytes = tokio::fs::read(path).await.map_err(|error| {
            AdapterError::other(format!("The file for Telegram could not be read: {error}"))
        })?;
        if bytes.is_empty() || bytes.len() as u64 > TELEGRAM_FILE_BYTES_LIMIT {
            return Err(telegram_error(413, "file_too_large"));
        }
        let url = format!(
            "{origin}{}/{}",
            protocol::TELEGRAM_UPLOADS_PATH,
            encode_uri_component(upload_token)
        );
        let request = HttpRequest::new(Method::Post, url)
            .body(HttpBody::Bytes {
                data: bytes,
                content_type: "application/octet-stream".into(),
            })
            .timeout(FILES_TIMEOUT);
        let response = self.inner.http.send(request).await.map_err(|error| {
            AdapterError::other(format!("The file did not reach Telegram: {error}"))
        })?;
        if (300..400).contains(&response.status) {
            return Err(AdapterError::other(
                "The file did not reach Telegram: the relay answered with a redirect.",
            ));
        }
        let status = i64::from(response.status);
        let Some(Value::Object(answer)) = response.json() else {
            return Err(telegram_error(status, "upload_failed"));
        };
        if answer.get("ok") == Some(&Value::Bool(true))
            && let Some(message_id) = number(answer.get("messageId"))
        {
            return Ok(message_id);
        }
        Err(AdapterError::Telegram {
            error_code: number(answer.get("errorCode")).unwrap_or(status),
            description: answer
                .get("description")
                .and_then(Value::as_str)
                .map_or_else(
                    || "upload_failed".to_string(),
                    |text| protocol::clip_utf16(text, 256),
                ),
            retry_after: answer
                .get("retryAfter")
                .and_then(Value::as_f64)
                .filter(|seconds| *seconds >= 0.0)
                .map(|seconds| seconds as u64),
        })
    }
}

/// The Discord API proxy of the relay (`SignalIngress.discord`): one POST per request, with the session token the
/// socket got.
pub struct RelayDiscord {
    inner: Arc<Inner>,
}

impl RelayDiscord {
    pub(super) fn new(inner: Arc<Inner>) -> Self {
        Self { inner }
    }
}

#[async_trait]
impl DiscordApi for RelayDiscord {
    async fn call(
        &self,
        request: DiscordApiRequest,
        file: Option<DiscordUploadFile>,
    ) -> AdapterResult<Value> {
        let op = request.op();
        let session = tokio::time::timeout(
            self.inner.timings.discord_session_wait,
            self.inner.await_session(),
        )
        .await
        .ok()
        .flatten();
        let Some(session) = session else {
            return Err(discord_error(op, "unavailable", None));
        };
        let json = serde_json::to_string(&request).unwrap_or_else(|_| "{}".into());
        let body = match &file {
            None => HttpBody::Bytes {
                data: json.into_bytes(),
                content_type: "application/json".into(),
            },
            Some(file) => {
                let (content_type, data) = multipart(
                    &[("request", json.as_str())],
                    Some(MultipartFile {
                        field: "file",
                        name: "file",
                        mime_type: &file.mime_type,
                        bytes: &file.bytes,
                    }),
                );
                HttpBody::Bytes { data, content_type }
            }
        };
        let http = HttpRequest::new(Method::Post, session.url.clone())
            .header("authorization", format!("Bearer {}", session.token))
            .body(body)
            .timeout(self.inner.timings.discord_call_timeout);
        let response = match self.inner.http.send(http).await {
            Ok(response) if !(300..400).contains(&response.status) => response,
            _ => return Err(discord_error(op, "unreachable", None)),
        };
        if (200..300).contains(&response.status) {
            return serde_json::from_slice(&response.body)
                .map_err(|_| discord_error(op, "invalid_answer", None));
        }
        let refused = response.json().as_ref().and_then(decode_discord_api_error);
        if refused
            .as_ref()
            .is_some_and(|refused| refused.code == "unknown_guild")
        {
            let remaining = {
                let shared = self.inner.lock();
                let same_session = shared
                    .discord_session
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &session));
                match &shared.discord_guilds {
                    Some(guilds) if same_session && guilds.contains(request.guild_id()) => Some(
                        guilds
                            .iter()
                            .filter(|guild| guild.as_str() != request.guild_id())
                            .cloned()
                            .collect(),
                    ),
                    _ => None,
                }
            };
            if let Some(remaining) = remaining {
                self.inner.set_discord_guilds(remaining);
            }
        }
        Err(match refused {
            Some(refused) => discord_error(op, &refused.code, refused.retry_after_ms),
            None => discord_error(op, &format!("http_{}", response.status), None),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_components() {
        assert_eq!(encode_uri_component("a b/c?d=é"), "a%20b%2Fc%3Fd%3D%C3%A9");
        assert_eq!(encode_uri_component("A-z_0.!~*'()"), "A-z_0.!~*'()");
    }
}
