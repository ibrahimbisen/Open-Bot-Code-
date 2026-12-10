//! The team "computer" proxy exit. Port of the browser side of `main/browser-egress-host.ts` (`BrowserEgressHost.exit`):
//! a profile whose proxy is `{kind: "computer", memberId}` sends its traffic through that member's computer.
//!
//! The streams to the member's computer belong to the team connection (TS: `BrowserEgressMux` over WebRTC; Rust: the team
//! crate). The browser host therefore does not open them itself. `ComputerExit` is the `relay::Exit` for the member;
//! it asks a `ComputerLink` for one stream per connection and checks the target host like TS does
//! (`isBrowserEgressTargetHost`, golden-tested). `BridgeLink` is the link used by the host process: for each connection it
//! emits the event `egress.open {requestId, memberId, host, port, bridge, token}`; the team side opens the mux stream and
//! then either connects a plain TCP socket to `bridge` and sends the line `<token> <requestId>\n` (everything after that
//! line is the byte stream to the site), or calls the host method `egressRefuse {requestId, reason}` with one of
//! `address | lookup | connect | streams | closed` (the TS refusal reasons plus `closed` for "member offline").
//! The other end of the egress (this computer opening public sites for a member, TS `BrowserEgressClient`) is team work
//! and is not in this crate.

use crate::{
    Res, err,
    relay::{Exit, ExitConn, ExitError},
};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot},
};
use tokio_util::sync::CancellationToken;

/// `isBrowserEgressTargetHost`: 1..=253 chars; a dotted name (`[A-Za-z0-9_][A-Za-z0-9_-]{0,62}` labels, one optional
/// trailing dot) or anything made of hex digits, `:` and `.` (IP literals).
pub fn is_target_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || !host.is_ascii() {
        return false;
    }
    if host.bytes().all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.') {
        return true;
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    !name.is_empty()
        && name.split('.').all(|label| {
            let b = label.as_bytes();
            !b.is_empty()
                && b.len() <= 63
                && (b[0].is_ascii_alphanumeric() || b[0] == b'_')
                && b[1..].iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-')
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Address,
    Lookup,
    Connect,
    Streams,
    /// No connection to the member's computer (TS `BrowserEgressRefusedError("closed")`).
    Closed,
}

impl Refusal {
    pub fn parse(s: &str) -> Option<Refusal> {
        Some(match s {
            "address" => Refusal::Address,
            "lookup" => Refusal::Lookup,
            "connect" => Refusal::Connect,
            "streams" => Refusal::Streams,
            "closed" => Refusal::Closed,
            _ => return None,
        })
    }
}

pub trait ComputerLink: Send + Sync + 'static {
    fn open<'a>(&'a self, member_id: &'a str, host: &'a str, port: u16) -> BoxFuture<'a, Result<TcpStream, Refusal>>;
}

pub struct ComputerExit {
    member_id: String,
    link: Arc<dyn ComputerLink>,
}

impl ComputerExit {
    pub fn new(member_id: &str, link: Arc<dyn ComputerLink>) -> ComputerExit {
        ComputerExit { member_id: member_id.into(), link }
    }
}

impl Exit for ComputerExit {
    fn connect<'a>(&'a self, host: &'a str, port: u16) -> BoxFuture<'a, Result<ExitConn, ExitError>> {
        Box::pin(async move {
            if !is_target_host(host) {
                return Err(ExitError::Address);
            }
            match self.link.open(&self.member_id, host, port).await {
                Ok(stream) => Ok(ExitConn { stream: Box::new(stream), early: vec![] }),
                Err(Refusal::Address) => Err(ExitError::Address),
                Err(other) => Err(ExitError::Other(format!("The computer did not open the site ({other:?})."))),
            }
        })
    }
}

/// How long the team side has to answer one `egress.open` (TS: the egress client connects within 20 s).
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

type Waiter = oneshot::Sender<Result<TcpStream, Refusal>>;

pub struct BridgeLink {
    port: u16,
    token: String,
    events: mpsc::Sender<Value>,
    waiting: Arc<Mutex<HashMap<String, Waiter>>>,
    next: std::sync::atomic::AtomicU64,
    stop: CancellationToken,
    answer_timeout: Duration,
}

