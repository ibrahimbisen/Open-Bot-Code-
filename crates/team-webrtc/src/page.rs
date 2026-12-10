//! The page that owns the peer connections, as the bridge sees it. Electron hands the hidden page a `MessagePort`
//! (IPC channel `codebot-team-webrtc-port`) and both sides post structured-clone messages on it. Here:
//!
//! - [`PageHost`] opens the page (the shell: a hidden web view; tests: a fake page; the headless server: the native
//!   peer) and gives a [`PagePort`] to post commands on. The page's messages and the loss of the page arrive in the
//!   [`PageInbox`] in page order.
//! - [`PageMessage`] is one message: its fields (the JSON object of the structured-clone value without `data` when
//!   `data` is an `ArrayBuffer`) and the binary `data`.
//! - On the wire between the shell and the web view a message is one frame ([`encode_frame`], [`decode_frame`]):
//!   `CBW1`, the header length (u32, little-endian), the header (JSON), then the binary `data` when the header has
//!   `"$binary": true`. A text `data` stays in the header. Frames from the page also carry `"$seq"` (0, 1, 2, ...):
//!   separate `invoke` calls can arrive out of order, a `MessagePort` cannot, so [`Reorder`] puts them back in order.
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::{Map, Value};
use tokio::sync::mpsc;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The 4 bytes at the start of a frame.
pub const MAGIC: [u8; 4] = *b"CBW1";
const HEADER_START: usize = 8;
/// The header key that says the frame's rest is the message's binary `data`.
pub const BINARY_KEY: &str = "$binary";
/// The header key of a page frame's sequence number.
pub const SEQUENCE_KEY: &str = "$seq";

/// The `data` of a message: a string or an `ArrayBuffer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payload {
    Text(String),
    Binary(Vec<u8>),
}

impl Payload {
    /// `typeof data === "string"`.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Payload::Text(text) => Some(text),
            Payload::Binary(_) => None,
        }
    }

    pub fn as_binary(&self) -> Option<&[u8]> {
        match self {
            Payload::Text(_) => None,
            Payload::Binary(bytes) => Some(bytes),
        }
    }

    /// The size the bridge's frames count: UTF-8 bytes of a text (`Buffer.byteLength`), bytes of a buffer.
    pub fn byte_len(&self) -> usize {
        match self {
            Payload::Text(text) => text.len(),
            Payload::Binary(bytes) => bytes.len(),
        }
    }
}

impl From<String> for Payload {
    fn from(text: String) -> Self {
        Payload::Text(text)
    }
}

impl From<&str> for Payload {
    fn from(text: &str) -> Self {
        Payload::Text(text.to_string())
    }
}

impl From<Vec<u8>> for Payload {
    fn from(bytes: Vec<u8>) -> Self {
        Payload::Binary(bytes)
    }
}

/// One message between the bridge and the page.
#[derive(Debug, Clone, PartialEq)]
pub struct PageMessage {
    /// The message's fields; `data` is here when it is a string.
    pub fields: Map<String, Value>,
    /// The message's `data` when it is an `ArrayBuffer`.
    pub binary: Option<Vec<u8>>,
}

impl PageMessage {
    pub fn new(fields: Map<String, Value>) -> Self {
        Self { fields, binary: None }
    }

    /// The message with `data` set (a text goes into the fields, bytes beside them).
    pub fn with_data(mut fields: Map<String, Value>, data: Payload) -> Self {
        match data {
            Payload::Text(text) => {
                fields.insert("data".into(), Value::String(text));
                Self { fields, binary: None }
            }
            Payload::Binary(bytes) => {
                fields.remove("data");
                Self { fields, binary: Some(bytes) }
            }
        }
    }

    /// The `type` field.
    pub fn kind(&self) -> Option<&str> {
        self.fields.get("type").and_then(Value::as_str)
    }
}

/// The frame of a message; `sequence` is set on frames from the page.
pub fn encode_frame(message: &PageMessage, sequence: Option<u64>) -> Vec<u8> {
    let mut header = message.fields.clone();
    if message.binary.is_some() {
        header.insert(BINARY_KEY.into(), Value::Bool(true));
    }
    if let Some(sequence) = sequence {
        header.insert(SEQUENCE_KEY.into(), Value::from(sequence));
    }
    let header = serde_json::to_vec(&Value::Object(header)).unwrap_or_else(|_| b"{}".to_vec());
    let binary = message.binary.as_deref().unwrap_or_default();
    let mut frame = Vec::with_capacity(HEADER_START + header.len() + binary.len());
    frame.extend_from_slice(&MAGIC);
    frame.extend_from_slice(&(header.len() as u32).to_le_bytes());
    frame.extend_from_slice(&header);
    frame.extend_from_slice(binary);
    frame
}

/// A frame read back: the message and its sequence number (when it has one).
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedFrame {
    pub message: PageMessage,
    pub sequence: Option<u64>,
}

/// Reads a frame; `None` for bytes that are not a frame (wrong magic, a header that is not a JSON object, bytes after
/// the header without `"$binary"`).
pub fn decode_frame(frame: &[u8]) -> Option<DecodedFrame> {
    if frame.len() < HEADER_START || frame[..4] != MAGIC {
        return None;
    }
    let length = u32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]) as usize;
    let end = HEADER_START.checked_add(length)?;
    if end > frame.len() {
        return None;
    }
    let Ok(Value::Object(mut fields)) = serde_json::from_slice::<Value>(&frame[HEADER_START..end]) else {
        return None;
    };
    let binary = match fields.remove(BINARY_KEY) {
        Some(Value::Bool(true)) => {
            fields.remove("data");
            Some(frame[end..].to_vec())
        }
        Some(_) => return None,
        None if end != frame.len() => return None,
        None => None,
    };
    let sequence = match fields.remove(SEQUENCE_KEY) {
        Some(value) => Some(value.as_u64()?),
        None => None,
    };
    Some(DecodedFrame { message: PageMessage { fields, binary }, sequence })
}

