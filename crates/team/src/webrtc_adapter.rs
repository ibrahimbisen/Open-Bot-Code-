//! Port of `v3-webrtc-adapter.ts` .. `v10-webrtc-adapter.ts` (HTTP functions, the event functions are in `events.rs`),
//! `webrtc-bodyless-requests.ts` (the request part, the rest is in `v2_adapter.rs`), `v9.ts`/`v10.ts` (HTTP use) and
//! `http-codecs.ts` (`team_http_codec`).

use regex::Regex;
use serde_json::{Map, Value};

use crate::error::ProtocolError;
use crate::framing::decode_json;
use crate::ipc::{is_uuid_v4, string};
use crate::js::stringify;
use crate::routes::*;
use crate::support::{decode_support_v10, decode_support_v9, has_v10_lists};
use crate::v1_adapter;
use crate::v2_adapter::{self, is_no_body_route, is_remote_viewer_route};
use crate::v4_adapter::*;
use crate::v1_http::pathname;

type Res = Result<Value, ProtocolError>;

fn invalid<T>(message: &str) -> Result<T, ProtocolError> {
    Err(ProtocolError::new(message))
}

fn parse(text: &str) -> Value {
    serde_json::from_str(text).expect("the adapter wrote JSON")
}

fn or_empty(value: &Value) -> Value {
    if value.is_null() { Value::Object(Map::new()) } else { value.clone() }
}

fn empty() -> Value {
    Value::Object(Map::new())
}

fn is_routine_test_request(method: &str, path: &str) -> bool {
    use std::sync::OnceLock;
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    method == "POST" && PATTERN.get_or_init(|| Regex::new(r"^/v1/agents/[^/]+/routines/[^/]+/test$").expect("pattern")).is_match(&pathname(path))
}

/// `isTeamWebRtcBodylessRoute`.
pub fn is_bodyless_route(method: &str, path: &str) -> bool {
    method == "GET" || method == "DELETE" || is_routine_test_request(method, path) || is_remote_viewer_route(path)
}

fn is_empty_request(value: &Value) -> bool {
    value.is_null() || matches!(value, Value::Object(map) if map.is_empty())
}

/// `teamWebRtcBodylessRequest`.
pub fn bodyless_request(method: &str, path: &str, value: &Value) -> Res {
    if is_agent_analytics_route(method, path) || is_host_analytics_route(method, path) || scoped_usage_route(method, path) {
        return decode_json(&decode_scoped_usage_request(&or_empty(value))?);
    }
    let normalized = decode_json(value)?;
    if is_remote_viewer_route(path) {
        return Ok(if is_empty_request(&normalized) { empty() } else { normalized });
    }
    if is_empty_request(&normalized) && is_no_body_route(method, path) {
        return Ok(empty());
    }
    invalid("Invalid Team protocol v1 HTTP request.")
}

// ---- v3 ------------------------------------------------------------------------------------------------------------

/// `isTeamProtocolV3OnlyRoute`.
pub fn is_v3_only_route(method: &str, path: &str) -> bool {
    use std::sync::OnceLock;
    static DUPLICATE: OnceLock<Regex> = OnceLock::new();
    static USAGE: OnceLock<Regex> = OnceLock::new();
    if is_agent_analytics_route(method, path)
        || is_host_analytics_route(method, path)
        || is_agent_profile_route(method, path)
        || is_conversation_unread_route(method, path)
        || is_queue_edit_route(method, path)
    {
        return true;
    }
    let name = pathname(path);
    (method == "POST" && DUPLICATE.get_or_init(|| Regex::new(r"^/v1/agents/[^/]+/duplicate$").expect("pattern")).is_match(&name))
        || (method == "GET" && USAGE.get_or_init(|| Regex::new(r"^/v1/agents/[^/]+/usage$").expect("pattern")).is_match(&name))
}

pub fn v3_encode_request(method: &str, path: &str, value: &Value, preserve: bool) -> Res {
    if is_v3_only_route(method, path) {
        let options = RequestOptions { preserve_semantic_tags: preserve, agent_create_model: false };
        return decode_json(&parse(&V3.encode_request(method, path, &or_empty(value), &options)?));
    }
    v2_adapter::encode_request(method, path, value, preserve)
}

