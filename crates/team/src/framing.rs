//! Team protocol v2 framing: the JSON frames on the `rpc`, `events` and `files` data channels,
//! the binary file chunk and the authentication transcript.
//!
//! Every version from v2 to v10 uses these frames unchanged (the frame `version` field stays `2`;
//! the negotiated protocol only changes which operations and capabilities ride on them).
//! Source: `packages/contracts/src/team-protocol/webrtc-framing.ts`. Decoders accept either the
//! JSON text of a data channel message or an already parsed value, like the TypeScript ones.
//! Known difference: a lone UTF-16 surrogate escape in JSON text (`"\ud800"`) is accepted by
//! `JSON.parse` and rejected by serde_json; no real peer sends it.

use serde_json::{Map, Value};

use crate::error::ProtocolError;
use crate::js::{as_number, is_safe_integer, stringify, utf16_len};

pub const TEAM_PROTOCOL_V2: u8 = 2;
pub const CHANNEL_RPC: &str = "codebot-team-v2-rpc";
pub const CHANNEL_EVENTS: &str = "codebot-team-v2-events";
pub const CHANNEL_FILES: &str = "codebot-team-v2-files";
pub const MAX_FILE_BYTES: f64 = 100.0 * 1024.0 * 1024.0;
pub const MAX_FILE_SET_BYTES: u64 = 250 * 1024 * 1024;
pub const MAX_BINARY_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_JSON_FRAME_BYTES: usize = 2 * 1024 * 1024;
pub const BUFFERED_AMOUNT_HIGH_WATER: usize = 4 * 1024 * 1024;
pub const BUFFERED_AMOUNT_LOW_WATER: usize = 1024 * 1024;

type Result<T> = std::result::Result<T, ProtocolError>;

/// Input of a frame decoder: the text of a message, or a value that was parsed already.
#[derive(Debug, Clone, Copy)]
pub enum FrameInput<'a> {
    Text(&'a str),
    Value(&'a Value),
}

impl<'a> From<&'a str> for FrameInput<'a> {
    fn from(text: &'a str) -> Self {
        FrameInput::Text(text)
    }
}

impl<'a> From<&'a Value> for FrameInput<'a> {
    fn from(value: &'a Value) -> Self {
        FrameInput::Value(value)
    }
}

fn invalid(name: &str) -> ProtocolError {
    ProtocolError::new(format!("Invalid Team protocol v2 {name}."))
}

// ------------------------------------------------------------------ validators

fn identifier(value: &Value) -> Option<&str> {
    let text = value.as_str()?;
    let ok = !text.is_empty()
        && text.len() <= 128
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'));
    ok.then_some(text)
}

fn operation(value: &Value) -> Option<&str> {
    let text = value.as_str()?;
    let bytes = text.as_bytes();
    let ok = !bytes.is_empty()
        && bytes.len() <= 128
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'));
    ok.then_some(text)
}

fn text(value: &Value, maximum: usize) -> Option<&str> {
    let text = value.as_str()?;
    let length = utf16_len(text);
    (length > 0 && length <= maximum).then_some(text)
}

fn base64url(value: &Value, minimum: usize, maximum: usize) -> Option<&str> {
    let text = value.as_str()?;
    let ok = text.len() >= minimum
        && text.len() <= maximum
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    ok.then_some(text)
}

fn sequence(value: &Value) -> Option<f64> {
    as_number(value).filter(|n| is_safe_integer(*n) && *n >= 1.0)
}

fn offset_number(value: &Value) -> Option<f64> {
    as_number(value).filter(|n| is_safe_integer(*n) && *n >= 0.0)
}

fn is_json(value: &Value, depth: usize) -> bool {
    if depth > 32 {
        return false;
    }
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => true,
        Value::Number(number) => number.as_f64().is_some_and(f64::is_finite),
        Value::Array(items) => items.len() <= 10_000 && items.iter().all(|item| is_json(item, depth + 1)),
        Value::Object(map) => map.len() <= 10_000 && map.values().all(|item| is_json(item, depth + 1)),
    }
}

/// `decodeTeamProtocolV2Json`: a JSON value with at most 32 levels, 10,000 items per array or object.
pub fn decode_json(value: &Value) -> Result<Value> {
    if is_json(value, 0) { Ok(value.clone()) } else { Err(invalid("JSON value")) }
}

