//! Port of `current-agent-keys.ts`, the chat tag expansion of `chat-tag-references.ts` and the HTTP part of
//! `v1-adapter.ts`: the current shapes (agent keys, tags kept) mapped to and from the frozen v1 wire shapes.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::error::ProtocolError;
use crate::js::stringify;
use crate::v1_http::{decode_request_with, decode_response_with, pathname, Profile, V1};
use crate::wire::js_space;

type Obj = Map<String, Value>;
type Res<T> = Result<T, ProtocolError>;

// ---- current-agent-keys.ts ----------------------------------------------------------------------------------

const WIRE_TO_CURRENT: &[(&str, &str)] = &[
    ("bot", "agent"),
    ("botId", "agentId"),
    ("bots", "agents"),
    ("ownerBotId", "ownerAgentId"),
    ("recipientBotId", "recipientAgentId"),
    ("recipientBotIds", "recipientAgentIds"),
    ("senderBotId", "senderAgentId"),
    ("typingBotId", "typingAgentId"),
];

/// (key, wire value, current value)
const VALUE_MAPS: &[(&str, &str, &str)] = &[("kind", "bot", "agent"), ("origin", "bot", "agent"), ("type", "bots-changed", "agents-changed")];

#[derive(Clone, Copy, PartialEq)]
enum Direction {
    ToWire,
    ToCurrent,
}

fn map_key(direction: Direction, parent: &str, key: &str) -> String {
    if parent == "marketplaceSource" {
        return match (direction, key) {
            (Direction::ToWire, "listingId") => "agentId".into(),
            (Direction::ToCurrent, "agentId") => "listingId".into(),
            _ => key.into(),
        };
    }
    for (wire, current) in WIRE_TO_CURRENT {
        match direction {
            Direction::ToWire if *current == key => return (*wire).into(),
            Direction::ToCurrent if *wire == key => return (*current).into(),
            _ => {}
        }
    }
    key.into()
}

fn walk(value: &Value, direction: Direction, key: &str) -> Value {
    match value {
        Value::String(text) => {
            for (map_name, wire, current) in VALUE_MAPS {
                if *map_name != key {
                    continue;
                }
                let (from, to) = if direction == Direction::ToWire { (current, wire) } else { (wire, current) };
                if text == from {
                    return Value::String((*to).into());
                }
            }
            value.clone()
        }
        Value::Array(items) => Value::Array(items.iter().map(|item| walk(item, direction, key)).collect()),
        Value::Object(map) => Value::Object(walk_object(map, direction, key)),
        other => other.clone(),
    }
}

fn walk_object(value: &Obj, direction: Direction, key: &str) -> Obj {
    let dynamic = matches!(key, "responses" | "references" | "answers");
    let mut result = Obj::new();
    for (entry_key, entry_value) in value {
        if dynamic {
            result.insert(entry_key.clone(), walk(entry_value, direction, ""));
            continue;
        }
        let mapped = map_key(direction, key, entry_key);
        let item = if entry_key == "layout" { entry_value.clone() } else { walk(entry_value, direction, entry_key) };
        result.insert(mapped, item);
    }
    result
}

pub fn to_wire_agent_keys(value: &Value) -> Value {
    walk(value, Direction::ToWire, "")
}

pub fn to_current_agent_keys(value: &Value) -> Value {
    walk(value, Direction::ToCurrent, "")
}

fn is_untranslated_path(path: &str) -> bool {
    let name = pathname(path);
    name.starts_with("/v1/sidebar-layout") || name == "/v1/agents/conversation-reads"
}

pub fn to_current_agent_keys_object_for_path(path: &str, value: &Obj) -> Obj {
    if is_untranslated_path(path) {
        value.clone()
    } else {
        walk_object(value, Direction::ToCurrent, "")
    }
}

pub fn to_wire_agent_keys_object_for_path(path: &str, value: &Obj) -> Obj {
    if is_untranslated_path(path) {
        value.clone()
    } else {
        walk_object(value, Direction::ToWire, "")
    }
}

// ---- chat-tag-references.ts: expandChatTagReferences(value) with no resolver ---------------------------------

fn tag_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"@\[([^\]\r\n]+)\]\((agent|skill|mcp|quote|tab|thread)(\+uri)?:([^)\r\n]+)\)").expect("static pattern"))
}