/// Equal secrets, compared in a time that does not depend on where they differ (the port is open to every local
/// program, so the token must not leak through timing).
fn same_secret(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl BridgeLink {
    pub async fn start(events: mpsc::Sender<Value>) -> Res<Arc<BridgeLink>> {
        Self::start_with(events, ANSWER_TIMEOUT).await
    }

    /// With a custom answer limit (tests use a short one or a paused clock).
    pub async fn start_with(events: mpsc::Sender<Value>, answer_timeout: Duration) -> Res<Arc<BridgeLink>> {
        use rand::RngCore;
        let mut raw = [0u8; 24];
        rand::rng().fill_bytes(&mut raw);
        let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let waiting: Arc<Mutex<HashMap<String, Waiter>>> = Arc::default();
        let stop = CancellationToken::new();
        let (w, t, tok) = (waiting.clone(), stop.clone(), token.clone());
        tokio::spawn(async move {
            loop {
                let (mut s, _) = tokio::select! {
                    _ = t.cancelled() => break,
                    a = listener.accept() => match a { Ok(a) => a, Err(_) => continue },
                };
                let (w, tok) = (w.clone(), tok.clone());
                tokio::spawn(async move {
                    // The handshake line is read byte by byte so no stream byte is lost.
                    let mut line = Vec::new();
                    let read = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
                        let mut b = [0u8; 1];
                        while line.len() < 128 {
                            if s.read_exact(&mut b).await.is_err() {
                                return false;
                            }
                            if b[0] == b'\n' {
                                return true;
                            }
                            line.push(b[0]);
                        }
                        false
                    })
                    .await;
                    if read != Ok(true) {
                        return;
                    }
                    let text = String::from_utf8_lossy(&line).to_string();
                    let mut parts = text.trim_end().split(' ');
                    let (Some(t), Some(id), None) = (parts.next(), parts.next(), parts.next()) else { return };
                    if !same_secret(t.as_bytes(), tok.as_bytes()) {
                        return;
                    }
                    let waiter = w.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
                    if let Some(waiter) = waiter {
                        let _ = waiter.send(Ok(s));
                    }
                });
            }
        });
        Ok(Arc::new(BridgeLink { port, token, events, waiting, next: Default::default(), stop, answer_timeout }))
    }

    pub fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// The team side could not open the stream.
    pub fn refuse(&self, request_id: &str, reason: Refusal) -> bool {
        match self.waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(request_id) {
            Some(w) => w.send(Err(reason)).is_ok(),
            None => false,
        }
    }

    pub fn close(&self) {
        self.stop.cancel();
        let all: Vec<_> = self.waiting.lock().unwrap_or_else(|e| e.into_inner()).drain().collect();
        for (_, w) in all {
            let _ = w.send(Err(Refusal::Closed));
        }
    }
}

impl Drop for BridgeLink {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl ComputerLink for BridgeLink {
    fn open<'a>(&'a self, member_id: &'a str, host: &'a str, port: u16) -> BoxFuture<'a, Result<TcpStream, Refusal>> {
        Box::pin(async move {
            if self.stop.is_cancelled() {
                return Err(Refusal::Closed);
            }
            let id = format!("e{}", self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1);
            let (tx, rx) = oneshot::channel();
            self.waiting.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), tx);
            let ev = crate::host::event("egress.open", json!({"requestId": id, "memberId": member_id, "host": host, "port": port, "bridge": self.address(), "token": self.token}));
            if self.events.send(ev).await.is_err() {
                self.waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                return Err(Refusal::Closed);
            }
            match tokio::time::timeout(self.answer_timeout, rx).await {
                Ok(Ok(r)) => r,
                Ok(Err(_)) => Err(Refusal::Closed),
                Err(_) => {
                    self.waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                    Err(Refusal::Connect)
                }
            }
        })
    }
}

/// Helper for the host: `egressRefuse {requestId, reason}`.
pub fn refuse_from_params(link: &BridgeLink, p: &Value) -> Res<bool> {
    let id = p["requestId"].as_str().filter(|s| !s.is_empty());
    let reason = p["reason"].as_str().and_then(Refusal::parse);
    match (id, reason) {
        (Some(id), Some(reason)) => Ok(link.refuse(id, reason)),
        _ => err("egressRefuse needs requestId and a reason (address, lookup, connect, streams, closed)."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_must_match_in_full() {
        assert!(same_secret(b"0a1b", b"0a1b"));
        assert!(!same_secret(b"0a1b", b"0a1c") && !same_secret(b"0a1b", b"0a1") && !same_secret(b"", b"0"));
        assert!(same_secret(b"", b""));
    }

    #[test]
    fn target_hosts() {
        for ok in ["example.com", "a", "a-b.c_d.e", "example.com.", "10.0.0.1", "::1", "fe80::1", "_x", "1.2.3", ".", "A.B", "a..b", ".a", "dead.beef"] {
            assert!(is_target_host(ok), "{ok}");
        }
        for bad in ["", "-a.com", "a b", "a/b", "ünï.com", "example.com..", "a.com:80", "[::1]", "g.com!"] {
            assert!(!is_target_host(bad), "{bad}");
        }
        assert!(!is_target_host(&"g".repeat(254)) && is_target_host(&"g".repeat(63)) && !is_target_host(&"g".repeat(64)));
    }
}