/// The RPC error body is kept as sent (extra keys stay), like the TypeScript decoder.
fn is_error(value: &Value) -> bool {
    let Some(map) = value.as_object() else { return false };
    operation(map.get("code").unwrap_or(&Value::Null)).is_some()
        && text(map.get("message").unwrap_or(&Value::Null), 512).is_some()
        && map.get("retryable").is_some_and(Value::is_boolean)
        && match map.get("status") {
            None => true,
            Some(status) => as_number(status).is_some_and(|n| is_safe_integer(n) && (400.0..=599.0).contains(&n)),
        }
}

fn decode_json_frame(input: FrameInput<'_>) -> Result<Option<Map<String, Value>>> {
    // A string value is message text, like the TypeScript decoder treats it.
    let input = match input {
        FrameInput::Value(Value::String(text)) => FrameInput::Text(text),
        other => other,
    };
    match input {
        FrameInput::Value(value) => Ok(value.as_object().cloned()),
        FrameInput::Text(text) => {
            if text.len() > MAX_JSON_FRAME_BYTES {
                return Err(invalid("JSON frame size"));
            }
            match serde_json::from_str::<Value>(text) {
                Ok(Value::Object(map)) => {
                    let mut value = Value::Object(map);
                    as_javascript_numbers(&mut value);
                    Ok(value.as_object().cloned())
                }
                Ok(_) => Ok(None),
                // 1e400 is Infinity in JavaScript: the frame parses and then fails its own checks.
                Err(error) if error.to_string().starts_with("number out of range") => Ok(None),
                Err(error) => Err(ProtocolError::new(format!("Unexpected JSON: {error}"))),
            }
        }
    }
}

/// `JSON.parse` has no integer type: a number above 2^53 is the nearest double.
fn as_javascript_numbers(value: &mut Value) {
    match value {
        Value::Number(number) => {
            if (number.is_u64() || number.is_i64())
                && number.as_f64().is_some_and(|f| f.abs() > crate::js::MAX_SAFE_INTEGER)
                && let Some(float) = number.as_f64().and_then(serde_json::Number::from_f64)
            {
                *number = float;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(as_javascript_numbers),
        Value::Object(map) => map.values_mut().for_each(as_javascript_numbers),
        _ => {}
    }
}

fn version_is_2(frame: &Map<String, Value>) -> bool {
    frame.get("version").and_then(as_number) == Some(2.0)
}

fn string_field<'a>(frame: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    frame.get(key).and_then(Value::as_str)
}

fn get<'a>(frame: &'a Map<String, Value>, key: &str) -> &'a Value {
    frame.get(key).unwrap_or(&Value::Null)
}

fn object(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Object(entries.into_iter().map(|(key, value)| (key.to_string(), value)).collect())
}

// ------------------------------------------------------------------------ RPC

#[derive(Debug, Clone, PartialEq)]
pub enum RpcFrame {
    Request { request_id: String, operation: String, payload: Value },
    Response { request_id: String, result: Value },
    ResponseError { request_id: String, error: Map<String, Value> },
}

impl RpcFrame {
    pub fn to_value(&self) -> Value {
        match self {
            RpcFrame::Request { request_id, operation, payload } => object([
                ("version", Value::from(2)),
                ("type", "request".into()),
                ("requestId", request_id.clone().into()),
                ("operation", operation.clone().into()),
                ("payload", payload.clone()),
            ]),
            RpcFrame::Response { request_id, result } => object([
                ("version", Value::from(2)),
                ("type", "response".into()),
                ("requestId", request_id.clone().into()),
                ("result", result.clone()),
            ]),
            RpcFrame::ResponseError { request_id, error } => object([
                ("version", Value::from(2)),
                ("type", "response".into()),
                ("requestId", request_id.clone().into()),
                ("error", Value::Object(error.clone())),
            ]),
        }
    }
}

