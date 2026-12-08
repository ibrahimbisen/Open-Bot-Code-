//! Wire messages. One JSON object per line.
//!
//! Client to server: `{"id": 1, "method": "explorer:stat", "params": {...}}`.
//! A message without `id` is a notification (`$/cancel` with `{"id": N}` is the only one).
//! Server to client: `{"id": 1, "result": ...}`, `{"id": 1, "error": {...}}`,
//! or an event `{"event": "channel", "payload": ...}`.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL_VERSION: u32 = 1;
/// Largest accepted frame (one line), in bytes.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub mod code {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL: i64 = -32603;
    pub const BUSY: i64 = -32001;
    pub const FRAME_TOO_LARGE: i64 = -32002;
    pub const SHUTTING_DOWN: i64 = -32003;
    pub const CANCELLED: i64 = -32800;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Id {
    Num(u64),
    Str(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), data: None }
    }
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(code::INVALID_PARAMS, message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(code::INTERNAL, message)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Incoming {
    #[serde(default)]
    pub id: Option<Id>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Outgoing {
    Result { id: Id, result: Value },
    Error { id: Option<Id>, error: RpcError },
    Event { event: String, payload: Value },
}

impl Outgoing {
    pub fn event(event: impl Into<String>, payload: Value) -> Self {
        Outgoing::Event { event: event.into(), payload }
    }
}

/// Parse one frame. A syntax error is a parse error; a wrong shape is an invalid request.
pub fn parse_incoming(frame: &[u8]) -> Result<Incoming, RpcError> {
    serde_json::from_slice::<Incoming>(frame).map_err(|error| {
        let code = if error.is_syntax() || error.is_eof() { code::PARSE_ERROR } else { code::INVALID_REQUEST };
        RpcError::new(code, format!("Cannot read the request: {error}"))
    })
}

/// Encode one message as a line, with the trailing newline.
pub fn encode(message: &Outgoing) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(message).unwrap_or_else(|_| b"{\"error\":{\"code\":-32603,\"message\":\"encode failed\"},\"id\":null}".to_vec());
    bytes.push(b'\n');
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_request_and_notification() {
        let request = parse_incoming(br#"{"id":7,"method":"echo","params":{"a":1}}"#).unwrap();
        assert_eq!(request.id, Some(Id::Num(7)));
        assert_eq!(request.params, json!({"a":1}));
        let note = parse_incoming(br#"{"method":"$/cancel","params":{"id":7}}"#).unwrap();
        assert_eq!(note.id, None);
    }

    #[test]
    fn missing_params_become_null() {
        assert_eq!(parse_incoming(br#"{"id":"a","method":"ping"}"#).unwrap().params, Value::Null);
    }

    #[test]
    fn classifies_errors() {
        assert_eq!(parse_incoming(b"{nope").unwrap_err().code, code::PARSE_ERROR);
        assert_eq!(parse_incoming(br#"{"id":1}"#).unwrap_err().code, code::INVALID_REQUEST);
        assert_eq!(parse_incoming(br#"[1]"#).unwrap_err().code, code::INVALID_REQUEST);
    }

    #[test]
    fn encodes_each_shape() {
        let line = encode(&Outgoing::Result { id: Id::Num(1), result: json!(true) });
        assert_eq!(line, b"{\"id\":1,\"result\":true}\n");
        let line = encode(&Outgoing::Error { id: None, error: RpcError::new(1, "x") });
        assert_eq!(line, b"{\"id\":null,\"error\":{\"code\":1,\"message\":\"x\"}}\n");
        let line = encode(&Outgoing::event("a:b", json!([1])));
        assert_eq!(line, b"{\"event\":\"a:b\",\"payload\":[1]}\n");
    }
}