/// `decodeURIComponent`, or the text itself when it is malformed.
fn decode_component(value: &str, encoded: bool) -> String {
    if !encoded {
        return value.to_string();
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = value.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok());
            let Some(byte) = hex.filter(|_| value.is_char_boundary(i + 1) && value.is_char_boundary(i + 3)) else {
                return value.to_string();
            };
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| value.to_string())
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(js_space)
}

/// `value.startsWith(needle, position)` with JavaScript's clamping of the position.
fn starts_with_at(value: &str, needle: &str, position: i64) -> bool {
    let position = usize::try_from(position.max(0)).unwrap_or(0);
    value.as_bytes().get(position..).is_some_and(|rest| rest.starts_with(needle.as_bytes()))
}

pub fn expand_chat_tag_references(value: &str) -> String {
    let first = value.char_indices().find(|(_, c)| !js_space(*c)).map_or(-1, |(i, _)| i as i64);
    let last = value.trim_end_matches(js_space).len() as i64;
    let mut quote_end: i64 = -1;
    let mut out = String::new();
    let mut cursor = 0;
    for captures in tag_pattern().captures_iter(value) {
        let whole = captures.get(0).expect("whole match");
        out.push_str(&value[cursor..whole.start()]);
        cursor = whole.end();
        let encoding = captures.get(3).is_some();
        let name = decode_component(&captures[1], encoding);
        let kind = &captures[2];
        let (start, end) = (whole.start() as i64, whole.end() as i64);
        match kind {
            "quote" => {
                let pieces: Vec<&str> = name.split('\n').collect();
                let lines: Vec<String> = pieces
                    .iter()
                    .enumerate()
                    .map(|(index, line)| if index + 1 < pieces.len() { line.strip_suffix('\r').unwrap_or(line) } else { line })
                    .map(|line| if js_trim(line).is_empty() { ">".to_string() } else { format!("> {line}") })
                    .collect();
                let quote = lines.join("\n");
                let after_quote = quote_end >= 0 && {
                    let between = &value[quote_end as usize..start as usize];
                    between.chars().all(|c| js_space(c) && c != '\r' && c != '\n')
                };
                let before = |offset: i64| value.as_bytes().get(usize::try_from(offset).unwrap_or(usize::MAX)).copied();
                let separated = start <= first || starts_with_at(value, "\n\n", start - 2) || after_quote;
                let prefix = if separated {
                    ""
                } else if before(start - 1) == Some(b'\n') {
                    "\n"
                } else {
                    "\n\n"
                };
                let suffix = if end >= last || starts_with_at(value, "\n\n", end) {
                    ""
                } else if before(end) == Some(b'\n') {
                    "\n"
                } else {
                    "\n\n"
                };
                out.push_str(prefix);
                out.push_str(&quote);
                out.push_str(suffix);
                quote_end = end;
            }
            "tab" | "thread" => out.push_str(&name),
            "agent" => {
                out.push('@');
                out.push_str(&name);
            }
            "mcp" => {
                out.push_str(&name);
                out.push_str(" (MCP server)");
            }
            _ => {
                out.push_str(&name);
                out.push_str(" (skill)");
            }
        }
    }
    out.push_str(&value[cursor..]);
    out
}

pub(crate) fn downconvert_current_tags(value: &Value, key: &str) -> Value {
    match value {
        Value::String(text) => {
            if key == "text" || key == "preview" {
                Value::String(expand_chat_tag_references(text))
            } else {
                value.clone()
            }
        }
        Value::Array(items) => Value::Array(items.iter().map(|item| downconvert_current_tags(item, "")).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), downconvert_current_tags(v, k))).collect()),
        other => other.clone(),
    }
}

// ---- v1-adapter.ts (HTTP) -----------------------------------------------------------------------------------

fn to_wire_for_request_path(path: &str, value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(to_wire_agent_keys_object_for_path(path, map)),
        other => to_wire_agent_keys(other),
    }
}

fn to_current_for_response_path(path: &str, value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(to_current_agent_keys_object_for_path(path, map)),
        other => to_current_agent_keys(other),
    }
}

/// `GET /v1/agents/:id/skills` (the installed skills list is not a frozen v1 route).
fn is_installed_skills_route(method: &str, path: &str) -> bool {
    if method != "GET" {
        return false;
    }
    let name = pathname(path);
    let parts: Vec<&str> = name.split('/').collect();
    parts.len() == 5 && parts[..3] == ["", "v1", "agents"] && !parts[3].is_empty() && parts[4] == "skills"
}

