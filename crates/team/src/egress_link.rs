//! The egress mux (`egress.rs`) with its sockets: one `EgressLink` per browser egress data channel.
//!
//! `egress.rs` is the state machine without I/O. This module drives it under tokio. Frames to send go to the channel
//! the caller reads (the WebRTC data channel lives with the caller), and frames from the channel come in through
//! `receive`. Each mux stream is piped to a TCP socket.
//!
//! - Browser side (`Role::Client`): `open_to_bridge` serves one `egress.open {requestId, memberId, host, port, bridge,
//!   token}` event of the Rust browser host (crates/browser `computer.rs`, `BridgeLink`). It opens a stream to
//!   `host:port` on the member's computer and connects to the loopback `bridge`. It then sends `<token> <requestId>\n`
//!   and pipes the bytes both ways. When the stream does not open, it gives the `BridgeRefusal` that the host takes as
//!   `egressRefuse {requestId, reason}`. This is the Rust form of the TypeScript `BrowserEgressHost.exit` +
//!   `src/main/team-api/browser-egress-bridge.ts`.
//! - Computer side (`Role::Host`): `serve` answers each `open` request of the peer with the given `Connector`. The
//!   public address rule of `BrowserEgressClient` (DNS lookup, public addresses only) is the connector's job.
//!
//! Flow control is the mux's: a socket is read only while the stream has credit, and credit goes back to the peer
//! once the bytes are written to the socket.

use crate::egress::{Event, Frame, Mux, OpenFailure, Output, Refusal, Role};
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc, oneshot, watch};

/// How long the member's computer has to open a stream (the browser host waits 30 s for the whole answer).
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(25);
/// How long the loopback bridge has to take the connection.
pub const BRIDGE_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const READ_BYTES: usize = 64 * 1024;

/// The reason the browser host gets in `egressRefuse` (the mux refusals plus `closed` for "member offline").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeRefusal {
    Address,
    Lookup,
    Connect,
    Streams,
    Closed,
}

impl BridgeRefusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Address => "address",
            Self::Lookup => "lookup",
            Self::Connect => "connect",
            Self::Streams => "streams",
            Self::Closed => "closed",
        }
    }

    fn of_open(failure: OpenFailure) -> Self {
        match failure {
            OpenFailure::Closed => Self::Closed,
            OpenFailure::Refused(Refusal::Address) => Self::Address,
            OpenFailure::Refused(Refusal::Lookup) => Self::Lookup,
            OpenFailure::Refused(Refusal::Connect) => Self::Connect,
            OpenFailure::Refused(Refusal::Streams) => Self::Streams,
        }
    }
}

/// One `egress.open` event of the browser host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressOpen {
    pub request_id: String,
    pub member_id: String,
    pub host: String,
    pub port: u16,
    pub bridge: String,
    pub token: String,
}

impl EgressOpen {
    /// The event payload (`{requestId, memberId, host, port, bridge, token}`); `None` when a field is missing.
    pub fn from_event(event: &Value) -> Option<Self> {
        let text = |key: &str| event.get(key).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            request_id: text("requestId").filter(|id| !id.is_empty())?,
            member_id: text("memberId")?,
            host: text("host")?,
            port: event.get("port").and_then(Value::as_u64).and_then(|port| u16::try_from(port).ok())?,
            bridge: text("bridge")?,
            token: text("token")?,
        })
    }
}

/// The port of a `127.0.0.1:<port>` bridge address. Anything else is refused: the bridge never leaves this computer.
pub fn bridge_port(address: &str) -> Option<u16> {
    let port = address.strip_prefix("127.0.0.1:")?;
    if port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    port.parse::<u16>().ok().filter(|port| *port != 0)
}

/// Computer side: opens the site for a request, or says why not.
pub type Connector =
    Arc<dyn Fn(String, u16) -> Pin<Box<dyn Future<Output = Result<TcpStream, Refusal>> + Send>> + Send + Sync>;

