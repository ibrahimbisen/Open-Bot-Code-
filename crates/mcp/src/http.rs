//! `StreamableHTTPClientTransport` of `@modelcontextprotocol/sdk/client/streamableHttp.js` (1.32.1), with the redirect
//! rules of `shared/transport.js` (`fetchWithinOrigin`: a redirect is followed only within the origin, or from `http:`
//! to `https:` on the same host, at most 5 times; a POST only on 307 and 308).
//!
//! Each message is a POST (`content-type: application/json`, `accept: application/json, text/event-stream`, the
//! session id and protocol version once known, then the server's own headers). A JSON answer is read at once; an event
//! stream is read in the background. After `notifications/initialized` a GET opens the server's own event stream (405:
//! the server has none). With a sign-in, a 401 runs the sign-in once and sends again, and a 403 with
//! `insufficient_scope` asks for the scope once.
use crate::client::{Events, Transport, TransportEvent};
use crate::fetch::{FetchRequest, FetchResponse, Redirect, SharedFetch};
use crate::js::JsRecord;
use crate::schema::is_jsonrpc_message;
use crate::sse::{SseItem, SseParser, Utf8Stream};
use crate::{BoxFuture, Failure};
use serde_json::Value;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// `MAX_REDIRECTS` of `shared/transport.js`.
const MAX_REDIRECTS: usize = 5;
const REDIRECT_STATUSES: [u16; 5] = [301, 302, 303, 307, 308];

/// `DEFAULT_STREAMABLE_HTTP_RECONNECTION_OPTIONS`.
const INITIAL_RECONNECTION_DELAY: f64 = 1_000.0;
const MAX_RECONNECTION_DELAY: f64 = 30_000.0;
const RECONNECTION_GROW_FACTOR: f64 = 1.5;
const MAX_RETRIES: u32 = 2;

/// One call of the SDK's `auth(provider, { serverUrl, resourceMetadataUrl, scope, fetchFn })`.
pub struct AuthCall<'a> {
    pub server_url: &'a str,
    pub resource_metadata_url: Option<String>,
    pub scope: Option<String>,
    pub fetch: SharedFetch,
}

/// The `authProvider` of the transport: its tokens, and `auth()` with it (`true` for `AUTHORIZED`).
pub trait HttpAuth: Send + Sync {
    fn access_token(&self) -> BoxFuture<'_, Option<String>>;
    fn authorize<'a>(&'a self, call: AuthCall<'a>) -> BoxFuture<'a, Result<bool, Failure>>;
}

/// `isWithinOrigin(from, to)`.
pub fn is_within_origin(from: &url::Url, to: &url::Url) -> bool {
    if from.scheme() == to.scheme() && from.host_str() == to.host_str() && from.port() == to.port() {
        return true;
    }
    from.host_str() == to.host_str()
        && from.scheme() == "http"
        && from.port().is_none()
        && to.scheme() == "https"
        && to.port().is_none()
}

/// `redirectTarget(response, requestUrl)`.
fn redirect_target(response: &FetchResponse, request_url: &str) -> Option<url::Url> {
    if !REDIRECT_STATUSES.contains(&response.status) {
        return None;
    }
    let location = response.header("location").filter(|location| !location.is_empty())?;
    let base = url::Url::parse(request_url).ok()?;
    base.join(&location).ok()
}

/// `followWithinOrigin(fetch, url, init, response)`: the response after the redirects that may be followed.
pub async fn follow_within_origin(
    fetch: &SharedFetch,
    url: &str,
    init: &FetchRequest,
    mut response: FetchResponse,
) -> Result<FetchResponse, Failure> {
    let mut current = url.to_owned();
    for _ in 0..MAX_REDIRECTS {
        let Some(target) = redirect_target(&response, &current) else { return Ok(response) };
        let method = if init.method.is_empty() { "GET".to_owned() } else { init.method.to_ascii_uppercase() };
        let keeps_method = matches!(response.status, 307 | 308) || method == "GET";
        if !keeps_method {
            return Ok(response);
        }
        let Ok(from) = url::Url::parse(&current) else { return Ok(response) };
        let adds_userinfo = (!target.username().is_empty() || target.password().is_some())
            && (target.username() != from.username() || target.password() != from.password());
        if adds_userinfo || !is_within_origin(&from, &target) {
            return Ok(response);
        }
        response.cancel_body();
        let mut next = init.clone();
        next.url = target.to_string();
        next.redirect = Redirect::Manual;
        response = fetch.fetch(next).await?;
        current = target.to_string();
    }
    Ok(response)
}

