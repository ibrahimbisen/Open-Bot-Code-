//! `LocalServerMarketplace`: the child's marketplace and connect reads go to the desktop app, which makes them with its
//! account when it allows the path (`allowedMarketplaceRead` of `local-servers.ts`).
//!
//! Each request gets a new id, is written as one `CODEBOT_LOCAL_SERVER_REQUEST marketplace` line and waits 60 s for the
//! `marketplace` command with that id; an answer that comes later (or names no open request) is dropped. A method
//! other than GET and POST fails at once (no line). The answer's `error` fails the request with that text; a download
//! without `bytes` fails with `error.team.requestFailed`.
use crate::deferred::Deferred;
use crate::protocol::{
    MARKETPLACE_TIMEOUT, MarketplaceAnswer, MarketplaceRequest, TEXT_REQUEST_FAILED, format_marketplace_request,
};
use codebot_app_services::{AuthRequest, ServiceError};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

type Answer = Result<MarketplaceAnswer, ServiceError>;

/// `requestFailed()`: `error.team.requestFailed`.
pub fn request_failed() -> ServiceError {
    ServiceError::new(TEXT_REQUEST_FAILED)
}

pub struct ChildMarketplace {
    write: Box<dyn Fn(String) + Send + Sync>,
    pending: Mutex<HashMap<String, Arc<Deferred<Answer>>>>,
    timeout: Duration,
}

/// The `ensuring` of `#ask`: the id is forgotten when the wait ends in any way.
struct Forget<'a> {
    marketplace: &'a ChildMarketplace,
    id: &'a str,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        self.marketplace.pending.lock().unwrap_or_else(PoisonError::into_inner).remove(self.id);
    }
}

impl ChildMarketplace {
    /// `new LocalServerMarketplace(write, resolveApiUrl)`: `write` writes a line to the desktop app. (`resolveApiUrl` is
    /// the child's own account: `codebot_app_services::parent::ParentSession`.)
    pub fn new(write: impl Fn(String) + Send + Sync + 'static) -> Self {
        Self::with_timeout(write, MARKETPLACE_TIMEOUT)
    }

    /// The same with another time limit (tests).
    pub fn with_timeout(write: impl Fn(String) + Send + Sync + 'static, timeout: Duration) -> Self {
        Self { write: Box::new(write), pending: Mutex::new(HashMap::new()), timeout }
    }

    /// `requestAuthorized(path, init, decoder)`: the answer's `value` (absent: `null`; the caller decodes it).
    pub async fn request_authorized(&self, path: &str, init: &AuthRequest) -> Result<Value, ServiceError> {
        let method = if init.method.is_empty() { "GET" } else { init.method.as_str() };
        let answer = self.ask(path, method, init.body.clone(), false).await?;
        Ok(answer.value.unwrap_or(Value::Null))
    }

    /// `downloadAuthorized(path)`: the answer's `bytes`, decoded like `Buffer.from(bytes, "base64")`.
    pub async fn download_authorized(&self, path: &str) -> Result<Vec<u8>, ServiceError> {
        let answer = self.ask(path, "GET", None, true).await?;
        answer.bytes.map(|bytes| node_base64_decode(&bytes)).ok_or_else(request_failed)
    }

    /// `answer(answer)`: false when no request with that id is open.
    pub fn answer(&self, answer: MarketplaceAnswer) -> bool {
        let Some(open) = self.pending.lock().unwrap_or_else(PoisonError::into_inner).remove(&answer.id) else {
            return false;
        };
        open.done(match answer.error.clone() {
            None => Ok(answer),
            Some(error) => Err(ServiceError::new(error)),
        });
        true
    }

