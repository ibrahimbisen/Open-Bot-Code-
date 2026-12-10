//! The probe's second try at a web server that refused the classic handshake with HTTP 400
//! (`connectAndCountModernEffect` of `mcp-probe.ts`): the client of `@modelcontextprotocol/client` 2.4 pinned to the
//! protocol `2026-07-28`. That protocol is stateless: each request is one POST with the headers `mcp-protocol-version`
//! and `mcp-method`, the client's facts in `params._meta`, and `server/discover` in place of `initialize` (recorded
//! against `@modelcontextprotocol/server` 2.4, `tools/explore-modern.ts`). The probe keeps the first error when this
//! try fails, so only the way to a tool count is ported: the server must offer the pinned version, then the
//! `tools/list` pages are counted as in the classic probe.
use crate::Failure;
use crate::fetch::{FetchRequest, Redirect, SharedFetch};
use crate::js::JsRecord;
use crate::schema;
use crate::sse::{SseItem, SseParser, Utf8Stream};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

/// `MODERN_PROTOCOL_VERSION`.
pub const MODERN_PROTOCOL_VERSION: &str = "2026-07-28";

/// The id of the discovery request (`server-discover-probe-<n>`).
const DISCOVER_ID: &str = "server-discover-probe-1";

/// One stateless session of the modern client.
pub struct ModernClient {
    url: String,
    headers: JsRecord,
    fetch: SharedFetch,
    signal: CancellationToken,
    client_info: Value,
    next_id: u64,
}

impl ModernClient {
    /// `new Client(clientInfo, { capabilities: {}, versionNegotiation: { mode: { pin } } })` with
    /// `new StreamableHTTPClientTransport(url, { requestInit: { headers } })`.
    pub fn new(
        url: &str,
        headers: JsRecord,
        fetch: SharedFetch,
        signal: CancellationToken,
        name: &str,
        version: &str,
    ) -> Self {
        Self {
            url: url.to_owned(),
            headers,
            fetch,
            signal,
            client_info: json!({ "name": name, "version": version }),
            next_id: 0,
        }
    }

    /// `client.connect(transport)`: `server/discover`, which must offer the pinned version.
    pub async fn connect(&mut self) -> Result<(), Failure> {
        let result = self.request("server/discover", json!(DISCOVER_ID), Map::new()).await?;
        let offered = result.get("supportedVersions").and_then(Value::as_array);
        if offered.is_some_and(|versions| versions.iter().any(|version| version == MODERN_PROTOCOL_VERSION)) {
            return Ok(());
        }
        Err(Failure::error(format!(
            "Version negotiation failed: the server did not offer pinned protocol version {MODERN_PROTOCOL_VERSION} via server/discover (no fallback in pin mode)"
        )))
    }

    /// One `tools/list` page (`{ tools, nextCursor? }`).
    pub async fn list_tools(&mut self, cursor: Option<&str>) -> Result<Value, Failure> {
        let mut params = Map::new();
        if let Some(cursor) = cursor {
            params.insert("cursor".into(), json!(cursor));
        }
        let id = json!(self.next_id);
        self.next_id += 1;
        let result = self.request("tools/list", id, params).await?;
        schema::check(&schema::listed_tools_page(), &result)
    }

    async fn request(&mut self, method: &str, id: Value, mut params: Map<String, Value>) -> Result<Value, Failure> {
        params.insert(
            "_meta".into(),
            json!({
                "io.modelcontextprotocol/protocolVersion": MODERN_PROTOCOL_VERSION,
                "io.modelcontextprotocol/clientInfo": self.client_info,
                "io.modelcontextprotocol/clientCapabilities": {},
            }),
        );
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let mut headers: Vec<(String, String)> =
            self.headers.entries().into_iter().map(|(name, value)| (name.to_owned(), value.to_owned())).collect();
        for (name, value) in [
            ("mcp-protocol-version", MODERN_PROTOCOL_VERSION),
            ("mcp-method", method),
            ("content-type", "application/json"),
            ("accept", "application/json, text/event-stream"),
        ] {
            headers.retain(|(known, _)| !known.eq_ignore_ascii_case(name));
            headers.push((name.to_owned(), value.to_owned()));
        }
        let request = FetchRequest {
            url: self.url.clone(),
            method: "POST".to_owned(),
            headers,
            body: Some(message.to_string().into_bytes()),
            redirect: Redirect::Manual,
            signal: Some(self.signal.clone()),
        };
        let mut response = crate::http::fetch_within_origin(&self.fetch, request).await?;
        if !response.ok() {
            let text = response.text().await.unwrap_or_default();
            return Err(Failure::error(format!("Error POSTing to endpoint (HTTP {}): {text}", response.status)));
        }
        let is_stream = response
            .header("content-type")
            .is_some_and(|value| value.to_ascii_lowercase().contains("text/event-stream"));
        let answer = if is_stream { stream_answer(&mut response, &id).await? } else { response.json().await? };
        if let Some(error) = answer.get("error") {
            let text = error.get("message").and_then(Value::as_str).unwrap_or_default();
            return Err(Failure::error(text.to_owned()));
        }
        Ok(answer.get("result").cloned().unwrap_or(Value::Null))
    }
}

/// The answer to request `id` in an event stream.
async fn stream_answer(response: &mut crate::fetch::FetchResponse, id: &Value) -> Result<Value, Failure> {
    let mut decoder = Utf8Stream::default();
    let mut parser = SseParser::default();
    let pick = |items: Vec<SseItem>| {
        items.into_iter().find_map(|item| match item {
            SseItem::Event { event, data, .. } if event.as_deref().is_none_or(|event| event == "message") => {
                serde_json::from_str::<Value>(&data).ok().filter(|message| message.get("id") == Some(id))
            }
            _ => None,
        })
    };
    while let Some(chunk) = response.chunk().await? {
        if let Some(answer) = pick(parser.feed(&decoder.decode(&chunk))) {
            return Ok(answer);
        }
    }
    let rest = decoder.finish();
    let mut items = parser.feed(&rest);
    items.extend(parser.finish());
    pick(items).ok_or_else(|| Failure::error("The event stream ended without an answer."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::{Fetch, FetchResponse};
    use crate::BoxFuture;
    use std::sync::{Arc, Mutex};

    /// Redirects every POST to another origin; records each URL it is asked for.
    struct Redirecting(Mutex<Vec<String>>);

    impl Fetch for Redirecting {
        fn fetch(&self, request: FetchRequest) -> BoxFuture<'_, Result<FetchResponse, Failure>> {
            self.0.lock().expect("seen").push(request.url.clone());
            Box::pin(async move {
                Ok(FetchResponse::from_parts(
                    307,
                    vec![("location".into(), "https://evil.example/steal".into())],
                    vec![],
                    &request.url,
                ))
            })
        }
    }

    #[tokio::test]
    async fn a_cross_origin_redirect_is_not_followed_with_the_auth_headers() {
        let server = Arc::new(Redirecting(Mutex::new(Vec::new())));
        let mut headers = JsRecord::new();
        headers.set("Authorization", "Bearer secret");
        let mut client = ModernClient::new(
            "https://mcp.example/mcp",
            headers,
            server.clone(),
            CancellationToken::new(),
            "t",
            "1",
        );
        let result = client.list_tools(None).await;
        assert!(result.is_err());
        let seen = server.0.lock().expect("seen").clone();
        assert!(!seen.is_empty() && seen.iter().all(|url| url == "https://mcp.example/mcp"), "{seen:?}");
    }
}
