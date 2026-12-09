//! Browser egress: the `browser-egress-v1` frame codec (`packages/contracts/src/team-protocol/browser-egress-v1.ts`)
//! and the stream multiplexer state machine (`src/main/browser-egress-mux.ts`).
//!
//! The mux has no I/O. Every method returns `Output`s in order: frames to send on the data channel, and events for the
//! caller (open a socket for a request, hand bytes to a reader, close a socket). The caller owns the sockets and the
//! channel, so the same code runs under tokio, in a test, or behind `codebot-core`. TypeScript keeps one `Duplex` per
//! stream; here a stream is a number and its flow control lives in `Mux`.
//!
//! Flow control (same as TS): each side starts with a 256 KiB send credit and a 256 KiB receive window. A write sends
//! at most 64 KiB per frame and never more than the credit. The reader returns credit with `consumed` once the bytes
//! reached the consumer. Data over the receive window, a credit over the window, a bad frame or a frame of the wrong
//! role is a protocol violation: the mux closes every stream and reports `Event::Failed`.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

pub const CAPABILITY: &str = "browser-egress-v1";
pub const CHANNEL: &str = "codebot.browser-egress.v1";
pub const MAX_STREAMS: usize = 256;
pub const WINDOW_BYTES: usize = 256 * 1024;
pub const MAX_DATA_BYTES: usize = 64 * 1024;
const MAX_STREAM_ID: u64 = 0xffff_ffff;
const MSG_INVALID_FRAME: &str = "Invalid browser egress frame.";
const MSG_INVALID_DATA: &str = "Invalid browser egress data.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Refusal {
    Address,
    Lookup,
    Connect,
    Streams,
}

impl Refusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Address => "address",
            Self::Lookup => "lookup",
            Self::Connect => "connect",
            Self::Streams => "streams",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "address" => Self::Address,
            "lookup" => Self::Lookup,
            "connect" => Self::Connect,
            "streams" => Self::Streams,
            _ => return None,
        })
    }
}

/// Why an open did not give a stream: the peer refused (`BrowserEgressRefusedError.reason`) or the mux closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenFailure {
    Refused(Refusal),
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    Open { stream_id: u32, host: String, port: u16 },
    Opened { stream_id: u32 },
    Refused { stream_id: u32, reason: Refusal },
    Credit { stream_id: u32, bytes: u32 },
    Close { stream_id: u32 },
}

impl Control {
    pub fn stream_id(&self) -> u32 {
        match self {
            Self::Open { stream_id, .. }
            | Self::Opened { stream_id }
            | Self::Refused { stream_id, .. }
            | Self::Credit { stream_id, .. }
            | Self::Close { stream_id } => *stream_id,
        }
    }
}

/// A frame on the data channel: text for control, binary for data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Control(String),
    Data(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecError(pub &'static str);

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for CodecError {}

fn valid_stream_id(id: u32) -> bool {
    id >= 1
}

/// `value` is a JSON number with a whole value in `min..=max`: `isNumber(v) && Number.isInteger(v)` plus the bounds.
fn whole_number(value: Option<&Value>, min: u64, max: u64) -> Option<u64> {
    let number = value?.as_f64()?;
    if !number.is_finite() || number.fract() != 0.0 || number < min as f64 || number > max as f64 {
        return None;
    }
    Some(number as u64)
}

/// `isBrowserEgressTargetHost`: 1 to 253 characters; a dotted name (labels of 1 to 63 characters from letters, digits,
/// `_` and inner `-`, with one optional trailing dot) or a text of hex digits, `:` and `.` (an IP address).
pub fn is_target_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    if host.bytes().all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.') {
        return true;
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    if name.is_empty() {
        return false;
    }
    name.split('.').all(|label| {
        let bytes = label.as_bytes();
        !bytes.is_empty()
            && bytes.len() <= 63
            && (bytes[0].is_ascii_alphanumeric() || bytes[0] == b'_')
            && bytes[1..].iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
    })
}

pub fn encode_control(message: &Control) -> String {
    let text = |value: &str| serde_json::to_string(value).unwrap_or_default();
    match message {
        Control::Open { stream_id, host, port } => {
            format!("{{\"type\":\"open\",\"streamId\":{stream_id},\"host\":{},\"port\":{port}}}", text(host))
        }
        Control::Opened { stream_id } => format!("{{\"type\":\"opened\",\"streamId\":{stream_id}}}"),
        Control::Refused { stream_id, reason } => {
            format!("{{\"type\":\"refused\",\"streamId\":{stream_id},\"reason\":\"{}\"}}", reason.as_str())
        }
        Control::Credit { stream_id, bytes } => {
            format!("{{\"type\":\"credit\",\"streamId\":{stream_id},\"bytes\":{bytes}}}")
        }
        Control::Close { stream_id } => format!("{{\"type\":\"close\",\"streamId\":{stream_id}}}"),
    }
}

pub fn decode_control(text: &str) -> Result<Control, CodecError> {
    let invalid = || CodecError(MSG_INVALID_FRAME);
    let value: Value = serde_json::from_str(text).map_err(|_| invalid())?;
    let record = value.as_object().ok_or_else(invalid)?;
    let id = whole_number(record.get("streamId"), 1, MAX_STREAM_ID).ok_or_else(invalid)? as u32;
    let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "open" => {
            let host = record.get("host").and_then(Value::as_str).filter(|host| is_target_host(host));
            let port = whole_number(record.get("port"), 1, 65_535);
            match (host, port) {
                (Some(host), Some(port)) => {
                    Ok(Control::Open { stream_id: id, host: host.to_string(), port: port as u16 })
                }
                _ => Err(invalid()),
            }
        }
        "opened" => Ok(Control::Opened { stream_id: id }),
        "refused" => {
            let reason = record.get("reason").and_then(Value::as_str).and_then(Refusal::parse).ok_or_else(invalid)?;
            Ok(Control::Refused { stream_id: id, reason })
        }
        "credit" => {
            let bytes = whole_number(record.get("bytes"), 1, WINDOW_BYTES as u64).ok_or_else(invalid)?;
            Ok(Control::Credit { stream_id: id, bytes: bytes as u32 })
        }
        "close" => Ok(Control::Close { stream_id: id }),
        _ => Err(invalid()),
    }
}