    /// `#ask(path, init, download)`. `body` is sent only when the request has a text body (`typeof init.body ===
    /// "string"`; a form is not).
    async fn ask(&self, path: &str, method: &str, body: Option<String>, download: bool) -> Answer {
        if method != "GET" && method != "POST" {
            return Err(request_failed());
        }
        let id = uuid::Uuid::new_v4().to_string();
        let open = Deferred::new();
        self.pending.lock().unwrap_or_else(PoisonError::into_inner).insert(id.clone(), Arc::clone(&open));
        let _forget = Forget { marketplace: self, id: &id };
        let request = MarketplaceRequest { id: id.clone(), method: method.to_owned(), path: path.to_owned(), download, body };
        (self.write)(format_marketplace_request(&request));
        match tokio::time::timeout(self.timeout, open.wait()).await {
            Ok(answer) => answer,
            Err(_) => Err(request_failed()),
        }
    }
}

/// `unbase64(c)` of Node: both alphabets (`+` and `-` are 62, `/` and `_` are 63); anything else is not a digit.
fn base64_digit(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

/// `Buffer.from(text, "base64")` of the Electron app's Node (`base64ByteLength`, then `base64_decode` of `nbytes`):
/// each UTF-16 unit counts as its low byte, units that are no base64 digit are skipped, both alphabets count, the
/// decoding stops at the first `=` where a digit is needed or at the end of the text, and the length is at most
/// `base64ByteLength` (three quarters of the length without up to two `=` at the end). A well-formed text decodes as
/// everywhere else. Recorded in Electron: `tests/fixtures/base64.json`.
pub fn node_base64_decode(text: &str) -> Vec<u8> {
    let source: Vec<u16> = text.encode_utf16().collect();
    let mut size = source.len();
    if size > 0 && source[size - 1] == u16::from(b'=') {
        size -= 1;
    }
    if size > 1 && source[size - 1] == u16::from(b'=') {
        size -= 1;
    }
    let capacity = (size * 3) >> 2;
    // `static_cast<uint8_t>(src[i])`.
    let low_byte = |unit: u16| unit.to_le_bytes()[0];
    let mut out = Vec::with_capacity(capacity);
    // The digits of the current group of four (Node reads whole groups while they are all digits, else one unit at a
    // time; both give the same bytes).
    let mut quad = [0u8; 4];
    let mut filled = 0;
    for unit in source {
        if out.len() >= capacity {
            break;
        }
        let byte = low_byte(unit);
        let Some(digit) = base64_digit(byte) else {
            if byte == b'=' {
                break;
            }
            continue;
        };
        quad[filled] = digit;
        filled += 1;
        match filled {
            2 => out.push((quad[0] << 2) | (quad[1] >> 4)),
            3 => out.push(((quad[1] & 0x0f) << 4) | (quad[2] >> 2)),
            4 => {
                out.push(((quad[2] & 0x03) << 6) | quad[3]);
                filled = 0;
            }
            _ => {}
        }
    }
    out.truncate(capacity);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{MARKETPLACE_REQUEST_PREFIX, parse_marketplace_request};
    use serde_json::json;

    fn recorded(timeout: Duration) -> (Arc<ChildMarketplace>, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&lines);
        let marketplace = ChildMarketplace::with_timeout(move |line| sink.lock().unwrap().push(line), timeout);
        (Arc::new(marketplace), lines)
    }

    async fn last_request(lines: &Mutex<Vec<String>>) -> MarketplaceRequest {
        for _ in 0..100 {
            if let Some(line) = lines.lock().unwrap().last().cloned() {
                assert!(line.starts_with(MARKETPLACE_REQUEST_PREFIX) && line.ends_with('\n'));
                return parse_marketplace_request(line.trim_end_matches('\n')).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no request line");
    }

    #[tokio::test]
    async fn a_request_is_answered_by_its_id() {
        let (marketplace, lines) = recorded(Duration::from_secs(5));
        let install = AuthRequest::json("POST", &json!({ "receiptId": "r1" }));
        let waiting = tokio::spawn({
            let marketplace = Arc::clone(&marketplace);
            async move { marketplace.request_authorized("/v1/skills/s1/install", &install).await }
        });
        let request = last_request(&lines).await;
        assert_eq!((request.method.as_str(), request.download), ("POST", false));
        assert_eq!(request.body.as_deref(), Some("{\"receiptId\":\"r1\"}"));
        let other = MarketplaceAnswer { id: "other".into(), value: None, bytes: None, error: None };
        assert!(!marketplace.answer(other));
        let answer = MarketplaceAnswer { id: request.id.clone(), value: Some(json!({ "ok": true })), bytes: None, error: None };
        assert!(marketplace.answer(answer.clone()));
        assert_eq!(waiting.await.unwrap(), Ok(json!({ "ok": true })));
        assert!(!marketplace.answer(answer), "an id is answered once");
    }

    #[tokio::test]
    async fn errors_time_limit_methods_and_downloads() {
        let (marketplace, lines) = recorded(Duration::from_millis(60));
        let mut put = AuthRequest::get();
        put.method = "PUT".into();
        assert_eq!(marketplace.request_authorized("/v1/x", &put).await, Err(request_failed()));
        let mut lower = AuthRequest::get();
        lower.method = "get".into();
        assert_eq!(marketplace.request_authorized("/v1/x", &lower).await, Err(request_failed()));
        assert!(lines.lock().unwrap().is_empty(), "no line for a refused method");
        assert_eq!(marketplace.request_authorized("/v1/x", &AuthRequest::default()).await, Err(request_failed()));
        let request = last_request(&lines).await;
        assert_eq!((request.method.as_str(), request.body), ("GET", None));
        assert!(!marketplace.answer(MarketplaceAnswer { id: request.id, value: None, bytes: None, error: None }));

        let (marketplace, lines) = recorded(Duration::from_secs(5));
        let waiting = tokio::spawn({
            let marketplace = Arc::clone(&marketplace);
            async move { marketplace.request_authorized("/v1/x", &AuthRequest::get()).await }
        });
        let request = last_request(&lines).await;
        marketplace.answer(MarketplaceAnswer {
            id: request.id,
            value: Some(json!(1)),
            bytes: None,
            error: Some("The account said no.".into()),
        });
        assert_eq!(waiting.await.unwrap(), Err(ServiceError::new("The account said no.")));

        let download = tokio::spawn({
            let marketplace = Arc::clone(&marketplace);
            async move { marketplace.download_authorized("/v1/skills/s1/content").await }
        });
        let request = {
            for _ in 0..100 {
                if lines.lock().unwrap().len() == 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            last_request(&lines).await
        };
        assert!(request.download);
        marketplace.answer(MarketplaceAnswer { id: request.id, value: None, bytes: Some("aGk=".into()), error: None });
        assert_eq!(download.await.unwrap(), Ok(b"hi".to_vec()));

        let missing = tokio::spawn({
            let marketplace = Arc::clone(&marketplace);
            async move { marketplace.download_authorized("/v1/skills/s1/content").await }
        });
        for _ in 0..100 {
            if lines.lock().unwrap().len() == 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let request = last_request(&lines).await;
        marketplace.answer(MarketplaceAnswer { id: request.id, value: Some(json!("x")), bytes: None, error: None });
        assert_eq!(missing.await.unwrap(), Err(request_failed()));
    }

    #[test]
    fn base64_like_node() {
        for (text, bytes) in [
            ("", &b""[..]),
            ("a", b""),
            ("aGk=", b"hi"),
            ("aGk", b"hi"),
            ("aGVsbG8gd29ybGQ=", b"hello world"),
            ("aGVs bG8\n", b"hello"),
            ("-_-_", b"\xfb\xff\xbf"),
            ("+/+/", b"\xfb\xff\xbf"),
            ("YQ==YQ==", b"a"),
        ] {
            assert_eq!(node_base64_decode(text), bytes, "{text:?}");
        }
    }
}