pub fn v3_decode_request(method: &str, path: &str, value: &Value, preserve: bool) -> Res {
    if is_v3_only_route(method, path) {
        return decode_json(&V3.decode_request(method, path, &or_empty(value), &RequestOptions::default())?);
    }
    v2_adapter::decode_request(method, path, value, preserve)
}

pub fn v3_encode_response(method: &str, path: &str, status: u16, value: &Value, preserve: bool) -> Res {
    if is_v3_only_route(method, path) {
        let options = ResponseOptions { preserve_semantic_tags: preserve, ..Default::default() };
        return decode_json(&parse(&V3.encode_response(method, path, status, value, &options)?));
    }
    v2_adapter::encode_response(method, path, status, value, preserve)
}

pub fn v3_decode_response(method: &str, path: &str, status: u16, value: &Value) -> Res {
    if is_v3_only_route(method, path) {
        return decode_json(&V3.decode_response(method, path, status, value)?);
    }
    v2_adapter::decode_response(method, path, status, value)
}

// ---- v4 .. v8 ------------------------------------------------------------------------------------------------------

impl Adapter {
    /// `encodeTeamProtocolVNWebRtcHttpRequest` (v4 to v8).
    pub fn webrtc_encode_request(&self, method: &str, path: &str, value: &Value, options: &RequestOptions) -> Res {
        if is_browser_display_route(method, path) || is_browser_view_session_route(method, path) {
            return Ok(empty());
        }
        if is_bodyless_route(method, path) {
            return bodyless_request(method, path, value);
        }
        decode_json(&parse(&self.encode_request(method, path, &or_empty(value), options)?))
    }

    pub fn webrtc_decode_request(&self, method: &str, path: &str, value: &Value, options: &RequestOptions) -> Res {
        if is_browser_display_route(method, path) || is_browser_view_session_route(method, path) {
            return Ok(empty());
        }
        if is_bodyless_route(method, path) {
            return bodyless_request(method, path, value);
        }
        decode_json(&self.decode_request(method, path, &or_empty(value), options)?)
    }

    pub fn webrtc_encode_response(&self, method: &str, path: &str, status: u16, value: &Value, options: &ResponseOptions) -> Res {
        if status == 204 {
            return Ok(empty());
        }
        if is_remote_viewer_route(path) {
            return decode_json(value);
        }
        decode_json(&parse(&self.encode_response(method, path, status, value, options)?))
    }

    pub fn webrtc_decode_response(&self, method: &str, path: &str, status: u16, value: &Value) -> Res {
        if status == 204 {
            return Ok(empty());
        }
        if is_remote_viewer_route(path) {
            return decode_json(value);
        }
        decode_json(&self.decode_response(method, path, status, value)?)
    }
}

// ---- v9, v10 -------------------------------------------------------------------------------------------------------

/// `decodeAgentCreateOperation`: the `operationId` of a create-agent body, when sent.
pub fn decode_agent_create_operation(source: &Value) -> Res {
    let Some(map) = source.as_object() else { return Ok(empty()) };
    let Some(id) = map.get("operationId") else { return Ok(empty()) };
    if !string(Some(id)).is_some_and(is_uuid_v4) {
        return invalid("Invalid operation id.");
    }
    let mut out = Map::new();
    out.insert("operationId".into(), id.clone());
    Ok(Value::Object(out))
}

fn spread(base: &Value, extra: &Value) -> Value {
    let mut out = base.as_object().cloned().unwrap_or_default();
    if let Some(extra) = extra.as_object() {
        for (key, value) in extra {
            out.insert(key.clone(), value.clone());
        }
    }
    Value::Object(out)
}

fn is_compatibility_exact(method: &str, path: &str, status: u16) -> bool {
    method == "GET" && path == "/v1/compatibility" && status == 200
}

/// `encodeTeamProtocolV9WebRtcHttpRequest` (v10 uses it unchanged).
pub fn v9_webrtc_encode_request(method: &str, path: &str, value: &Value, options: &RequestOptions) -> Res {
    let encoded = V8.webrtc_encode_request(method, path, value, options)?;
    if !is_agent_create_route(method, path) || !encoded.is_object() {
        return Ok(encoded);
    }
    decode_json(&spread(&encoded, &decode_agent_create_operation(value)?))
}

