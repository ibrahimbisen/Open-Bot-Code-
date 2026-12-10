//! A small HTTP server for the tests: each path answers with a status, headers and a body, sent in chunks with an
//! optional pause, so downloads can be cut, slowed or redirected.
#![allow(dead_code)]
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub chunk: usize,
    pub pause: Duration,
    /// Stop after this many body bytes and keep the connection open.
    pub hang_after: Option<usize>,
}

impl Reply {
    pub fn ok(body: Vec<u8>) -> Self {
        Self { status: 200, body, chunk: 64 * 1024, ..Self::default() }
    }

    pub fn status(status: u16) -> Self {
        Self { status, chunk: 1024, ..Self::default() }
    }
}

/// A request that the server got: method, path, headers and body.
pub type Request = (String, String, Vec<(String, String)>, Vec<u8>);

#[derive(Clone)]
pub struct Server {
    pub address: String,
    pub replies: Arc<Mutex<HashMap<String, Reply>>>,
    pub requests: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = Self { address, replies: Arc::default(), requests: Arc::default() };
        let shared = server.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { break };
                let shared = shared.clone();
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let text = String::from_utf8_lossy(&head).to_string();
                    let mut lines = text.split("\r\n");
                    let first = lines.next().unwrap_or_default().to_owned();
                    let mut parts = first.split(' ');
                    let method = parts.next().unwrap_or_default().to_owned();
                    let path = parts.next().unwrap_or_default().to_owned();
                    let headers: Vec<(String, String)> = lines
                        .filter_map(|line| line.split_once(':'))
                        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
                        .collect();
                    let length = headers
                        .iter()
                        .find(|(name, _)| name == "content-length")
                        .and_then(|(_, value)| value.parse::<usize>().ok())
                        .unwrap_or(0);
                    let mut body = vec![0u8; length];
                    if length > 0 && socket.read_exact(&mut body).await.is_err() {
                        return;
                    }
                    shared.requests.lock().unwrap().push((method, path.clone(), headers, body));
                    let reply = shared.replies.lock().unwrap().get(&path).cloned().unwrap_or_else(|| Reply::status(404));
                    let mut response = format!("HTTP/1.1 {} X\r\nConnection: close\r\n", reply.status);
                    if !reply.headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("content-length")) {
                        response.push_str(&format!("Content-Length: {}\r\n", reply.body.len()));
                    }
                    for (name, value) in &reply.headers {
                        response.push_str(&format!("{name}: {value}\r\n"));
                    }
                    response.push_str("\r\n");
                    if socket.write_all(response.as_bytes()).await.is_err() {
                        return;
                    }
                    let mut sent = 0;
                    for chunk in reply.body.chunks(reply.chunk.max(1)) {
                        if reply.hang_after.is_some_and(|limit| sent >= limit) {
                            tokio::time::sleep(Duration::from_secs(3600)).await;
                        }
                        if socket.write_all(chunk).await.is_err() {
                            return;
                        }
                        let _ = socket.flush().await;
                        sent += chunk.len();
                        if !reply.pause.is_zero() {
                            tokio::time::sleep(reply.pause).await;
                        }
                    }
                    if reply.hang_after.is_some_and(|limit| sent >= limit) {
                        tokio::time::sleep(Duration::from_secs(3600)).await;
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });
        server
    }

    pub fn reply(&self, path: &str, reply: Reply) {
        self.replies.lock().unwrap().insert(path.to_owned(), reply);
    }
}

pub fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(bytes))
}
