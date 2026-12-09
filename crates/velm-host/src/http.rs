//! A small HTTP/1.1 client for velmd on 127.0.0.1.
//!
//! velmd answers every request with `Connection: close` and a `Content-Length` (its `respond` writer; no chunked
//! bodies), so one request is: connect, write the head and body, read until the body is complete or the connection
//! ends, parse. The `Host` header is `127.0.0.1:<port>`, which velmd's DNS-rebinding guard requires in sidecar mode.
//! No `Origin` header is sent: this is not a browser, so CORS does not apply.
use std::net::Ipv4Addr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The largest response read (a board list of many boards is a few hundred kB).
pub const MAX_RESPONSE: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Request<'a> {
    pub method: &'a str,
    /// Starts with `/`; printable ASCII without spaces (ids must already be percent-encoded).
    pub path: &'a str,
    /// Sent as `Authorization: Bearer <token>`.
    pub token: Option<&'a str>,
    /// Content type and bytes. A POST without a body still sends `Content-Length: 0`.
    pub body: Option<(&'a str, &'a [u8])>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// Names in lower case, in the order received.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The body as text (lossy), trimmed: velmd's error answers are one plain-text sentence.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).trim().to_owned()
    }
}

#[derive(Debug)]
pub enum HttpError {
    /// Nothing listens on the port (velmd is not running).
    Connect(std::io::Error),
    Io(std::io::Error),
    Timeout,
    TooLarge,
    Malformed(String),
    /// The request itself could not be written (a bad path or token); a bug in this crate, never a velmd problem.
    BadRequest(&'static str),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect(e) => write!(f, "cannot connect to velmd: {e}"),
            Self::Io(e) => write!(f, "the connection to velmd failed: {e}"),
            Self::Timeout => write!(f, "velmd did not answer in time"),
            Self::TooLarge => write!(f, "velmd's answer is too large"),
            Self::Malformed(why) => write!(f, "velmd's answer is not valid HTTP: {why}"),
            Self::BadRequest(why) => write!(f, "bad request: {why}"),
        }
    }
}

/// Sends one request to `127.0.0.1:<port>` and reads the whole answer, all within `timeout`.
pub async fn send(port: u16, request: &Request<'_>, timeout: Duration) -> Result<Response, HttpError> {
    send_with_limit(port, request, timeout, MAX_RESPONSE).await
}

pub async fn send_with_limit(
    port: u16,
    request: &Request<'_>,
    timeout: Duration,
    max: usize,
) -> Result<Response, HttpError> {
    let head = build_head(port, request)?;
    match tokio::time::timeout(timeout, exchange(port, head, request, max)).await {
        Ok(result) => result,
        Err(_) => Err(HttpError::Timeout),
    }
}

async fn exchange(port: u16, head: String, request: &Request<'_>, max: usize) -> Result<Response, HttpError> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(HttpError::Connect)?;
    let _ = stream.set_nodelay(true);
    stream.write_all(head.as_bytes()).await.map_err(HttpError::Io)?;
    if let Some((_, body)) = request.body {
        stream.write_all(body).await.map_err(HttpError::Io)?;
    }
    stream.flush().await.map_err(HttpError::Io)?;
    let head_only = request.method.eq_ignore_ascii_case("HEAD");
    let mut buffer = Vec::with_capacity(8 * 1024);
    let mut chunk = vec![0u8; 16 * 1024];
    loop {
        let read = stream.read(&mut chunk).await.map_err(HttpError::Io)?;
        if read == 0 {
            break;
        }
        if buffer.len() + read > max {
            return Err(HttpError::TooLarge);
        }
        buffer.extend_from_slice(&chunk[..read]);
        // velmd closes the connection after its answer; stopping as soon as the body is complete also copes with a
        // server that keeps the connection open.
        if complete(&buffer, head_only) {
            break;
        }
    }
    parse_response(&buffer, head_only)
}

