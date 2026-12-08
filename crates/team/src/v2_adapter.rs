//! Port of the HTTP part of `v2-adapter.ts` and `webrtc-bodyless-requests.ts`: the current shapes as Team
//! protocol v2 JSON (WebRTC), on top of the v1 current adapter (`v1_adapter.rs`).

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::error::ProtocolError;
use crate::framing::decode_json;
use crate::v1_adapter;
use crate::v1_http::pathname;

type Res = Result<Value, ProtocolError>;

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static pattern"))
}

/// `isTeamWebRtcRemoteViewerRoute`.
pub fn is_remote_viewer_route(path: &str) -> bool {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    re(&PATTERN, r"^/v1/remote-screen/sessions/[A-Za-z0-9-]+/(?:viewer|authorize|viewer-state|moonlight(?:/.*)?)$").is_match(&pathname(path))
}

/// `isTeamWebRtcNoBodyRoute`.
pub fn is_no_body_route(method: &str, path: &str) -> bool {
    static ATTACHMENT: OnceLock<Regex> = OnceLock::new();
    static DIRECT: OnceLock<Regex> = OnceLock::new();
    static AGENT_GET: OnceLock<Regex> = OnceLock::new();
    static ROUTINE_TEST: OnceLock<Regex> = OnceLock::new();
    static SESSION: OnceLock<Regex> = OnceLock::new();
    static AGENT: OnceLock<Regex> = OnceLock::new();
    static AVATAR: OnceLock<Regex> = OnceLock::new();
    static MEMORIES: OnceLock<Regex> = OnceLock::new();
    static ROUTINE: OnceLock<Regex> = OnceLock::new();
    let name = pathname(path);
    if method == "GET" {
        const EXACT: &[&str] = &[
            "/v1/compatibility", "/v1/identity", "/v1/me", "/v1/team/presence", "/v1/remote-screen/capabilities", "/v1/direct/threads",
            "/v1/messages/search", "/v1/browser/tabs", "/v1/browser/control", "/v1/team/members", "/v1/team/invites", "/v1/team/sessions",
            "/v1/agents/status", "/v1/sidebar-layout", "/v1/agents/usage", "/v1/agents/models", "/v1/agents", "/v1/agents/conversation-reads",
        ];
        if EXACT.contains(&name.as_str()) {
            return true;
        }
        if re(&ATTACHMENT, r"^/v1/attachments/[^/]+$").is_match(&name)
            || name == "/v1/shared-files"
            || name == "/v1/workspace-files"
            || is_remote_viewer_route(&name)
        {
            return true;
        }
        if re(&DIRECT, r"^/v1/direct/conversations/[^/]+(?:/page)?$").is_match(&name) {
            return true;
        }
        return re(
            &AGENT_GET,
            r"^/v1/agents/[^/]+/(?:avatar|skills|memories|routines|routines/[^/]+/runs|conversation|conversation-page|queue)$",
        )
        .is_match(&name);
    }
    if method == "POST" && re(&ROUTINE_TEST, r"^/v1/agents/[^/]+/routines/[^/]+/test$").is_match(&name) {
        return true;
    }
    if method != "DELETE" {
        return false;
    }
    re(&ATTACHMENT, r"^/v1/attachments/[^/]+$").is_match(&name)
        || re(&SESSION, r"^/v1/remote-screen/sessions/[A-Za-z0-9-]+$").is_match(&name)
        || re(&AGENT, r"^/v1/agents/[^/]+$").is_match(&name)
        || re(&AVATAR, r"^/v1/agents/[^/]+/avatar$").is_match(&name)
        || re(&MEMORIES, r"^/v1/agents/[^/]+/memories(?:/[^/]+)?$").is_match(&name)
        || re(&ROUTINE, r"^/v1/agents/[^/]+/routines/[^/]+$").is_match(&name)
}

fn is_empty_request(value: &Value) -> bool {
    value.is_null() || matches!(value, Value::Object(map) if map.is_empty())
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

/// `normalizeV2HttpRequest`: `Ok(Some(done))` when the request needs no further conversion.
fn normalize(method: &str, path: &str, value: &Value) -> Result<(bool, Value), ProtocolError> {
    let normalized = decode_json(value)?;
    if is_remote_viewer_route(path) {
        return Ok((true, if is_empty_request(&normalized) { empty_object() } else { normalized }));
    }
    if is_empty_request(&normalized) && is_no_body_route(method, path) {
        return Ok((true, empty_object()));
    }
    Ok((false, normalized))
}

fn parse(text: &str) -> Value {
    serde_json::from_str(text).expect("the adapter wrote JSON")
}

/// `encodeTeamProtocolV2CurrentHttpRequest`.
pub fn encode_request(method: &str, path: &str, value: &Value, preserve_semantic_tags: bool) -> Res {
    let (done, normalized) = normalize(method, path, value)?;
    if done {
        return Ok(normalized);
    }
    let text = v1_adapter::encode_request(method, path, &normalized, preserve_semantic_tags)?;
    decode_json(&parse(&text))
}

/// `decodeTeamProtocolV2CurrentHttpRequest`.
pub fn decode_request(method: &str, path: &str, value: &Value, preserve_semantic_tags: bool) -> Res {
    let (done, normalized) = normalize(method, path, value)?;
    if done {
        return Ok(normalized);
    }
    if preserve_semantic_tags {
        return decode_json(&v1_adapter::decode_request(method, path, &normalized)?);
    }
    let expanded = parse(&v1_adapter::encode_request(method, path, &normalized, false)?);
    decode_json(&v1_adapter::decode_request(method, path, &expanded)?)
}

/// `encodeTeamProtocolV2CurrentHttpResponse`.
pub fn encode_response(method: &str, path: &str, status: u16, value: &Value, preserve_semantic_tags: bool) -> Res {
    if status == 204 {
        return Ok(empty_object());
    }
    if is_remote_viewer_route(path) {
        return decode_json(value);
    }
    let text = v1_adapter::encode_response(method, path, status, value, preserve_semantic_tags)?;
    decode_json(&parse(&text))
}

/// `decodeTeamProtocolV2CurrentHttpResponse`.
pub fn decode_response(method: &str, path: &str, status: u16, value: &Value) -> Res {
    if status == 204 {
        return Ok(empty_object());
    }
    if is_remote_viewer_route(path) {
        return decode_json(value);
    }
    decode_json(&v1_adapter::decode_response(method, path, status, value)?)
}
