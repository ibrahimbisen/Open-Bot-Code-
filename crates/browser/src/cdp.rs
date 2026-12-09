//! Own async CDP client over one WebSocket with flattened sessions.
//!
//! Owned tasks: a writer and a reader, both stopped by one `CancellationToken` (cancelled when the
//! last `Cdp` clone drops, or by `close`). Pending calls fail at once when the socket closes.
use crate::{Res, err};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct Event {
    pub method: String,
    pub params: Value,
    pub session_id: Option<String>,
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

struct Inner {
    token: CancellationToken,
}
impl Drop for Inner {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

#[derive(Clone)]
pub struct Cdp {
    out: mpsc::Sender<String>,
    pending: Pending,
    next: Arc<AtomicU64>,
    events: broadcast::Sender<Event>,
    closed: watch::Receiver<bool>,
    inner: Arc<Inner>,
}

impl Cdp {
    pub async fn connect(ws_url: &str) -> Res<Cdp> {
        let (ws, _) = tokio_tungstenite::connect_async(ws_url).await?;
        let (mut sink, mut stream) = ws.split();
        let (out, mut rx) = mpsc::channel::<String>(1024);
        let pending: Pending = Arc::default();
        let (events, _) = broadcast::channel(4096);
        let (closed_tx, closed) = watch::channel(false);
        let token = CancellationToken::new();
        let t1 = token.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = t1.cancelled() => break,
                    m = rx.recv() => match m {
                        Some(text) => if sink.send(Message::text(text)).await.is_err() { break },
                        None => break,
                    },
                }
            }
            let _ = sink.close().await;
        });
        let (p2, ev2, t2) = (pending.clone(), events.clone(), token.clone());
        tokio::spawn(async move {
            loop {
                let msg = tokio::select! {
                    _ = t2.cancelled() => break,
                    m = stream.next() => match m { Some(Ok(m)) => m, _ => break },
                };
                let Message::Text(text) = msg else { continue };
                let Ok(v) = serde_json::from_str::<Value>(text.as_str()) else {
                    continue;
                };
                if let Some(id) = v.get("id").and_then(Value::as_u64) {
                    let tx = p2.lock().unwrap().remove(&id);
                    if let Some(tx) = tx {
                        let r = match v.get("error") {
                            Some(e) => Err(e
                                .get("message")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| e.to_string())),
                            None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        let _ = tx.send(r);
                    }
                } else if let Some(m) = v.get("method").and_then(Value::as_str) {
                    let _ = ev2.send(Event {
                        method: m.into(),
                        params: v.get("params").cloned().unwrap_or(Value::Null),
                        session_id: v.get("sessionId").and_then(Value::as_str).map(Into::into),
                    });
                }
            }
            let _ = closed_tx.send(true);
            let drained: Vec<_> = p2.lock().unwrap().drain().collect();
            for (_, tx) in drained {
                let _ = tx.send(Err("connection closed".into()));
            }
        });
        Ok(Cdp {
            out,
            pending,
            next: Arc::new(AtomicU64::new(1)),
            events,
            closed,
            inner: Arc::new(Inner { token }),
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    /// Resolves when the socket is gone (browser exited or closed).
    pub async fn wait_closed(&self) {
        let mut c = self.closed.clone();
        while !*c.borrow() {
            if c.changed().await.is_err() {
                break;
            }
        }
    }

    pub fn close(&self) {
        self.inner.token.cancel();
    }

    pub async fn send(&self, method: &str, params: Value, session: Option<&str>) -> Res<Value> {
        self.send_timeout(method, params, session, DEFAULT_TIMEOUT)
            .await
    }

    pub async fn send_timeout(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
        timeout: Duration,
    ) -> Res<Value> {
        if self.is_closed() {
            return err("connection closed");
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut msg = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        if self.out.send(msg.to_string()).await.is_err() {
            self.pending.lock().unwrap().remove(&id);
            return err("connection closed");
        }
        let res = tokio::time::timeout(timeout, rx).await;
        match res {
            Ok(Ok(Ok(v))) => Ok(v),
            // The CDP message as it is (Electron's `debugger.sendCommand` rejects with the same text, which TS shows).
            Ok(Ok(Err(e))) => err(e),
            Ok(Err(_)) => err("connection dropped"),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                err(format!("{method}: timeout"))
            }
        }
    }

    /// Wait for an event of this session (or any when None) matching `pred`. Subscribe BEFORE the
    /// action that causes the event, using `subscribe()`, and pass the receiver here.
    pub async fn wait_event(
        mut rx: broadcast::Receiver<Event>,
        session: Option<&str>,
        timeout: Duration,
        mut pred: impl FnMut(&Event) -> bool,
    ) -> Res<Event> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Ok(e)) => {
                    if session.is_none_or(|s| e.session_id.as_deref() == Some(s)) && pred(&e) {
                        return Ok(e);
                    }
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(_)) => return err("connection closed"),
                Err(_) => return err("wait timeout"),
            }
        }
    }
}