/// `encodeTeamProtocolV1CurrentHttpRequest`: the JSON text.
pub fn encode_request(method: &str, path: &str, value: &Value, preserve_semantic_tags: bool) -> Res<String> {
    encode_request_with(&V1, method, path, value, preserve_semantic_tags)
}

/// `encodeTeamProtocolVNBaseCurrentHttpRequest` of the provider-aware codec of `profile`.
pub fn encode_request_with(profile: &Profile, method: &str, path: &str, value: &Value, preserve_semantic_tags: bool) -> Res<String> {
    let wire = to_wire_for_request_path(path, value);
    let down = if preserve_semantic_tags { wire } else { downconvert_current_tags(&wire, "") };
    Ok(stringify(&decode_request_with(profile, method, path, &down)?))
}

/// `decodeTeamProtocolV1CurrentHttpRequest`.
pub fn decode_request(method: &str, path: &str, value: &Value) -> Res<Value> {
    decode_request_current(&V1, method, path, value)
}

pub fn decode_request_current(profile: &Profile, method: &str, path: &str, value: &Value) -> Res<Value> {
    let decoded = decode_request_with(profile, method, path, value)?;
    Ok(match decoded {
        Value::Object(map) => Value::Object(to_current_agent_keys_object_for_path(path, &map)),
        other => other,
    })
}

/// `encodeTeamProtocolV1CurrentHttpResponse`: the JSON text.
pub fn encode_response(method: &str, path: &str, status: u16, value: &Value, preserve_semantic_tags: bool) -> Res<String> {
    encode_response_with(&V1, method, path, status, value, preserve_semantic_tags)
}

pub fn encode_response_with(profile: &Profile, method: &str, path: &str, status: u16, value: &Value, preserve_semantic_tags: bool) -> Res<String> {
    let named;
    let value = if profile.display_names && status < 400 && method == "GET" && pathname(path) == "/v1/agents/status" {
        named = with_provider_display_names(value);
        &named
    } else {
        value
    };
    let wire = to_wire_for_request_path(path, value);
    if status < 400 && is_installed_skills_route(method, path) {
        return Ok(stringify(&wire));
    }
    let down = if preserve_semantic_tags { wire } else { downconvert_current_tags(&wire, "") };
    Ok(stringify(&decode_response_with(profile, method, path, status, &down)?))
}

/// `decodeTeamProtocolV1CurrentHttpResponse`.
pub fn decode_response(method: &str, path: &str, status: u16, value: &Value) -> Res<Value> {
    decode_response_current(&V1, method, path, status, value)
}

pub fn decode_response_current(profile: &Profile, method: &str, path: &str, status: u16, value: &Value) -> Res<Value> {
    if status < 400 && is_installed_skills_route(method, path) {
        return Ok(to_current_for_response_path(path, value));
    }
    Ok(to_current_for_response_path(path, &decode_response_with(profile, method, path, status, value)?))
}

const PROVIDER_NAMES: &[(&str, &str)] = &[
    ("codex", "ChatGPT"),
    ("claude", "Claude"),
    ("grok", "Grok"),
    ("opencode", "OpenCode"),
    ("antigravity", "Gemini"),
    ("cursor", "Cursor"),
    ("cline", "Cline"),
    ("pi", "Pi"),
    ("muse", "Muse"),
    ("inception", "Inception"),
    ("deepseek", "DeepSeek"),
    ("openrouter", "OpenRouter"),
    ("hermes", "Hermes"),
    ("acp", "Custom agent"),
    ("kimi", "Kimi"),
    ("devin", "Devin"),
    ("copilot", "GitHub Copilot"),
    ("mistral", "Mistral"),
];

/// `withProviderDisplayNames` of `v8-base-adapter.ts`.
pub(crate) fn with_provider_display_names(status: &Value) -> Value {
    let Value::Object(map) = status else { return status.clone() };
    let Some(Value::Array(rows)) = map.get("providers") else { return status.clone() };
    let rows = rows
        .iter()
        .map(|row| {
            if let Value::Object(fields) = row
                && !fields.contains_key("displayName")
                && let Some(Value::String(id)) = fields.get("id")
                && let Some((_, name)) = PROVIDER_NAMES.iter().find(|(known, _)| known == id)
            {
                let mut copy = fields.clone();
                copy.insert("displayName".into(), Value::String((*name).into()));
                return Value::Object(copy);
            }
            row.clone()
        })
        .collect();
    let mut copy = map.clone();
    copy.insert("providers".into(), Value::Array(rows));
    Value::Object(copy)
}