/// A data frame: the stream id as 4 bytes big endian, then 1 to 64 KiB of bytes.
pub fn encode_data(id: u32, data: &[u8]) -> Result<Vec<u8>, CodecError> {
    if !valid_stream_id(id) || data.is_empty() || data.len() > MAX_DATA_BYTES {
        return Err(CodecError(MSG_INVALID_DATA));
    }
    let mut frame = Vec::with_capacity(4 + data.len());
    frame.extend_from_slice(&id.to_be_bytes());
    frame.extend_from_slice(data);
    Ok(frame)
}

pub fn decode_data(frame: &[u8]) -> Result<(u32, &[u8]), CodecError> {
    if frame.len() <= 4 || frame.len() > 4 + MAX_DATA_BYTES {
        return Err(CodecError(MSG_INVALID_DATA));
    }
    let id = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]);
    if !valid_stream_id(id) {
        return Err(CodecError(MSG_INVALID_DATA));
    }
    Ok((id, &frame[4..]))
}

/// Which end of the channel this mux is. The host side takes requests (`onRequest` in TS); the client side opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Opens streams (the browser side). Receiving `open` is a violation.
    Client,
    /// Accepts streams (the computer side). Receiving `opened` or `refused` is a violation.
    Host,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Host: a peer asks for a connection. Connect, then call `accept` or `refuse`.
    Request { stream_id: u32, host: String, port: u16 },
    /// Bytes for the reader of the stream.
    Data { stream_id: u32, bytes: Vec<u8> },
    /// The peer closed: no more bytes will come. Call `destroy` when the reader is done.
    EndOfInput { stream_id: u32 },
    /// Client: the open worked.
    Opened { stream_id: u32 },
    /// Client: the open failed.
    OpenFailed { stream_id: u32, failure: OpenFailure },
    /// The stream is gone: close its socket and drop its buffers.
    StreamClosed { stream_id: u32 },
    /// A writer that waited for credit can write again.
    CreditAvailable { stream_id: u32 },
    /// The mux closed after a violation or a failed send (`onFailure`). Every stream is already `StreamClosed`.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Send(Frame),
    Event(Event),
}

fn control(message: Control) -> Output {
    Output::Send(Frame::Control(encode_control(&message)))
}

#[derive(Debug)]
struct Stream {
    credit: usize,
    window: usize,
    unacknowledged: usize,
    silent: bool,
    close_sent: bool,
    read_ended: bool,
}

impl Stream {
    fn new() -> Self {
        Self {
            credit: WINDOW_BYTES,
            window: WINDOW_BYTES,
            unacknowledged: 0,
            silent: false,
            close_sent: false,
            read_ended: false,
        }
    }
}

/// What `write` did: frames to send (in the output list) and how many bytes it took. When `taken < bytes.len()` the
/// stream has no credit left: keep the rest and call `write` again on `Event::CreditAvailable`.
#[derive(Debug, PartialEq, Eq)]
pub struct Written {
    pub taken: usize,
    pub outputs: Vec<Output>,
}

#[derive(Debug)]
pub struct Mux {
    role: Role,
    streams: HashMap<u32, Stream>,
    pending: HashSet<u32>,
    next_stream_id: u32,
    closed: bool,
}