enum ToSocket {
    Data(Vec<u8>),
    End,
}

/// The socket half of one stream.
struct StreamIo {
    to_socket: mpsc::UnboundedSender<ToSocket>,
    credit: Arc<Notify>,
    closed: watch::Sender<bool>,
}

struct LinkState {
    mux: Mux,
    opens: HashMap<u32, oneshot::Sender<Result<(), OpenFailure>>>,
    streams: HashMap<u32, StreamIo>,
    requests: Vec<(u32, String, u16)>,
    /// Set by `close` and by a failed mux: no new work starts.
    ended: bool,
}

/// One egress data channel: the mux, its streams and their sockets.
pub struct EgressLink {
    state: Mutex<LinkState>,
    frames: mpsc::UnboundedSender<Frame>,
    requests: Notify,
}

impl EgressLink {
    /// A link and the frames it sends; the caller writes them to the data channel in order.
    pub fn new(role: Role) -> (Arc<Self>, mpsc::UnboundedReceiver<Frame>) {
        let (frames, out) = mpsc::unbounded_channel();
        let state = LinkState {
            mux: Mux::new(role),
            opens: HashMap::new(),
            streams: HashMap::new(),
            requests: Vec::new(),
            ended: false,
        };
        (Arc::new(Self { state: Mutex::new(state), frames, requests: Notify::new() }), out)
    }

    fn lock(&self) -> MutexGuard<'_, LinkState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// One frame from the data channel.
    pub fn receive(&self, frame: &Frame) {
        let mut state = self.lock();
        let outputs = state.mux.receive(frame);
        self.apply(&mut state, outputs);
    }

    /// The data channel closed: every stream and open ends.
    pub fn close(&self) {
        let mut state = self.lock();
        state.ended = true;
        let outputs = state.mux.close();
        self.apply(&mut state, outputs);
        self.requests.notify_waiters();
        self.requests.notify_one();
    }

    pub fn closed(&self) -> bool {
        let state = self.lock();
        state.ended || state.mux.closed()
    }

    pub fn stream_count(&self) -> usize {
        self.lock().streams.len()
    }

    /// Runs the outputs of the mux: frames go out, events go to the streams. A frame that cannot be sent (the
    /// caller dropped the receiver) fails the mux, like a rejected `send` in TypeScript.
    fn apply(&self, state: &mut LinkState, outputs: Vec<Output>) {
        let mut queue = outputs;
        while !queue.is_empty() {
            let mut failed = false;
            for output in std::mem::take(&mut queue) {
                match output {
                    Output::Send(frame) => failed |= self.frames.send(frame).is_err(),
                    Output::Event(event) => self.event(state, event),
                }
            }
            if failed && !state.mux.closed() {
                queue = state.mux.send_failed();
            }
        }
    }

    fn event(&self, state: &mut LinkState, event: Event) {
        match event {
            Event::Request { stream_id, host, port } => {
                state.requests.push((stream_id, host, port));
                self.requests.notify_one();
            }
            Event::Data { stream_id, bytes } => {
                if let Some(io) = state.streams.get(&stream_id) {
                    let _ = io.to_socket.send(ToSocket::Data(bytes));
                }
            }
            Event::EndOfInput { stream_id } => {
                if let Some(io) = state.streams.get(&stream_id) {
                    let _ = io.to_socket.send(ToSocket::End);
                }
            }
            Event::Opened { stream_id } => {
                if let Some(answer) = state.opens.remove(&stream_id) {
                    let _ = answer.send(Ok(()));
                }
            }
            Event::OpenFailed { stream_id, failure } => {
                if let Some(answer) = state.opens.remove(&stream_id) {
                    let _ = answer.send(Err(failure));
                }
            }
            Event::StreamClosed { stream_id } => {
                if let Some(io) = state.streams.remove(&stream_id) {
                    let _ = io.closed.send(true);
                    io.credit.notify_one();
                }
            }
            Event::CreditAvailable { stream_id } => {
                if let Some(io) = state.streams.get(&stream_id) {
                    io.credit.notify_one();
                }
            }
            Event::Failed => {
                state.ended = true;
                self.requests.notify_waiters();
                self.requests.notify_one();
            }
        }
    }