pub fn decode_rpc_frame<'a>(input: impl Into<FrameInput<'a>>) -> Result<RpcFrame> {
    let frame = decode_json_frame(input.into())?;
    let Some(frame) = frame else { return Err(invalid("RPC frame")) };
    let Some(kind) = string_field(&frame, "type") else { return Err(invalid("RPC frame")) };
    let Some(request_id) = identifier(get(&frame, "requestId")) else { return Err(invalid("RPC frame")) };
    if !version_is_2(&frame) {
        return Err(invalid("RPC frame"));
    }
    if kind == "request"
        && let Some(op) = operation(get(&frame, "operation"))
        && is_json(get(&frame, "payload"), 0)
        && frame.contains_key("payload")
    {
        return Ok(RpcFrame::Request {
            request_id: request_id.to_string(),
            operation: op.to_string(),
            payload: get(&frame, "payload").clone(),
        });
    }
    if kind == "response" {
        let has_result = frame.contains_key("result");
        let has_error = frame.contains_key("error");
        if has_result == has_error {
            return Err(invalid("RPC response"));
        }
        if has_result && is_json(get(&frame, "result"), 0) {
            return Ok(RpcFrame::Response { request_id: request_id.to_string(), result: get(&frame, "result").clone() });
        }
        if has_error && is_error(get(&frame, "error")) {
            let error = get(&frame, "error").as_object().cloned().unwrap_or_default();
            return Ok(RpcFrame::ResponseError { request_id: request_id.to_string(), error });
        }
    }
    Err(invalid("RPC frame"))
}

// ----------------------------------------------------------------------- auth

#[derive(Debug, Clone, PartialEq)]
pub enum AuthFrame {
    Init { ticket: String, client_public_key: String, client_nonce: String, signature: String },
    Ready { client_nonce: String, host_nonce: String, signature: String },
    Complete { client_nonce: String, host_nonce: String },
    Confirmed { client_nonce: String, host_nonce: String },
}

impl AuthFrame {
    pub fn to_value(&self) -> Value {
        let version = Value::from(2);
        match self {
            AuthFrame::Init { ticket, client_public_key, client_nonce, signature } => object([
                ("version", version),
                ("type", "auth-init".into()),
                ("ticket", ticket.clone().into()),
                ("clientPublicKey", client_public_key.clone().into()),
                ("clientNonce", client_nonce.clone().into()),
                ("signature", signature.clone().into()),
            ]),
            AuthFrame::Ready { client_nonce, host_nonce, signature } => object([
                ("version", version),
                ("type", "auth-ready".into()),
                ("clientNonce", client_nonce.clone().into()),
                ("hostNonce", host_nonce.clone().into()),
                ("signature", signature.clone().into()),
            ]),
            AuthFrame::Complete { client_nonce, host_nonce } => object([
                ("version", version),
                ("type", "auth-complete".into()),
                ("clientNonce", client_nonce.clone().into()),
                ("hostNonce", host_nonce.clone().into()),
            ]),
            AuthFrame::Confirmed { client_nonce, host_nonce } => object([
                ("version", version),
                ("type", "auth-confirmed".into()),
                ("clientNonce", client_nonce.clone().into()),
                ("hostNonce", host_nonce.clone().into()),
            ]),
        }
    }
}

pub fn decode_auth_frame<'a>(input: impl Into<FrameInput<'a>>) -> Result<AuthFrame> {
    let frame = decode_json_frame(input.into())?;
    let Some(frame) = frame else { return Err(invalid("auth frame")) };
    let Some(kind) = string_field(&frame, "type") else { return Err(invalid("auth frame")) };
    if !version_is_2(&frame) {
        return Err(invalid("auth frame"));
    }
    let nonce = |key: &str| base64url(get(&frame, key), 16, 128).map(str::to_string);
    let owned = |value: Option<&str>| value.map(str::to_string);
    match kind {
        "auth-init" => {
            if let (Some(ticket), Some(key), Some(client_nonce), Some(signature)) = (
                owned(text(get(&frame, "ticket"), 8192)),
                owned(text(get(&frame, "clientPublicKey"), 8192)),
                nonce("clientNonce"),
                owned(base64url(get(&frame, "signature"), 64, 256)),
            ) {
                return Ok(AuthFrame::Init { ticket, client_public_key: key, client_nonce, signature });
            }
        }
        "auth-ready" => {
            if let (Some(client_nonce), Some(host_nonce), Some(signature)) =
                (nonce("clientNonce"), nonce("hostNonce"), owned(base64url(get(&frame, "signature"), 64, 256)))
            {
                return Ok(AuthFrame::Ready { client_nonce, host_nonce, signature });
            }
        }
        "auth-complete" | "auth-confirmed" => {
            if let (Some(client_nonce), Some(host_nonce)) = (nonce("clientNonce"), nonce("hostNonce")) {
                return Ok(if kind == "auth-complete" {
                    AuthFrame::Complete { client_nonce, host_nonce }
                } else {
                    AuthFrame::Confirmed { client_nonce, host_nonce }
                });
            }
        }
        _ => {}
    }
    Err(invalid("auth frame"))
}