pub fn v9_webrtc_decode_request(method: &str, path: &str, value: &Value, options: &RequestOptions) -> Res {
    let decoded = V8.webrtc_decode_request(method, path, value, options)?;
    if !is_agent_create_route(method, path) || !decoded.is_object() {
        return Ok(decoded);
    }
    decode_json(&spread(&decoded, &decode_agent_create_operation(value)?))
}

pub fn v9_webrtc_decode_response(method: &str, path: &str, status: u16, value: &Value) -> Res {
    if is_compatibility_exact(method, path, status) {
        return decode_json(&decode_support_v9(value)?.to_value());
    }
    V8.webrtc_decode_response(method, path, status, value)
}

pub fn v10_webrtc_decode_response(method: &str, path: &str, status: u16, value: &Value) -> Res {
    if is_compatibility_exact(method, path, status) && has_v10_lists(value) {
        return decode_json(&decode_support_v10(value)?.to_value());
    }
    v9_webrtc_decode_response(method, path, status, value)
}

// ---- http-codecs.ts ------------------------------------------------------------------------------------------------

/// `TeamHttpCodecOptions`.
#[derive(Clone, Copy, Default)]
pub struct HttpCodecOptions {
    pub agent_create_model: bool,
    pub response: ResponseOptions,
}

/// One entry of `teamHttpCodec(protocol)`: 1 (also every unknown protocol), 3 to 10.
#[derive(Clone, Copy)]
pub struct HttpCodec {
    version: u8,
}

/// `teamHttpCodec`.
pub fn team_http_codec(protocol: Option<i64>) -> HttpCodec {
    let version = match protocol {
        Some(p @ (3..=10)) => p as u8,
        _ => 1,
    };
    HttpCodec { version }
}

impl HttpCodec {
    fn adapter(&self) -> Option<Adapter> {
        match self.version {
            3 => Some(V3),
            4 => Some(V4),
            5 => Some(V5),
            6 => Some(V6),
            7 => Some(V7),
            8..=10 => Some(V8),
            _ => None,
        }
    }

    fn request_options(&self, options: &HttpCodecOptions) -> RequestOptions {
        RequestOptions { preserve_semantic_tags: options.response.preserve_semantic_tags, agent_create_model: options.agent_create_model }
    }

    pub fn encode_request(&self, method: &str, path: &str, value: &Value, options: &HttpCodecOptions) -> Result<String, ProtocolError> {
        let Some(adapter) = self.adapter() else {
            return v1_adapter::encode_request(method, path, value, options.response.preserve_semantic_tags);
        };
        let text = adapter.encode_request(method, path, value, &self.request_options(options))?;
        if self.version >= 9 && is_agent_create_route(method, path) {
            return Ok(stringify(&spread(&parse(&text), &decode_agent_create_operation(value)?)));
        }
        Ok(text)
    }

    pub fn decode_request(&self, method: &str, path: &str, value: &Value, options: &HttpCodecOptions) -> Res {
        let Some(adapter) = self.adapter() else { return v1_adapter::decode_request(method, path, value) };
        let decoded = adapter.decode_request(method, path, value, &self.request_options(options))?;
        if self.version >= 9 && is_agent_create_route(method, path) {
            return Ok(spread(&decoded, &decode_agent_create_operation(value)?));
        }
        Ok(decoded)
    }

    pub fn encode_response(&self, method: &str, path: &str, status: u16, value: &Value, options: &HttpCodecOptions) -> Result<String, ProtocolError> {
        if self.version >= 9 && method == "GET" && status == 200 && pathname(path) == "/v1/compatibility" {
            if self.version == 9 {
                return Ok(stringify(&decode_support_v9(value)?.to_value()));
            }
            return Ok(stringify(&decode_support_v10(value)?.to_value()));
        }
        match self.adapter() {
            Some(adapter) => adapter.encode_response(method, path, status, value, &options.response),
            None => v1_adapter::encode_response(method, path, status, value, options.response.preserve_semantic_tags),
        }
    }

    pub fn decode_response(&self, method: &str, path: &str, status: u16, value: &Value) -> Res {
        if self.version >= 9 && method == "GET" && status == 200 && pathname(path) == "/v1/compatibility" {
            if self.version == 9 {
                return Ok(decode_support_v9(value)?.to_value());
            }
            return Ok(decode_support_v10(value)?.to_value());
        }
        match self.adapter() {
            Some(adapter) => adapter.decode_response(method, path, status, value),
            None => v1_adapter::decode_response(method, path, status, value),
        }
    }
}
