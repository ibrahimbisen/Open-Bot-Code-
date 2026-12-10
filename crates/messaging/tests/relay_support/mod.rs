//! The mock of the signal service for the relay tests: its websocket, and on the same port its HTTP routes (the
//! Discord API proxy and the Telegram files). Local only: no real service is called.
#![allow(dead_code)]

use crate::common::{Reply, Request, read_request};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

pub const WAIT: Duration = Duration::from_secs(5);

pub type HttpHandler = Arc<dyn Fn(&Request) -> Reply + Send + Sync>;

/// The mock signal service: websocket upgrades become [`Peer`]s, other requests go to the HTTP handler.
pub struct Signal {
    pub url: String,
    pub origin: String,
    peers: mpsc::UnboundedReceiver<Peer>,
    requests: Arc<Mutex<Vec<Request>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Signal {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn is_upgrade(stream: &TcpStream) -> bool {
    let mut head = [0u8; 4096];
    for _ in 0..200 {
        let Ok(read) = stream.peek(&mut head).await else {
            return false;
        };
        let text = String::from_utf8_lossy(&head[..read]).to_ascii_lowercase();
        if text.contains("\r\n\r\n") || read == head.len() {
            return text.contains("upgrade: websocket");
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    false
}

impl Signal {
    pub async fn start(handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (to_test, peers) = mpsc::unbounded_channel();
        let requests: Arc<Mutex<Vec<Request>>> = Arc::default();
        let log = Arc::clone(&requests);
        let handler: HttpHandler = Arc::new(handler);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    continue;
                };
                let (to_test, log, handler) =
                    (to_test.clone(), Arc::clone(&log), Arc::clone(&handler));
                tokio::spawn(async move {
                    if is_upgrade(&stream).await {
                        if let Ok(socket) = tokio_tungstenite::accept_async(stream).await {
                            let _ = to_test.send(Peer { socket });
                        }
                        return;
                    }
                    while let Some(request) = read_request(&mut stream).await {
                        log.lock().unwrap().push(request.clone());
                        let reply = handler(&request);
                        let mut head = format!(
                            "HTTP/1.1 {} X\r\nContent-Length: {}\r\n",
                            reply.status,
                            reply.body.len()
                        );
                        for (name, value) in &reply.headers {
                            head.push_str(&format!("{name}: {value}\r\n"));
                        }
                        head.push_str("\r\n");
                        if stream.write_all(head.as_bytes()).await.is_err()
                            || stream.write_all(&reply.body).await.is_err()
                        {
                            return;
                        }
                    }
                });
            }
        });
        Self {
            url: format!("ws://{address}/v1/signal"),
            origin: format!("http://{address}"),
            peers,
            requests,
            task,
        }
    }

    pub async fn plain() -> Self {
        Self::start(|_| Reply::bytes(404, b"")).await
    }

    pub async fn peer(&mut self) -> Peer {
        timeout(WAIT, self.peers.recv())
            .await
            .expect("a socket in time")
            .expect("the mock runs")
    }

    /// No socket comes within `wait`.
    pub async fn quiet(&mut self, wait: Duration) -> bool {
        timeout(wait, self.peers.recv()).await.is_err()
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

pub struct Peer {
    pub socket: WebSocketStream<TcpStream>,
}

impl Peer {
    /// The next text frame. Pings are answered while it reads.
    pub async fn frame(&mut self) -> Value {
        let deadline = Instant::now() + WAIT;
        loop {
            match timeout_at(deadline, self.socket.next())
                .await
                .expect("a frame in time")
            {
                Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).unwrap(),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                other => panic!("no frame: {other:?}"),
            }
        }
    }

    /// No text frame comes within `wait`, and the socket stays. Pings are answered meanwhile.
    pub async fn silent(&mut self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        loop {
            match timeout_at(deadline, self.socket.next()).await {
                Err(_) => return true,
                Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => {}
                Ok(_) => return false,
            }
        }
    }

    pub async fn send(&mut self, value: Value) {
        self.socket
            .send(Message::text(value.to_string()))
            .await
            .unwrap();
    }

    /// The service closes the socket with `code`.
    pub async fn close(&mut self, code: u16) {
        let frame = CloseFrame {
            code: code.into(),
            reason: "".into(),
        };
        self.socket.send(Message::Close(Some(frame))).await.unwrap();
    }

    pub async fn ready(&mut self, capabilities: &[&str]) {
        self.send(json!({"type": "ready", "version": 1, "connectionId": null, "resumeToken": "r", "iceServers": [], "capabilities": capabilities}))
            .await;
    }

    /// The end of the socket: the close code when a close frame came, `None` when the connection just ended. A close
    /// frame is answered at once, as a real server does.
    pub async fn end(&mut self) -> Option<u16> {
        let deadline = Instant::now() + WAIT;
        loop {
            match timeout_at(deadline, self.socket.next())
                .await
                .expect("the end in time")
            {
                Some(Ok(Message::Close(frame))) => {
                    let _ = timeout_at(deadline, self.socket.flush()).await;
                    return frame.map(|frame| u16::from(frame.code));
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => return None,
            }
        }
    }
}