/// `fetchWithinOrigin(fetch)(url, init)`.
pub async fn fetch_within_origin(fetch: &SharedFetch, request: FetchRequest) -> Result<FetchResponse, Failure> {
    let mut manual = request.clone();
    manual.redirect = Redirect::Manual;
    let response = fetch.fetch(manual).await?;
    follow_within_origin(fetch, &request.url, &request, response).await
}

/// `unfollowedRedirect(response, requestUrl)`: the text for a redirect that was not followed.
pub fn unfollowed_redirect(response: &FetchResponse, request_url: &str) -> Option<String> {
    let from = if response.url.is_empty() { request_url } else { response.url.as_str() };
    let mut target = redirect_target(response, from)?;
    let _ = target.set_username("");
    let _ = target.set_password(None);
    target.set_query(None);
    target.set_fragment(None);
    let from_https = url::Url::parse(from).is_ok_and(|from| from.scheme() == "https");
    if target.scheme() == "http" && from_https {
        let _ = target.set_scheme("https");
        return Some(format!("Redirect to plain http not followed; try {target} instead"));
    }
    Some(format!("Redirect to {target} not followed"))
}

/// `mediaTypeEssence(header)`.
pub fn media_type_essence(header: Option<&str>) -> Option<String> {
    let header = header.filter(|header| !header.is_empty())?;
    let (head, rest) = header.split_once(';').map_or((header, ""), |(head, rest)| (head, rest));
    let essence = head.trim().to_ascii_lowercase();
    let token = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+.^_`|~-".contains(&b));
    let strict = essence.split_once('/').is_some_and(|(kind, sub)| token(kind) && token(sub))
        && rest.split(';').filter(|part| !part.trim().is_empty()).all(|part| {
            part.split_once('=').is_some_and(|(name, value)| {
                let value = value.trim();
                token(name.trim()) && (token(value) || (value.len() >= 2 && value.starts_with('"') && value.ends_with('"')))
            })
        });
    if strict {
        return Some(essence);
    }
    // The SDK's fallback: `split(";", 1)[0].trim().toLowerCase()`, then a comma after `essence.length` UTF-16 units of
    // the header (as written: the length of the trimmed text, counted from the start of the untrimmed header).
    let essence = codebot_runtime::js_text::js_trim(head).to_lowercase();
    let units: Vec<u16> = header.encode_utf16().collect();
    let after = String::from_utf16_lossy(&units[crate::js::utf16_len(&essence).min(units.len())..]);
    if essence.is_empty() || after.contains(',') {
        return None;
    }
    Some(essence)
}

/// `extractWWWAuthenticateParams(response)`: `resource_metadata`, `scope` and `error` of a Bearer challenge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Challenge {
    pub resource_metadata_url: Option<String>,
    pub scope: Option<String>,
    pub error: Option<String>,
}

/// `extractFieldFromWwwAuth(header, field)`: `field="value"` or `field=value`.
pub fn www_auth_field(header: &str, field: &str) -> Option<String> {
    let pattern = regex::Regex::new(&format!(r#"{}=(?:"([^"]+)"|([^\s,]+))"#, regex::escape(field))).ok()?;
    let captures = pattern.captures(header)?;
    captures.get(1).or_else(|| captures.get(2)).map(|found| found.as_str().to_owned())
}

pub fn extract_www_authenticate_params(response: &FetchResponse) -> Challenge {
    let Some(header) = response.header("www-authenticate").filter(|header| !header.is_empty()) else {
        return Challenge::default();
    };
    let mut parts = header.split(' ');
    let kind = parts.next().unwrap_or_default();
    let scheme = parts.next().unwrap_or_default();
    if kind.to_lowercase() != "bearer" || scheme.is_empty() {
        return Challenge::default();
    }
    let resource_metadata_url = www_auth_field(&header, "resource_metadata")
        .filter(|found| !found.is_empty())
        .and_then(|found| url::Url::parse(&found).ok())
        .map(|url| url.to_string());
    Challenge {
        resource_metadata_url,
        scope: www_auth_field(&header, "scope").filter(|found| !found.is_empty()),
        error: www_auth_field(&header, "error").filter(|found| !found.is_empty()),
    }
}

/// `new Headers(record)` then the request: names in any case, a repeated name joined with `, `.
pub fn headers_of(record: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (name, value) in record {
        let lower = name.to_ascii_lowercase();
        let value = value.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r')).to_owned();
        match out.iter_mut().find(|(known, _)| *known == lower) {
            Some(entry) => {
                entry.1.push_str(", ");
                entry.1.push_str(&value);
            }
            None => out.push((lower, value)),
        }
    }
    out
}

#[derive(Default)]
struct State {
    session_id: Option<String>,
    protocol_version: Option<String>,
    resource_metadata_url: Option<String>,
    scope: Option<String>,
    has_completed_auth_flow: bool,
    last_upscoping_header: Option<String>,
    server_retry_ms: Option<u64>,
    started: bool,
}

struct Shared {
    url: String,
    extra_headers: JsRecord,
    fetch: SharedFetch,
    auth: Option<Arc<dyn HttpAuth>>,
    state: Mutex<State>,
    abort: CancellationToken,
    events: Mutex<Option<Events>>,
}

/// The transport.
#[derive(Clone)]
pub struct HttpTransport {
    shared: Arc<Shared>,
}

/// The fetch that `auth()` gets (`_fetchWithInit`): the server's headers under the call's own.
struct FetchWithInit {
    fetch: SharedFetch,
    headers: JsRecord,
}

impl crate::fetch::Fetch for FetchWithInit {
    fn fetch(&self, mut request: FetchRequest) -> BoxFuture<'_, Result<FetchResponse, Failure>> {
        if request.headers.is_empty() {
            request.headers = self.headers.entries().into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
        } else {
            let mut merged: Vec<(String, String)> =
                self.headers.entries().into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
            for (name, value) in request.headers.drain(..) {
                merged.retain(|(known, _)| *known != name);
                merged.push((name, value));
            }
            request.headers = merged;
        }
        Box::pin(self.fetch.fetch(request))
    }
}

impl HttpTransport {
    /// `new StreamableHTTPClientTransport(url, { fetch, authProvider, requestInit: { headers } })`.
    pub fn new(url: &str, extra_headers: JsRecord, fetch: SharedFetch, auth: Option<Arc<dyn HttpAuth>>) -> Self {
        Self {
            shared: Arc::new(Shared {
                url: url.to_owned(),
                extra_headers,
                fetch,
                auth,
                state: Mutex::new(State::default()),
                abort: CancellationToken::new(),
                events: Mutex::new(None),
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn report(&self, event: TransportEvent) {
        if let Some(events) = self.shared.events.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            let _ = events.send(event);
        }
    }

    fn with_init(&self) -> SharedFetch {
        Arc::new(FetchWithInit { fetch: Arc::clone(&self.shared.fetch), headers: self.shared.extra_headers.clone() })
    }

    /// `_commonHeaders()`.
    async fn common_headers(&self) -> Vec<(String, String)> {
        let mut record: Vec<(String, String)> = Vec::new();
        if let Some(auth) = &self.shared.auth
            && let Some(token) = auth.access_token().await
        {
            record.push(("Authorization".to_owned(), format!("Bearer {token}")));
        }
        {
            let state = self.state();
            if let Some(session) = &state.session_id {
                record.push(("mcp-session-id".to_owned(), session.clone()));
            }
            if let Some(version) = &state.protocol_version {
                record.push(("mcp-protocol-version".to_owned(), version.clone()));
            }
        }
        for (name, value) in self.shared.extra_headers.entries() {
            match record.iter_mut().find(|(known, _)| known == name) {
                Some(entry) => entry.1 = value.to_owned(),
                None => record.push((name.to_owned(), value.to_owned())),
            }
        }
        headers_of(&record)
    }

    async fn authorize(&self, fetch: SharedFetch) -> Result<bool, Failure> {
        let Some(auth) = &self.shared.auth else { return Err(Failure::unauthorized(Some("No auth provider"))) };
        let (resource_metadata_url, scope) = {
            let state = self.state();
            (state.resource_metadata_url.clone(), state.scope.clone())
        };
        auth.authorize(AuthCall { server_url: &self.shared.url, resource_metadata_url, scope, fetch }).await
    }

    /// `_startOrAuthSse({ resumptionToken })`: the GET event stream.
    fn start_or_auth_sse(&self, resumption: Option<String>) -> BoxFuture<'_, Result<(), Failure>> {
        Box::pin(async move {
            let result = async {
                let mut request = FetchRequest {
                    url: self.shared.url.clone(),
                    method: "GET".to_owned(),
                    headers: self.common_headers().await,
                    body: None,
                    redirect: Redirect::Manual,
                    signal: Some(self.shared.abort.clone()),
                };
                request.set_header("accept", "text/event-stream");
                if let Some(token) = &resumption {
                    request.set_header("last-event-id", token);
                }
                let response = self.shared.fetch.fetch(request.clone()).await?;
                let mut response = follow_within_origin(&self.shared.fetch, &self.shared.url, &request, response).await?;
                if !response.ok() {
                    response.cancel_body();
                    if response.status == 401 && self.shared.auth.is_some() {
                        if !self.authorize(self.with_init()).await.inspect_err(|failure| self.report(TransportEvent::Error(failure.clone())))? {
                            return Err(Failure::unauthorized(None));
                        }
                        return self.start_or_auth_sse(None).await;
                    }
                    if response.status == 405 {
                        return Ok(());
                    }
                    let text = unfollowed_redirect(&response, &self.shared.url).unwrap_or_else(|| response.status_text.clone());
                    return Err(Failure::streamable_http(i64::from(response.status), &format!("Failed to open SSE stream: {text}")));
                }
                self.handle_sse_stream(response, true);
                Ok(())
            }
            .await;
            if let Err(failure) = &result {
                self.report(TransportEvent::Error(failure.clone()));
            }
            result
        })
    }

    /// `_scheduleReconnection(options, attempt)`.
    fn schedule_reconnection(&self, resumption: Option<String>, attempt: u32) {
        if attempt >= MAX_RETRIES {
            self.report(TransportEvent::Error(Failure::error(format!("Maximum reconnection attempts ({MAX_RETRIES}) exceeded."))));
            return;
        }
        let delay = match self.state().server_retry_ms {
            Some(retry) => retry as f64,
            None => (INITIAL_RECONNECTION_DELAY * RECONNECTION_GROW_FACTOR.powi(attempt as i32)).min(MAX_RECONNECTION_DELAY),
        };
        let transport = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = tokio::time::sleep(Duration::from_millis(delay as u64)) => {}
                () = transport.shared.abort.cancelled() => return,
            }
            if let Err(failure) = transport.start_or_auth_sse(resumption.clone()).await {
                transport.report(TransportEvent::Error(Failure::error(format!("Failed to reconnect SSE stream: {}", failure.message))));
                transport.schedule_reconnection(resumption, attempt + 1);
            }
        });
    }

    /// `_handleSseStream(stream, options, isReconnectable)`: reads the events in the background.
    fn handle_sse_stream(&self, mut response: FetchResponse, reconnectable: bool) {
        if !response.has_body() {
            return;
        }
        let transport = self.clone();
        tokio::spawn(async move {
            let mut decoder = Utf8Stream::default();
            let mut parser = SseParser::default();
            let mut last_event_id: Option<String> = None;
            let mut priming = false;
            let mut received_response = false;
            let mut handle = |items: Vec<SseItem>, transport: &HttpTransport| {
                for item in items {
                    match item {
                        SseItem::Retry(retry) => transport.state().server_retry_ms = Some(retry),
                        SseItem::Event { id, event, data } => {
                            if let Some(id) = id.filter(|id| !id.is_empty()) {
                                last_event_id = Some(id);
                                priming = true;
                            }
                            if data.is_empty() {
                                continue;
                            }
                            if event.as_deref().is_none_or(|event| event == "message") {
                                match serde_json::from_str::<Value>(&data) {
                                    Ok(message) if is_jsonrpc_message(&message) => {
                                        let has_method = message.get("method").is_some();
                                        if !has_method && message.get("result").is_some() {
                                            received_response = true;
                                        }
                                        transport.report(TransportEvent::Message(message));
                                    }
                                    Ok(_) => transport.report(TransportEvent::Error(Failure::of("ZodError", "ZodError", "Invalid input"))),
                                    Err(error) => transport.report(TransportEvent::Error(Failure::of(
                                        "SyntaxError",
                                        "SyntaxError",
                                        crate::fetch::json_syntax_text(&data, &error),
                                    ))),
                                }
                            }
                        }
                    }
                }
            };
            let outcome = loop {
                match response.chunk().await {
                    Ok(Some(chunk)) => {
                        let text = decoder.decode(&chunk);
                        let items = parser.feed(&text);
                        handle(items, &transport);
                    }
                    Ok(None) => {
                        let text = decoder.finish();
                        let mut items = parser.feed(&text);
                        items.extend(parser.finish());
                        handle(items, &transport);
                        break Ok(());
                    }
                    Err(failure) => break Err(failure),
                }
            };
            if let Err(failure) = outcome {
                transport.report(TransportEvent::Error(Failure::error(format!("SSE stream disconnected: {}", failure.to_js_string()))));
            }
            let needs_reconnect = (reconnectable || priming) && !received_response;
            if needs_reconnect && !transport.shared.abort.is_cancelled() {
                transport.schedule_reconnection(last_event_id, 0);
            }
        });
    }

    async fn send_message(&self, message: Value) -> Result<(), Failure> {
        let mut headers = self.common_headers().await;
        headers.retain(|(name, _)| name != "content-type" && name != "accept");
        headers.push(("content-type".to_owned(), "application/json".to_owned()));
        headers.push(("accept".to_owned(), "application/json, text/event-stream".to_owned()));
        let request = FetchRequest {
            url: self.shared.url.clone(),
            method: "POST".to_owned(),
            headers,
            body: Some(serde_json::to_vec(&message).unwrap_or_default()),
            redirect: Redirect::Follow,
            signal: Some(self.shared.abort.clone()),
        };
        let mut response = fetch_within_origin(&self.shared.fetch, request).await?;
        if let Some(session) = response.header("mcp-session-id").filter(|session| !session.is_empty()) {
            self.state().session_id = Some(session);
        }
        if !response.ok() {
            let text = response.text().await.ok();
            if response.status == 401 && self.shared.auth.is_some() {
                if self.state().has_completed_auth_flow {
                    return Err(Failure::streamable_http(401, "Server returned 401 after successful authentication"));
                }
                let challenge = extract_www_authenticate_params(&response);
                {
                    let mut state = self.state();
                    state.resource_metadata_url = challenge.resource_metadata_url;
                    state.scope = challenge.scope;
                }
                if !self.authorize(self.with_init()).await? {
                    return Err(Failure::unauthorized(None));
                }
                self.state().has_completed_auth_flow = true;
                return Box::pin(self.send_message(message)).await;
            }
            if response.status == 403 && self.shared.auth.is_some() {
                let challenge = extract_www_authenticate_params(&response);
                if challenge.error.as_deref() == Some("insufficient_scope") {
                    let header = response.header("www-authenticate");
                    {
                        let mut state = self.state();
                        if state.last_upscoping_header == header {
                            return Err(Failure::streamable_http(403, "Server returned 403 after trying upscoping"));
                        }
                        if let Some(scope) = challenge.scope {
                            state.scope = Some(scope);
                        }
                        if let Some(url) = challenge.resource_metadata_url {
                            state.resource_metadata_url = Some(url);
                        }
                        state.last_upscoping_header = header;
                    }
                    if !self.authorize(Arc::clone(&self.shared.fetch)).await? {
                        return Err(Failure::unauthorized(None));
                    }
                    return Box::pin(self.send_message(message)).await;
                }
            }
            let shown = unfollowed_redirect(&response, &self.shared.url)
                .map(|redirect| format!("{redirect} (redirectPolicy: 'same-origin')"))
                .unwrap_or_else(|| text.unwrap_or_else(|| "null".to_owned()));
            return Err(Failure::streamable_http(i64::from(response.status), &format!("Error POSTing to endpoint: {shown}")));
        }
        {
            let mut state = self.state();
            state.has_completed_auth_flow = false;
            state.last_upscoping_header = None;
        }
        if response.status == 202 {
            response.cancel_body();
            if message.get("method").and_then(Value::as_str) == Some("notifications/initialized") && message.get("id").is_none() {
                let transport = self.clone();
                tokio::spawn(async move {
                    let _ = transport.start_or_auth_sse(None).await;
                });
            }
            return Ok(());
        }
        let has_requests = message.get("method").is_some() && message.get("id").is_some_and(|id| !id.is_null());
        if !has_requests {
            response.cancel_body();
            return Ok(());
        }
        let content_type = response.header("content-type");
        match media_type_essence(content_type.as_deref()).as_deref() {
            Some("text/event-stream") => {
                self.handle_sse_stream(response, false);
                Ok(())
            }
            Some("application/json") => {
                let data = response.json().await?;
                let messages = match data {
                    Value::Array(list) => list,
                    other => vec![other],
                };
                for message in &messages {
                    if !is_jsonrpc_message(message) {
                        return Err(Failure::of("ZodError", "ZodError", "Invalid input"));
                    }
                }
                for message in messages {
                    self.report(TransportEvent::Message(message));
                }
                Ok(())
            }
            _ => {
                response.cancel_body();
                let shown = content_type.unwrap_or_else(|| "null".to_owned());
                Err(Failure::streamable_http(-1, &format!("Unexpected content type: {shown}")))
            }
        }
    }
}

impl Transport for HttpTransport {
    fn start(&self, events: Events) -> BoxFuture<'_, Result<(), Failure>> {
        Box::pin(async move {
            let mut state = self.state();
            if state.started {
                return Err(Failure::error(
                    "StreamableHTTPClientTransport already started! If using Client class, note that connect() calls start() automatically.",
                ));
            }
            state.started = true;
            drop(state);
            *self.shared.events.lock().unwrap_or_else(PoisonError::into_inner) = Some(events);
            Ok(())
        })
    }

    fn send(&self, message: Value) -> BoxFuture<'_, Result<(), Failure>> {
        Box::pin(async move {
            let result = self.send_message(message).await;
            if let Err(failure) = &result {
                self.report(TransportEvent::Error(failure.clone()));
            }
            result
        })
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.shared.abort.cancel();
            self.report(TransportEvent::Closed);
        })
    }

    fn set_protocol_version(&self, version: &str) {
        self.state().protocol_version = Some(version.to_owned());
    }

    fn has_session(&self) -> bool {
        self.state().session_id.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Client, RequestOptions};
    use crate::fetch::Fetch;
    use serde_json::json;

    /// A server in memory: the answers by method, and the requests it saw.
    struct Server {
        seen: Mutex<Vec<FetchRequest>>,
    }

    impl Fetch for Server {
        fn fetch(&self, request: FetchRequest) -> BoxFuture<'_, Result<FetchResponse, Failure>> {
            self.seen.lock().expect("seen").push(request.clone());
            Box::pin(async move {
                if request.method == "GET" {
                    return Ok(FetchResponse::from_parts(405, vec![], vec![], &request.url));
                }
                let message: Value = serde_json::from_slice(request.body.as_deref().unwrap_or_default()).expect("JSON");
                let id = message.get("id").cloned();
                let json_answer = |result: Value| {
                    FetchResponse::from_parts(
                        200,
                        vec![("content-type".into(), "application/json".into()), ("mcp-session-id".into(), "s-1".into())],
                        serde_json::to_vec(&json!({ "jsonrpc": "2.0", "id": id, "result": result })).expect("bytes"),
                        &request.url,
                    )
                };
                Ok(match message["method"].as_str() {
                    Some("initialize") => json_answer(json!({ "protocolVersion": "2025-03-26", "capabilities": {}, "serverInfo": { "name": "s", "version": "1" } })),
                    Some("tools/list") => FetchResponse::from_parts(
                        200,
                        vec![("content-type".into(), "text/event-stream; charset=utf-8".into())],
                        format!("event: message\ndata: {}\n\n", json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": [{ "name": "a" }] } })).into_bytes(),
                        &request.url,
                    ),
                    Some("tools/call") => FetchResponse::from_parts(404, vec![], b"no such page".to_vec(), &request.url),
                    _ => FetchResponse::from_parts(202, vec![], vec![], &request.url),
                })
            })
        }
    }

    #[tokio::test]
    async fn json_and_event_stream_answers() {
        let server = Arc::new(Server { seen: Mutex::new(Vec::new()) });
        let mut headers = JsRecord::new();
        headers.set("X-Key", "k");
        let transport = HttpTransport::new("https://mcp.example/mcp", headers, Arc::clone(&server) as SharedFetch, None);
        let client = Client::new("codebot-probe", "1");
        client.connect(Arc::new(transport.clone()), None).await.expect("connected");
        let page = client
            .request("tools/list", None, &crate::schema::listed_tools_page(), RequestOptions::default())
            .await
            .expect("tools");
        assert_eq!(page["tools"][0]["name"], "a");
        let failure = client.call_tool("x", &json!({}), RequestOptions::default()).await.expect_err("404");
        assert_eq!(failure.message, "Streamable HTTP error: Error POSTing to endpoint: no such page");
        assert_eq!(failure.number_code(), Some(404.0));
        let seen = server.seen.lock().expect("seen").clone();
        let list = seen.iter().find(|request| request.body.as_deref().is_some_and(|body| body.windows(10).any(|w| w == b"tools/list"))).expect("list");
        assert_eq!(list.header("mcp-session-id"), Some("s-1"));
        assert_eq!(list.header("mcp-protocol-version"), Some("2025-03-26"));
        assert_eq!(list.header("x-key"), Some("k"));
        assert_eq!(list.header("accept"), Some("application/json, text/event-stream"));
        client.close().await;
    }

    #[test]
    fn challenges_and_media_types() {
        let response = FetchResponse::from_parts(
            401,
            vec![("www-authenticate".into(), r#"Bearer resource_metadata="https://h/.well-known/oauth-protected-resource", scope=read error="invalid_token""#.into())],
            vec![],
            "https://h/mcp",
        );
        assert_eq!(
            extract_www_authenticate_params(&response),
            Challenge {
                resource_metadata_url: Some("https://h/.well-known/oauth-protected-resource".into()),
                scope: Some("read".into()),
                error: Some("invalid_token".into()),
            }
        );
        assert_eq!(media_type_essence(Some("Application/JSON; charset=utf-8")).as_deref(), Some("application/json"));
        // `content-type` refuses it, and the fallback sees no comma after the whole (trimmed) text.
        assert_eq!(media_type_essence(Some("text/html, application/json")).as_deref(), Some("text/html, application/json"));
        assert_eq!(media_type_essence(Some("text/html;a=1, application/json")), None);
        let moved = FetchResponse::from_parts(302, vec![("location".into(), "http://h/next?x=1".into())], vec![], "https://h/mcp");
        assert_eq!(
            unfollowed_redirect(&moved, "https://h/mcp").as_deref(),
            Some("Redirect to plain http not followed; try https://h/next instead")
        );
    }
}