/// What the page sends the bridge.
#[derive(Debug, Clone, PartialEq)]
pub enum PageEvent {
    /// A message, in page order.
    Message(PageMessage),
    /// The page is gone (`port.on("close")`, `render-process-gone`); the reason is for the log.
    Lost(String),
}

/// Where a page puts its messages (the receiving side of `port1.on("message")`).
#[derive(Debug, Clone)]
pub struct PageInbox(mpsc::UnboundedSender<PageEvent>);

impl PageInbox {
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<PageEvent>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self(sender), receiver)
    }

    /// Delivers a message; false when the bridge no longer listens.
    pub fn message(&self, message: PageMessage) -> bool {
        self.0.send(PageEvent::Message(message)).is_ok()
    }

    /// Reports the loss of the page.
    pub fn lost(&self, reason: impl Into<String>) -> bool {
        self.0.send(PageEvent::Lost(reason.into())).is_ok()
    }

    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
}

/// The bridge's side of an open page (`port1` and the window).
pub trait PagePort: Send + Sync {
    /// `port.postMessage(message)`; the error text when the page cannot take it.
    fn post(&self, message: PageMessage) -> Result<(), String>;
    /// `port.close()` and `window.destroy()`.
    fn close(&self);
    /// The liveness check's last step (`forcefullyCrashRenderer` unless the page shares its process with another
    /// window): true when the page was stopped (its loss then arrives in the inbox), false when it stays.
    fn force_stop(&self) -> bool;
}

/// Opens the hidden page.
pub trait PageHost: Send + Sync {
    /// Creates the page and resolves once it holds its end of the port (Electron: the window loaded and the port
    /// was posted). The page's messages go to `inbox`.
    fn open(&self, inbox: PageInbox) -> BoxFuture<'_, Result<Arc<dyn PagePort>, String>>;
}

/// Puts the frames of a page back in sequence order (frames before `next` are dropped as repeats).
#[derive(Debug, Default)]
pub struct Reorder {
    next: u64,
    waiting: BTreeMap<u64, PageMessage>,
}

/// More frames than this waiting for a gap: the page is broken (the shell then treats the page as lost).
pub const REORDER_LIMIT: usize = 4096;

impl Reorder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes a frame; returns the messages that are now in order. `Err` when too many frames wait for a gap.
    pub fn push(&mut self, sequence: u64, message: PageMessage) -> Result<Vec<PageMessage>, ()> {
        if sequence < self.next {
            return Ok(Vec::new());
        }
        self.waiting.insert(sequence, message);
        if self.waiting.len() > REORDER_LIMIT {
            return Err(());
        }
        let mut ready = Vec::new();
        while let Some(message) = self.waiting.remove(&self.next) {
            ready.push(message);
            self.next += 1;
        }
        Ok(ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            _ => Map::new(),
        }
    }

    #[test]
    fn frames_round_trip() {
        let text = PageMessage::with_data(fields(json!({"type": "data", "peerId": "p"})), Payload::Text("x".into()));
        let frame = encode_frame(&text, Some(7));
        let decoded = decode_frame(&frame).unwrap();
        assert_eq!(decoded.sequence, Some(7));
        assert_eq!(decoded.message, text);

        let bytes = PageMessage::with_data(fields(json!({"type": "data"})), Payload::Binary(vec![0, 1, 2, 255]));
        let frame = encode_frame(&bytes, None);
        let decoded = decode_frame(&frame).unwrap();
        assert_eq!(decoded.sequence, None);
        assert_eq!(decoded.message.binary.as_deref(), Some(&[0u8, 1, 2, 255][..]));
        assert_eq!(decoded.message, bytes);

        let empty = PageMessage::with_data(fields(json!({"type": "data"})), Payload::Binary(Vec::new()));
        assert_eq!(decode_frame(&encode_frame(&empty, None)).unwrap().message.binary, Some(Vec::new()));
    }

    #[test]
    fn broken_frames_are_refused() {
        assert!(decode_frame(b"CBW").is_none());
        assert!(decode_frame(b"XXXX\0\0\0\0").is_none());
        let mut frame = encode_frame(&PageMessage::new(fields(json!({"type": "x"}))), None);
        frame.push(1);
        assert!(decode_frame(&frame).is_none(), "bytes after a header without $binary");
        let mut array = b"CBW1".to_vec();
        array.extend_from_slice(&2u32.to_le_bytes());
        array.extend_from_slice(b"[]");
        assert!(decode_frame(&array).is_none());
        let mut long = b"CBW1".to_vec();
        long.extend_from_slice(&100u32.to_le_bytes());
        long.extend_from_slice(b"{}");
        assert!(decode_frame(&long).is_none());
    }

    #[test]
    fn reorder_delivers_in_sequence() {
        let message = |n: u64| PageMessage::new(fields(json!({ "n": n })));
        let mut reorder = Reorder::new();
        assert!(reorder.push(1, message(1)).unwrap().is_empty());
        assert!(reorder.push(2, message(2)).unwrap().is_empty());
        let ready = reorder.push(0, message(0)).unwrap();
        assert_eq!(ready, vec![message(0), message(1), message(2)]);
        assert!(reorder.push(1, message(1)).unwrap().is_empty(), "a repeat is dropped");
        assert_eq!(reorder.push(3, message(3)).unwrap(), vec![message(3)]);
    }
}