// --------------------------------------------------------------------- events

#[derive(Debug, Clone, PartialEq)]
pub enum EventControl {
    RuntimeSnapshotRequest,
    TeamTyping { bot_id: Option<String>, typing: bool },
    TeamDirectTyping { recipient_member_id: String, typing: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub enum EventFrame {
    Event { sequence: u64, payload: Value },
    Ack { through_sequence: u64 },
    Reset { next_sequence: u64 },
    Control(EventControl),
}

impl EventFrame {
    pub fn to_value(&self) -> Value {
        let version = Value::from(2);
        match self {
            EventFrame::Event { sequence, payload } => object([
                ("version", version),
                ("type", "event".into()),
                ("sequence", (*sequence).into()),
                ("payload", payload.clone()),
            ]),
            EventFrame::Ack { through_sequence } => {
                object([("version", version), ("type", "event-ack".into()), ("throughSequence", (*through_sequence).into())])
            }
            EventFrame::Reset { next_sequence } => {
                object([("version", version), ("type", "event-reset".into()), ("nextSequence", (*next_sequence).into())])
            }
            EventFrame::Control(control) => {
                let control = match control {
                    EventControl::RuntimeSnapshotRequest => object([("type", "runtime-snapshot-request".into())]),
                    EventControl::TeamTyping { bot_id, typing } => object([
                        ("type", "team-typing".into()),
                        ("botId", bot_id.clone().map_or(Value::Null, Value::from)),
                        ("typing", (*typing).into()),
                    ]),
                    EventControl::TeamDirectTyping { recipient_member_id, typing } => object([
                        ("type", "team-direct-typing".into()),
                        ("recipientMemberId", recipient_member_id.clone().into()),
                        ("typing", (*typing).into()),
                    ]),
                };
                object([("version", version), ("type", "event-control".into()), ("control", control)])
            }
        }
    }
}

pub fn decode_event_frame<'a>(input: impl Into<FrameInput<'a>>) -> Result<EventFrame> {
    let frame = decode_json_frame(input.into())?;
    let Some(frame) = frame else { return Err(invalid("event frame")) };
    let Some(kind) = string_field(&frame, "type") else { return Err(invalid("event frame")) };
    if !version_is_2(&frame) {
        return Err(invalid("event frame"));
    }
    match kind {
        "event" => {
            if let Some(seq) = sequence(get(&frame, "sequence"))
                && frame.contains_key("payload")
                && is_json(get(&frame, "payload"), 0)
            {
                return Ok(EventFrame::Event { sequence: seq as u64, payload: get(&frame, "payload").clone() });
            }
        }
        "event-ack" => {
            if let Some(seq) = offset_number(get(&frame, "throughSequence")) {
                return Ok(EventFrame::Ack { through_sequence: seq as u64 });
            }
        }
        "event-reset" => {
            if let Some(seq) = sequence(get(&frame, "nextSequence")) {
                return Ok(EventFrame::Reset { next_sequence: seq as u64 });
            }
        }
        "event-control" => {
            if let Some(control) = get(&frame, "control").as_object()
                && let Some(control_type) = string_field(control, "type")
            {
                match control_type {
                    "runtime-snapshot-request" => return Ok(EventFrame::Control(EventControl::RuntimeSnapshotRequest)),
                    "team-typing" => {
                        // A missing `botId` is `undefined` in TypeScript, which is neither null nor an identifier.
                        let bot = control.get("botId");
                        let typing = get(control, "typing").as_bool();
                        if let Some(bot) = bot
                            && (bot.is_null() || identifier(bot).is_some())
                            && let Some(typing) = typing
                        {
                            return Ok(EventFrame::Control(EventControl::TeamTyping {
                                bot_id: bot.as_str().map(str::to_string),
                                typing,
                            }));
                        }
                    }
                    "team-direct-typing" => {
                        if let Some(member) = identifier(get(control, "recipientMemberId"))
                            && let Some(typing) = get(control, "typing").as_bool()
                        {
                            return Ok(EventFrame::Control(EventControl::TeamDirectTyping {
                                recipient_member_id: member.to_string(),
                                typing,
                            }));
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    Err(invalid("event frame"))
}

// ---------------------------------------------------------------------- files

#[derive(Debug, Clone, PartialEq)]
pub enum FileControlFrame {
    Open { transfer_id: String, name: String, size: u64, mime_type: String, sha256: String },
    Ack { transfer_id: String, received_through: u64 },
    Complete { transfer_id: String },
    Cancel { transfer_id: String, reason: String },
}

impl FileControlFrame {
    pub fn to_value(&self) -> Value {
        let version = Value::from(2);
        match self {
            FileControlFrame::Open { transfer_id, name, size, mime_type, sha256 } => object([
                ("version", version),
                ("type", "file-open".into()),
                ("transferId", transfer_id.clone().into()),
                ("name", name.clone().into()),
                ("size", (*size).into()),
                ("mimeType", mime_type.clone().into()),
                ("sha256", sha256.clone().into()),
            ]),
            FileControlFrame::Ack { transfer_id, received_through } => object([
                ("version", version),
                ("type", "file-ack".into()),
                ("transferId", transfer_id.clone().into()),
                ("receivedThrough", (*received_through).into()),
            ]),
            FileControlFrame::Complete { transfer_id } => {
                object([("version", version), ("type", "file-complete".into()), ("transferId", transfer_id.clone().into())])
            }
            FileControlFrame::Cancel { transfer_id, reason } => object([
                ("version", version),
                ("type", "file-cancel".into()),
                ("transferId", transfer_id.clone().into()),
                ("reason", reason.clone().into()),
            ]),
        }
    }
}

pub fn decode_file_control_frame<'a>(input: impl Into<FrameInput<'a>>) -> Result<FileControlFrame> {
    let frame = decode_json_frame(input.into())?;
    let Some(frame) = frame else { return Err(invalid("file frame")) };
    let Some(kind) = string_field(&frame, "type") else { return Err(invalid("file frame")) };
    let Some(transfer_id) = identifier(get(&frame, "transferId")) else { return Err(invalid("file frame")) };
    if !version_is_2(&frame) {
        return Err(invalid("file frame"));
    }
    let transfer_id = transfer_id.to_string();
    match kind {
        "file-open" => {
            if let Some(name) = text(get(&frame, "name"), 255)
                && let Some(size) = as_number(get(&frame, "size")).filter(|n| is_safe_integer(*n) && *n >= 0.0 && *n <= MAX_FILE_BYTES)
                && let Some(mime) = text(get(&frame, "mimeType"), 255)
                && let Some(sha) = get(&frame, "sha256").as_str().filter(|s| {
                    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
            {
                return Ok(FileControlFrame::Open {
                    transfer_id,
                    name: name.to_string(),
                    size: size as u64,
                    mime_type: mime.to_string(),
                    sha256: sha.to_string(),
                });
            }
        }
        "file-ack" => {
            if let Some(through) = offset_number(get(&frame, "receivedThrough")) {
                return Ok(FileControlFrame::Ack { transfer_id, received_through: through as u64 });
            }
        }
        "file-complete" => return Ok(FileControlFrame::Complete { transfer_id }),
        "file-cancel" => {
            if let Some(reason) = text(get(&frame, "reason"), 256) {
                return Ok(FileControlFrame::Cancel { transfer_id, reason: reason.to_string() });
            }
        }
        _ => {}
    }
    Err(invalid("file frame"))
}

// ------------------------------------------------------------------- encoding

/// Any frame that `encodeTeamProtocolV2Frame` takes.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    Rpc(RpcFrame),
    Auth(AuthFrame),
    Event(EventFrame),
    File(FileControlFrame),
}

impl Frame {
    pub fn to_value(&self) -> Value {
        match self {
            Frame::Rpc(frame) => frame.to_value(),
            Frame::Auth(frame) => frame.to_value(),
            Frame::Event(frame) => frame.to_value(),
            Frame::File(frame) => frame.to_value(),
        }
    }
}

/// `encodeTeamProtocolV2Frame`: validates the frame (decode, then stringify) and caps the text at 2 MiB.
pub fn encode_frame(frame: &Frame) -> Result<String> {
    encode_frame_value(&frame.to_value())
}

/// The same for a frame given as JSON, picking the family from `type` like the TypeScript code.
pub fn encode_frame_value(frame: &Value) -> Result<String> {
    let kind = frame.as_object().and_then(|map| map.get("type")).and_then(Value::as_str);
    if frame.is_null() {
        return Err(ProtocolError::new("Cannot read properties of null (reading 'type')"));
    }
    let encoded = match kind {
        Some("auth-init" | "auth-ready" | "auth-complete" | "auth-confirmed") => {
            stringify(&decode_auth_frame(frame)?.to_value())
        }
        Some("request" | "response") => stringify(&decode_rpc_frame(frame)?.to_value()),
        Some("event" | "event-ack" | "event-reset" | "event-control") => {
            stringify(&decode_event_frame(frame)?.to_value())
        }
        _ => stringify(&decode_file_control_frame(frame)?.to_value()),
    };
    if encoded.len() > MAX_JSON_FRAME_BYTES {
        return Err(invalid("JSON frame size"));
    }
    Ok(encoded)
}

/// The text that both sides sign during the data channel handshake.
pub struct AuthTranscript<'a> {
    pub host_id: &'a str,
    pub session_id: &'a str,
    pub ticket: &'a str,
    pub client_public_key: &'a str,
    pub client_nonce: &'a str,
    pub host_nonce: Option<&'a str>,
    pub client_fingerprint: &'a str,
    pub host_fingerprint: &'a str,
}

pub fn authentication_transcript(input: &AuthTranscript<'_>) -> String {
    let parts = [
        "codebot-team-v2-auth",
        input.host_id,
        input.session_id,
        input.ticket,
        input.client_public_key,
        input.client_nonce,
        input.host_nonce.unwrap_or(""),
        input.client_fingerprint,
        input.host_fingerprint,
    ];
    stringify(&Value::Array(parts.iter().map(|part| Value::from(*part)).collect()))
}

// --------------------------------------------------------------- binary chunk

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChunk {
    pub transfer_id: String,
    /// At most 2^53 - 1 (a JavaScript safe integer); larger values are refused.
    pub offset: u64,
    pub bytes: Vec<u8>,
}

fn transfer_id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'))
}

const MAX_SAFE: u64 = 9_007_199_254_740_991;

/// `encodeTeamProtocolV2FileChunk`: `[2, idLength, id.., offset u64 big endian, bytes..]`.
pub fn encode_file_chunk(chunk: &FileChunk, maximum_message_size: Option<usize>) -> Result<Vec<u8>> {
    if !transfer_id_ok(&chunk.transfer_id) || chunk.offset > MAX_SAFE {
        return Err(invalid("file chunk"));
    }
    let id = chunk.transfer_id.as_bytes();
    let frame_size = 10 + id.len() + chunk.bytes.len();
    let limit = maximum_message_size.map_or(MAX_BINARY_FRAME_BYTES, |max| max.min(MAX_BINARY_FRAME_BYTES));
    if frame_size > limit || chunk.bytes.is_empty() {
        return Err(invalid("file chunk size"));
    }
    let mut out = Vec::with_capacity(frame_size);
    out.push(TEAM_PROTOCOL_V2);
    out.push(id.len() as u8);
    out.extend_from_slice(id);
    out.extend_from_slice(&chunk.offset.to_be_bytes());
    out.extend_from_slice(&chunk.bytes);
    Ok(out)
}

/// `decodeTeamProtocolV2FileChunk`.
pub fn decode_file_chunk(frame: &[u8]) -> Result<FileChunk> {
    if frame.len() > MAX_BINARY_FRAME_BYTES || frame.len() < 12 || frame[0] != TEAM_PROTOCOL_V2 {
        return Err(invalid("file chunk"));
    }
    let id_length = usize::from(frame[1]);
    let payload_offset = 10 + id_length;
    if id_length == 0 || payload_offset >= frame.len() {
        return Err(invalid("file chunk"));
    }
    let transfer_id = std::str::from_utf8(&frame[2..2 + id_length])
        .map_err(|_| ProtocolError::new("The encoded data was not valid for encoding utf-8"))?;
    // `new TextDecoder("utf-8", { fatal: true })` (ignoreBOM false) drops one leading byte order mark.
    let transfer_id = transfer_id.strip_prefix('\u{feff}').unwrap_or(transfer_id);
    let mut raw = [0u8; 8];
    raw.copy_from_slice(&frame[2 + id_length..10 + id_length]);
    let offset = u64::from_be_bytes(raw);
    // `Number(bigint)` rounds above 2^53; every such value fails the safe integer check.
    if !transfer_id_ok(transfer_id) || offset > MAX_SAFE {
        return Err(invalid("file chunk"));
    }
    Ok(FileChunk { transfer_id: transfer_id.to_string(), offset, bytes: frame[payload_offset..].to_vec() })
}