    /// A stream entry for `id`: bytes from the peer wait in its queue until the socket is there.
    fn add_stream(state: &mut LinkState, id: u32) -> StreamParts {
        let (to_socket, from_mux) = mpsc::unbounded_channel();
        let credit = Arc::new(Notify::new());
        let (closed, closed_rx) = watch::channel(false);
        state.streams.insert(id, StreamIo { to_socket, credit: credit.clone(), closed });
        StreamParts { id, from_mux, credit, closed: closed_rx }
    }

    /// Browser side: serve one `egress.open` of the browser host. `Ok` once the bytes flow; the refusal otherwise.
    pub async fn open_to_bridge(self: &Arc<Self>, open: &EgressOpen) -> Result<(), BridgeRefusal> {
        self.open_to_bridge_with(open, OPEN_TIMEOUT).await
    }

    /// `open_to_bridge` with another open limit (tests).
    pub async fn open_to_bridge_with(
        self: &Arc<Self>,
        open: &EgressOpen,
        open_timeout: Duration,
    ) -> Result<(), BridgeRefusal> {
        let port = bridge_port(&open.bridge).ok_or(BridgeRefusal::Connect)?;
        // `BrowserEgressHost.exit` checks the target before it opens a stream.
        if !crate::egress::is_target_host(&open.host) {
            return Err(BridgeRefusal::Address);
        }
        let (parts, answer) = {
            let mut state = self.lock();
            if state.ended {
                return Err(BridgeRefusal::Closed);
            }
            let (id, outputs) = state.mux.open(&open.host, open.port).map_err(BridgeRefusal::of_open)?;
            let (tx, rx) = oneshot::channel();
            state.opens.insert(id, tx);
            let parts = Self::add_stream(&mut state, id);
            self.apply(&mut state, outputs);
            (parts, rx)
        };
        let id = parts.id;
        match tokio::time::timeout(open_timeout, answer).await {
            Ok(Ok(Ok(()))) => {}
            // A peer that answers the open with `close` leaves the stream in the mux (silent, read side ended):
            // end it here, or it holds one of the 256 stream places for the life of the channel.
            Ok(Ok(Err(failure))) => {
                self.destroy(id);
                return Err(BridgeRefusal::of_open(failure));
            }
            Ok(Err(_)) => {
                self.destroy(id);
                return Err(BridgeRefusal::Closed);
            }
            Err(_) => {
                let mut state = self.lock();
                state.opens.remove(&id);
                let outputs = state.mux.cancel_open(id);
                self.apply(&mut state, outputs);
                return Err(BridgeRefusal::Connect);
            }
        }
        let connected = tokio::time::timeout(BRIDGE_CONNECT_TIMEOUT, TcpStream::connect(("127.0.0.1", port))).await;
        let Ok(Ok(mut socket)) = connected else {
            self.destroy(id);
            return Err(BridgeRefusal::Connect);
        };
        let _ = socket.set_nodelay(true);
        let line = format!("{} {}\n", open.token, open.request_id);
        if socket.write_all(line.as_bytes()).await.is_err() {
            self.destroy(id);
            return Err(BridgeRefusal::Connect);
        }
        self.pipe(parts, socket);
        Ok(())
    }

    /// Computer side: answer every `open` request of the peer with `connect`, until the link closes.
    pub async fn serve(self: Arc<Self>, connect: Connector) {
        loop {
            let notified = self.requests.notified();
            let (next, ended) = {
                let mut state = self.lock();
                let next = if state.requests.is_empty() { None } else { Some(state.requests.remove(0)) };
                (next, state.ended || state.mux.closed())
            };
            match next {
                Some((id, host, port)) => {
                    let link = self.clone();
                    let connect = connect.clone();
                    tokio::spawn(async move { link.answer(id, host, port, connect).await });
                }
                None if ended => return,
                None => notified.await,
            }
        }
    }

