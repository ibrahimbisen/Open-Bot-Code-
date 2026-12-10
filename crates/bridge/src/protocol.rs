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

/// A frame that is not a request: the error, and the id of the request when the frame shows one. The answer carries
/// that id, so the caller settles its request now instead of waiting for its time limit.
#[derive(Debug, Clone, PartialEq)]
pub struct BadFrame {
    pub id: Option<Id>,
    pub error: RpcError,
}

/// The id of a request, when the JSON value can be one (a whole number from 0 to `u64::MAX`, or a string).
fn request_id(value: Value) -> Option<Id> {
    match value {
        Value::Number(number) => number.as_u64().map(Id::Num),
        Value::String(text) => Some(Id::Str(text)),
        _ => None,
    }
}

/// The request id at the start of a frame that cannot be read (or of the first bytes of a frame over the size limit).
pub fn leading_id(frame: &[u8]) -> Option<Id> {
    crate::line_json::leading_id(frame).and_then(request_id)
}

/// Parse one frame. Text from `JSON.stringify` is read like `JSON.parse` reads it, except that a lone UTF-16 surrogate
/// becomes U+FFFD (see [`crate::line_json`]). A frame that is not JSON is a parse error; a wrong shape is an invalid
/// request. Both keep the request id when the frame shows one. (The error is boxed: it is rare and large.)
pub fn parse_incoming(frame: &[u8]) -> Result<Incoming, Box<BadFrame>> {
    let value = crate::line_json::parse_value(frame).map_err(|error| {
        Box::new(BadFrame { id: leading_id(frame), error: RpcError::new(code::PARSE_ERROR, format!("Cannot read the request: {error}")) })
    })?;
    let invalid = |id: Option<Id>, why: &str| {
        Box::new(BadFrame { id, error: RpcError::new(code::INVALID_REQUEST, format!("Cannot read the request: {why}")) })
    };
    let Value::Object(mut fields) = value else {
        return Err(invalid(None, "it is not a JSON object"));
    };
    let id = match fields.remove("id") {
        None | Some(Value::Null) => None,
        Some(id) => Some(request_id(id).ok_or_else(|| invalid(None, "the id is not a whole number or a string"))?),
    };
    let method = match fields.remove("method") {
        Some(Value::String(method)) => method,
        Some(_) => return Err(invalid(id, "the method is not a string")),
        None => return Err(invalid(id, "missing field `method`")),
    };
    let params = fields.remove("params").unwrap_or(Value::Null);
    Ok(Incoming { id, method, params })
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
        let error = |frame: &[u8]| parse_incoming(frame).unwrap_err();
        assert_eq!(*error(b"{nope"), BadFrame { id: None, error: error(b"{nope").error });
        assert_eq!(error(b"{nope").error.code, code::PARSE_ERROR);
        // A wrong shape keeps the id when there is one.
        assert_eq!(error(br#"{"id":1}"#).error.code, code::INVALID_REQUEST);
        assert_eq!(error(br#"{"id":1}"#).id, Some(Id::Num(1)));
        assert_eq!(error(br#"{"id":"x","method":5}"#).id, Some(Id::Str("x".into())));
        // Not an object (also not an array read as a tuple), or an id that cannot be one: no id.
        let frames: [&[u8]; 6] = [br#"[1]"#, br#"[1,"echo",{}]"#, b"7", br#"{"id":-1,"method":"ping"}"#, br#"{"id":1.5,"method":"ping"}"#, br#"{"id":[1],"method":"ping"}"#];
        for frame in frames {
            assert_eq!(error(frame).error.code, code::INVALID_REQUEST, "{}", String::from_utf8_lossy(frame));
            assert_eq!(error(frame).id, None, "{}", String::from_utf8_lossy(frame));
        }
        // A frame that is not JSON names its request when the id comes first, as `JSON.stringify` writes it.
        let cut = error(br#"{"id":12,"method":"echo","params":{"a":"#);
        assert_eq!((cut.id, cut.error.code), (Some(Id::Num(12)), code::PARSE_ERROR));
    }

    /// QA-RT bug #6: what V8 writes for a string cut inside an emoji (`"Plan 🎉".slice(0, 6)`) is read with U+FFFD.
    #[test]
    fn a_lone_surrogate_is_read_as_the_replacement_character() {
        let request = parse_incoming(br#"{"id":5,"method":"runtime:host.reply","params":{"id":1,"result":{"text":"Plan \ud83c"}}}"#).unwrap();
        assert_eq!(request.id, Some(Id::Num(5)));
        assert_eq!(request.params, json!({"id": 1, "result": {"text": "Plan \u{FFFD}"}}));
        let pair = parse_incoming(br#"{"id":6,"method":"echo","params":"Plan \ud83c\udf89"}"#).unwrap();
        assert_eq!(pair.params, json!("Plan 🎉"));
    }

    #[test]
    fn duplicate_keys_keep_the_last_like_json_parse() {
        let request = parse_incoming(br#"{"id":1,"method":"a","method":"b","params":1,"params":2}"#).unwrap();
        assert_eq!((request.method.as_str(), request.params), ("b", json!(2)));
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