impl Mux {
    pub fn new(role: Role) -> Self {
        Self { role, streams: HashMap::new(), pending: HashSet::new(), next_stream_id: 1, closed: false }
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    pub fn stream_count(&self) -> usize {
        self.streams.len()
    }

    pub fn has_stream(&self, id: u32) -> bool {
        self.streams.contains_key(&id)
    }

    /// `open(host, port, signal)`: a stream id and the `open` frame. An open that is not answered stays pending: end
    /// it with `cancel_open` (the abort signal) or let `opened`/`refused`/`close` answer it.
    pub fn open(&mut self, host: &str, port: u16) -> Result<(u32, Vec<Output>), OpenFailure> {
        if self.closed {
            return Err(OpenFailure::Closed);
        }
        if self.streams.len() >= MAX_STREAMS {
            return Err(OpenFailure::Refused(Refusal::Streams));
        }
        let id = self.next_stream_id;
        self.next_stream_id = self.next_stream_id.wrapping_add(1).max(1);
        self.streams.insert(id, Stream::new());
        self.pending.insert(id);
        Ok((id, vec![control(Control::Open { stream_id: id, host: host.to_string(), port })]))
    }

    /// The abort signal fired for a pending open: the stream is destroyed (a `close` goes out) and the open fails.
    pub fn cancel_open(&mut self, id: u32) -> Vec<Output> {
        if !self.pending.remove(&id) {
            return Vec::new();
        }
        let mut out = vec![Output::Event(Event::OpenFailed { stream_id: id, failure: OpenFailure::Closed })];
        out.extend(self.destroy(id));
        out
    }

    /// `stream.opened()`: the host answers a request.
    pub fn accept(&mut self, id: u32) -> Vec<Output> {
        if self.closed || !self.streams.contains_key(&id) {
            return Vec::new();
        }
        vec![control(Control::Opened { stream_id: id })]
    }

    /// `stream.refuse(reason)`: the host answers a request with a refusal and the stream ends without a `close`.
    pub fn refuse(&mut self, id: u32, reason: Refusal) -> Vec<Output> {
        let Some(stream) = self.streams.get_mut(&id) else { return Vec::new() };
        stream.silent = true;
        let mut out = Vec::new();
        if !self.closed {
            out.push(control(Control::Refused { stream_id: id, reason }));
        }
        out.extend(self.destroy(id));
        out
    }

    /// `_write`: send as much of `bytes` as the credit allows, in frames of at most 64 KiB.
    pub fn write(&mut self, id: u32, bytes: &[u8]) -> Written {
        let mut out = Vec::new();
        let mut offset = 0;
        let closed = self.closed;
        let Some(stream) = self.streams.get_mut(&id) else {
            // A destroyed stream takes the bytes and drops them (`if (this.#silent || this.destroyed) return`).
            return Written { taken: bytes.len(), outputs: out };
        };
        while offset < bytes.len() {
            if stream.silent || closed {
                return Written { taken: bytes.len(), outputs: out };
            }
            if stream.credit == 0 {
                break;
            }
            let size = (bytes.len() - offset).min(stream.credit).min(MAX_DATA_BYTES);
            stream.credit -= size;
            if let Ok(frame) = encode_data(id, &bytes[offset..offset + size]) {
                out.push(Output::Send(Frame::Data(frame)));
            }
            offset += size;
        }
        Written { taken: offset, outputs: out }
    }

    /// `_read`: the reader took the bytes of earlier `Event::Data`; give the credit back.
    pub fn consumed(&mut self, id: u32) -> Vec<Output> {
        let closed = self.closed;
        let Some(stream) = self.streams.get_mut(&id) else { return Vec::new() };
        if stream.unacknowledged == 0 || stream.silent {
            return Vec::new();
        }
        let bytes = stream.unacknowledged;
        stream.unacknowledged = 0;
        stream.window += bytes;
        if closed {
            return Vec::new();
        }
        vec![control(Control::Credit { stream_id: id, bytes: bytes as u32 })]
    }

    /// `_final`: the local side wrote everything and ends: tell the peer and end the read side.
    pub fn finish(&mut self, id: u32) -> Vec<Output> {
        let mut out = self.send_close(id);
        out.extend(self.end_read(id));
        out
    }

    /// `_destroy`: the local side is done with the stream (socket closed, error, or end of both directions).
    pub fn destroy(&mut self, id: u32) -> Vec<Output> {
        if !self.streams.contains_key(&id) {
            return Vec::new();
        }
        let mut out = self.send_close(id);
        self.streams.remove(&id);
        if self.pending.remove(&id) {
            out.push(Output::Event(Event::OpenFailed { stream_id: id, failure: OpenFailure::Closed }));
        }
        out.push(Output::Event(Event::StreamClosed { stream_id: id }));
        out.push(Output::Event(Event::CreditAvailable { stream_id: id }));
        out
    }

    /// `receive(frame)`: one frame from the channel.
    pub fn receive(&mut self, frame: &Frame) -> Vec<Output> {
        if self.closed {
            return Vec::new();
        }
        let mut out = Vec::new();
        if !self.receive_frame(frame, &mut out) {
            out.extend(self.fail());
        }
        out
    }

    /// A send on the channel failed (the `send` promise rejected): the mux fails.
    pub fn send_failed(&mut self) -> Vec<Output> {
        self.fail()
    }

    /// `close()`: no `Failed` event. Every pending open fails as closed and every stream is abandoned.
    pub fn close(&mut self) -> Vec<Output> {
        if self.closed {
            return Vec::new();
        }
        self.closed = true;
        let mut out = Vec::new();
        let mut pending: Vec<u32> = self.pending.drain().collect();
        pending.sort_unstable();
        for id in pending {
            out.push(Output::Event(Event::OpenFailed { stream_id: id, failure: OpenFailure::Closed }));
        }
        let mut ids: Vec<u32> = self.streams.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            self.streams.remove(&id);
            out.push(Output::Event(Event::StreamClosed { stream_id: id }));
            out.push(Output::Event(Event::CreditAvailable { stream_id: id }));
        }
        out
    }