    async fn answer(self: Arc<Self>, id: u32, host: String, port: u16, connect: Connector) {
        let parts = {
            let mut state = self.lock();
            if !state.mux.has_stream(id) {
                return;
            }
            Self::add_stream(&mut state, id)
        };
        match connect(host, port).await {
            Ok(socket) => {
                {
                    let mut state = self.lock();
                    if !state.mux.has_stream(id) {
                        return;
                    }
                    let outputs = state.mux.accept(id);
                    self.apply(&mut state, outputs);
                }
                self.pipe(parts, socket);
            }
            Err(reason) => {
                let mut state = self.lock();
                state.streams.remove(&id);
                let outputs = state.mux.refuse(id, reason);
                self.apply(&mut state, outputs);
            }
        }
    }

    fn destroy(&self, id: u32) {
        let mut state = self.lock();
        let outputs = state.mux.destroy(id);
        self.apply(&mut state, outputs);
    }

    /// Two tasks per stream: peer bytes to the socket (credit back once written), socket bytes to the peer (as the
    /// credit allows). The stream ends when the socket fails or closes, or when the mux closes the stream.
    fn pipe(self: &Arc<Self>, parts: StreamParts, socket: TcpStream) {
        let StreamParts { id, mut from_mux, credit, closed } = parts;
        let (mut reader, mut writer) = socket.into_split();
        let link = self.clone();
        let mut closed_w = closed.clone();
        tokio::spawn(async move {
            loop {
                let next = tokio::select! {
                    next = from_mux.recv() => next,
                    _ = closed_w.wait_for(|closed| *closed) => None,
                };
                match next {
                    Some(ToSocket::Data(bytes)) => {
                        if writer.write_all(&bytes).await.is_err() {
                            link.destroy(id);
                            break;
                        }
                        let mut state = link.lock();
                        let outputs = state.mux.consumed(id);
                        link.apply(&mut state, outputs);
                    }
                    Some(ToSocket::End) => {
                        // The peer is done. `allowHalfOpen: false` (TypeScript): the stream ends with it, after the
                        // bytes before the end reached the socket.
                        let _ = writer.shutdown().await;
                        link.destroy(id);
                        break;
                    }
                    None => {
                        let _ = writer.shutdown().await;
                        break;
                    }
                }
            }
        });
        let link = self.clone();
        let mut closed_r = closed;
        tokio::spawn(async move {
            let mut buffer = vec![0u8; READ_BYTES];
            loop {
                let read = tokio::select! {
                    read = reader.read(&mut buffer) => read,
                    _ = closed_r.wait_for(|closed| *closed) => return,
                };
                let n = match read {
                    Ok(0) => {
                        let mut state = link.lock();
                        let outputs = state.mux.finish(id);
                        link.apply(&mut state, outputs);
                        // `allowHalfOpen: false`: once this side ended, the stream is done.
                        let outputs = state.mux.destroy(id);
                        link.apply(&mut state, outputs);
                        return;
                    }
                    Ok(n) => n,
                    Err(_) => {
                        link.destroy(id);
                        return;
                    }
                };
                let mut offset = 0;
                while offset < n {
                    let waiting = credit.notified();
                    let gone = {
                        let mut state = link.lock();
                        let written = state.mux.write(id, &buffer[offset..n]);
                        offset += written.taken;
                        link.apply(&mut state, written.outputs);
                        !state.mux.has_stream(id)
                    };
                    if gone {
                        return;
                    }
                    if offset < n {
                        tokio::select! {
                            _ = waiting => {}
                            _ = closed_r.wait_for(|closed| *closed) => return,
                        }
                    }
                }
            }
        });
    }
}

struct StreamParts {
    id: u32,
    from_mux: mpsc::UnboundedReceiver<ToSocket>,
    credit: Arc<Notify>,
    closed: watch::Receiver<bool>,
}