fn build_head(port: u16, request: &Request<'_>) -> Result<String, HttpError> {
    let token_char = |c: char| c.is_ascii_graphic();
    if !matches!(request.method, "GET" | "POST" | "HEAD" | "DELETE") {
        return Err(HttpError::BadRequest("unsupported method"));
    }
    if !request.path.starts_with('/') || !request.path.chars().all(token_char) {
        return Err(HttpError::BadRequest(
            "the path must start with / and be printable ASCII without spaces",
        ));
    }
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUser-Agent: open-bot-code-velm-host\r\nAccept: */*\r\n",
        request.method, request.path
    );
    if let Some(token) = request.token {
        if token.is_empty() || !token.chars().all(token_char) {
            return Err(HttpError::BadRequest("the token must be printable ASCII"));
        }
        head.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    match request.body {
        Some((content_type, body)) => {
            if content_type.chars().any(|c| c.is_ascii_control()) {
                return Err(HttpError::BadRequest("bad content type"));
            }
            head.push_str(&format!(
                "Content-Type: {content_type}\r\nContent-Length: {}\r\n",
                body.len()
            ));
        }
        None if request.method == "POST" => head.push_str("Content-Length: 0\r\n"),
        None => {}
    }
    head.push_str("Connection: close\r\n\r\n");
    Ok(head)
}

/// The end of the head (index just after the blank line).
fn head_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// Whether `buffer` already holds the head and the whole body that `Content-Length` announces.
fn complete(buffer: &[u8], head_only: bool) -> bool {
    let Some(end) = head_end(buffer) else { return false };
    let Ok(head) = std::str::from_utf8(&buffer[..end]) else {
        return false;
    };
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    if head_only || status == 204 || status == 304 || (100..200).contains(&status) {
        return true;
    }
    content_length(head).is_some_and(|length| buffer.len() - end >= length)
}

fn content_length(head: &str) -> Option<usize> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse().ok())
}

/// Parses a complete answer.
pub fn parse_response(buffer: &[u8], head_only: bool) -> Result<Response, HttpError> {
    let end = head_end(buffer).ok_or_else(|| {
        HttpError::Malformed(if buffer.is_empty() {
            "no answer".into()
        } else {
            "the head never ended".into()
        })
    })?;
    let head =
        std::str::from_utf8(&buffer[..end - 4]).map_err(|_| HttpError::Malformed("the head is not UTF-8".into()))?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/1.") {
        return Err(HttpError::Malformed(format!(
            "not an HTTP/1 status line: {status_line:?}"
        )));
    }
    let status = parts
        .next()
        .and_then(|code| code.parse::<u16>().ok())
        .filter(|code| (100..=599).contains(code))
        .ok_or_else(|| HttpError::Malformed(format!("no status code in {status_line:?}")))?;
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| HttpError::Malformed(format!("bad header line {line:?}")))?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
    }
    let response = Response {
        status,
        headers,
        body: Vec::new(),
    };
    if response
        .header("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        return Err(HttpError::Malformed("chunked bodies are not supported".into()));
    }
    let rest = &buffer[end..];
    if head_only || status == 204 || status == 304 {
        return Ok(response);
    }
    let body = match response.header("content-length") {
        Some(value) => {
            let length: usize = value
                .parse()
                .map_err(|_| HttpError::Malformed(format!("bad Content-Length {value:?}")))?;
            if rest.len() < length {
                return Err(HttpError::Malformed(format!(
                    "the body ended after {} of {length} bytes",
                    rest.len()
                )));
            }
            rest[..length].to_vec()
        }
        None => rest.to_vec(),
    };
    Ok(Response { body, ..response })
}

/// Percent-encodes a URL component like JavaScript's `encodeURIComponent` (board ids are file stems and may hold
/// spaces and any Unicode).
pub fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')')
        {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    /// A one-shot server: reads the request head (and `body_len` bytes), returns it, writes `answer`, and keeps the
    /// connection open for `hold` before closing.
    async fn serve_once(answer: Vec<u8>, hold: Duration) -> (u16, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = socket.read(&mut chunk).await.unwrap();
                seen.extend_from_slice(&chunk[..n]);
                if let Some(end) = head_end(&seen) {
                    let head = String::from_utf8_lossy(&seen[..end]).to_string();
                    if seen.len() - end >= content_length(&head).unwrap_or(0) {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            socket.write_all(&answer).await.unwrap();
            tokio::time::sleep(hold).await;
            String::from_utf8_lossy(&seen).to_string()
        });
        (port, task)
    }

    #[tokio::test]
    async fn a_post_carries_the_token_host_and_body_and_reads_the_answer() {
        let json = br#"{"id":"notes","title":"N"}"#;
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            json.len()
        )
        .into_bytes();
        answer.extend_from_slice(json);
        let (port, server) = serve_once(answer, Duration::ZERO).await;
        let request = Request {
            method: "POST",
            path: "/api/v1/boards",
            token: Some("t0k3n"),
            body: Some(("text/plain; charset=utf-8", b"Notes")),
        };
        let response = send(port, &request, Duration::from_secs(5)).await.unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.header("Content-Type"), Some("application/json"));
        assert_eq!(response.body, json);
        let seen = server.await.unwrap();
        assert!(seen.starts_with("POST /api/v1/boards HTTP/1.1\r\n"), "{seen}");
        assert!(seen.contains(&format!("\r\nHost: 127.0.0.1:{port}\r\n")));
        assert!(seen.contains("\r\nAuthorization: Bearer t0k3n\r\n"));
        assert!(seen.contains("\r\nContent-Length: 5\r\n"));
        assert!(seen.contains("\r\nConnection: close\r\n\r\nNotes"));
        assert!(!seen.to_ascii_lowercase().contains("origin:"));
    }

    #[tokio::test]
    async fn the_answer_ends_at_its_length_even_when_the_connection_stays_open() {
        let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec();
        let (port, _server) = serve_once(answer, Duration::from_secs(30)).await;
        let request = Request {
            method: "GET",
            path: "/api/v1/health",
            token: None,
            body: None,
        };
        let response = send(port, &request, Duration::from_secs(5)).await.unwrap();
        assert_eq!((response.status, response.body.as_slice()), (200, b"ok".as_slice()));
    }

    #[tokio::test]
    async fn an_empty_204_and_a_body_without_length_are_read() {
        let (port, _s) = serve_once(
            b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_vec(),
            Duration::from_secs(30),
        )
        .await;
        let get = Request {
            method: "GET",
            path: "/x",
            token: None,
            body: None,
        };
        assert_eq!(send(port, &get, Duration::from_secs(5)).await.unwrap().status, 204);
        let (port, _s) = serve_once(
            b"HTTP/1.1 404 Not Found\r\n\r\nno such board\n".to_vec(),
            Duration::ZERO,
        )
        .await;
        let response = send(port, &get, Duration::from_secs(5)).await.unwrap();
        assert_eq!((response.status, response.text()), (404, "no such board".to_owned()));
    }

    #[tokio::test]
    async fn a_silent_server_times_out_and_a_closed_port_does_not_connect() {
        let (port, _s) = serve_once(Vec::new(), Duration::from_secs(30)).await;
        let get = Request {
            method: "GET",
            path: "/x",
            token: None,
            body: None,
        };
        assert!(matches!(
            send(port, &get, Duration::from_millis(200)).await,
            Err(HttpError::Timeout)
        ));
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(matches!(
            send(free, &get, Duration::from_secs(5)).await,
            Err(HttpError::Connect(_))
        ));
    }

    #[tokio::test]
    async fn a_large_answer_is_refused() {
        let mut answer = b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n".to_vec();
        answer.extend(std::iter::repeat_n(b'x', 100_000));
        let (port, _s) = serve_once(answer, Duration::ZERO).await;
        let get = Request {
            method: "GET",
            path: "/x",
            token: None,
            body: None,
        };
        assert!(matches!(
            send_with_limit(port, &get, Duration::from_secs(5), 10_000).await,
            Err(HttpError::TooLarge)
        ));
    }

    #[test]
    fn a_bad_answer_is_reported() {
        assert!(matches!(parse_response(b"", false), Err(HttpError::Malformed(_))));
        assert!(matches!(
            parse_response(b"SSH-2.0\r\n\r\n", false),
            Err(HttpError::Malformed(_))
        ));
        assert!(matches!(
            parse_response(b"HTTP/1.1 abc\r\n\r\n", false),
            Err(HttpError::Malformed(_))
        ));
        assert!(matches!(
            parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort", false),
            Err(HttpError::Malformed(_))
        ));
        assert!(matches!(
            parse_response(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n",
                false
            ),
            Err(HttpError::Malformed(_))
        ));
        assert!(matches!(
            parse_response(b"HTTP/1.1 200 OK\r\nbroken header\r\n\r\n", false),
            Err(HttpError::Malformed(_))
        ));
    }

    #[test]
    fn a_request_cannot_inject_headers() {
        let bad_path = Request {
            method: "GET",
            path: "/x HTTP/1.1\r\nX: y",
            token: None,
            body: None,
        };
        assert!(matches!(build_head(1, &bad_path), Err(HttpError::BadRequest(_))));
        let bad_token = Request {
            method: "GET",
            path: "/x",
            token: Some("a\r\nb"),
            body: None,
        };
        assert!(matches!(build_head(1, &bad_token), Err(HttpError::BadRequest(_))));
        let relative = Request {
            method: "GET",
            path: "x",
            token: None,
            body: None,
        };
        assert!(matches!(build_head(1, &relative), Err(HttpError::BadRequest(_))));
        let post = Request {
            method: "POST",
            path: "/api/v1/shutdown",
            token: Some("t"),
            body: None,
        };
        assert!(build_head(1, &post).unwrap().contains("\r\nContent-Length: 0\r\n"));
    }

    #[test]
    fn components_are_encoded_like_encode_uri_component() {
        assert_eq!(encode_component("BMW 2020 530i g30"), "BMW%202020%20530i%20g30");
        assert_eq!(encode_component("a/b?c&d=e#f"), "a%2Fb%3Fc%26d%3De%23f");
        assert_eq!(encode_component("keep-_.!~*'()"), "keep-_.!~*'()");
        assert_eq!(encode_component("日本"), "%E6%97%A5%E6%9C%AC");
    }
}