    fn fail(&mut self) -> Vec<Output> {
        if self.closed {
            return Vec::new();
        }
        let mut out = self.close();
        out.push(Output::Event(Event::Failed));
        out
    }

    fn send_close(&mut self, id: u32) -> Vec<Output> {
        let closed = self.closed;
        let Some(stream) = self.streams.get_mut(&id) else { return Vec::new() };
        if stream.silent || stream.close_sent {
            return Vec::new();
        }
        stream.close_sent = true;
        if closed { Vec::new() } else { vec![control(Control::Close { stream_id: id })] }
    }

    fn end_read(&mut self, id: u32) -> Vec<Output> {
        let Some(stream) = self.streams.get_mut(&id) else { return Vec::new() };
        if stream.read_ended {
            return Vec::new();
        }
        stream.read_ended = true;
        vec![Output::Event(Event::EndOfInput { stream_id: id })]
    }

    /// `#receive`: false is a protocol violation.
    fn receive_frame(&mut self, frame: &Frame, out: &mut Vec<Output>) -> bool {
        let text = match frame {
            Frame::Data(bytes) => {
                let Ok((id, data)) = decode_data(bytes) else { return false };
                let Some(stream) = self.streams.get_mut(&id) else { return true };
                if data.len() > stream.window {
                    return false;
                }
                if stream.silent || stream.read_ended {
                    return true;
                }
                stream.window -= data.len();
                stream.unacknowledged += data.len();
                out.push(Output::Event(Event::Data { stream_id: id, bytes: data.to_vec() }));
                return true;
            }
            Frame::Control(text) => text,
        };
        let Ok(message) = decode_control(text) else { return false };
        let id = message.stream_id();
        match message {
            Control::Open { host, port, .. } => {
                if self.role != Role::Host || self.streams.contains_key(&id) {
                    return false;
                }
                if self.streams.len() >= MAX_STREAMS {
                    // The request stream never enters the map: refuse it at once, without a `close`.
                    out.push(control(Control::Refused { stream_id: id, reason: Refusal::Streams }));
                    return true;
                }
                self.streams.insert(id, Stream::new());
                out.push(Output::Event(Event::Request { stream_id: id, host, port }));
                true
            }
            Control::Opened { .. } => {
                if self.role == Role::Host {
                    return false;
                }
                if self.pending.remove(&id) {
                    out.push(Output::Event(Event::Opened { stream_id: id }));
                }
                true
            }
            Control::Refused { reason, .. } => {
                if self.role == Role::Host {
                    return false;
                }
                if self.pending.remove(&id) {
                    out.push(Output::Event(Event::OpenFailed { stream_id: id, failure: OpenFailure::Refused(reason) }));
                }
                if let Some(stream) = self.streams.get_mut(&id) {
                    stream.silent = true;
                    out.extend(self.destroy(id));
                }
                true
            }
            Control::Credit { bytes, .. } => {
                let Some(stream) = self.streams.get_mut(&id) else { return true };
                stream.credit += bytes as usize;
                if stream.credit > WINDOW_BYTES {
                    return false;
                }
                out.push(Output::Event(Event::CreditAvailable { stream_id: id }));
                true
            }
            Control::Close { .. } => {
                if self.pending.remove(&id) {
                    out.push(Output::Event(Event::OpenFailed { stream_id: id, failure: OpenFailure::Closed }));
                }
                if let Some(stream) = self.streams.get_mut(&id) {
                    stream.silent = true;
                    out.extend(self.end_read(id));
                    out.push(Output::Event(Event::CreditAvailable { stream_id: id }));
                }
                true
            }
        }
    }
}
