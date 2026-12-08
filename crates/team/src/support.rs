//! Version negotiation and compatibility decoding for every protocol version.
//!
//! Sources: `v1.ts` (`decodeTeamProtocolSupportV1`, `highestCommonTeamProtocol`),
//! `provider-aware-codec.ts` (v3..v8 support decoder), `v9.ts`, `v10.ts` (capability and absent lists),
//! `current.ts` (`teamWebRtcClientProtocol`, `readTeamHostCompatibility`, header helpers).

use std::collections::HashSet;
use std::future::Future;

use serde_json::{Map, Value};

use crate::capabilities::{
    TEAM_ABSENT_CAPABILITIES_HEADER, TEAM_CAPABILITIES_HEADER, TEAM_LONG_CAPABILITY_LISTS_CAPABILITY,
    TEAM_PROTOCOL_V3, TEAM_PROTOCOL_V9, TEAM_PROTOCOL_V10, TEAM_PROTOCOL_VERSION_HEADER, is_capability_name, registry,
};
use crate::error::ProtocolError;
use crate::js::{as_number, is_safe_integer, number_from_text, utf16_len};

type Result<T> = std::result::Result<T, ProtocolError>;

const SUPPORT_ERROR: &str = "Invalid Team API compatibility response.";
const LISTS_ERROR: &str = "Invalid Team API capability lists.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolRange {
    pub minimum: u32,
    pub maximum: u32,
}

/// What `GET /v1/compatibility` answers (v1..v9 shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolSupport {
    pub app_version: String,
    pub protocol: ProtocolRange,
    pub capabilities: Vec<String>,
}

impl ProtocolSupport {
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("appVersion".into(), self.app_version.clone().into());
        map.insert(
            "protocol".into(),
            Value::Object(Map::from_iter([
                ("minimum".to_string(), Value::from(self.protocol.minimum)),
                ("maximum".to_string(), Value::from(self.protocol.maximum)),
            ])),
        );
        map.insert("capabilities".into(), self.capabilities.clone().into());
        Value::Object(map)
    }
}

/// The v10 answer: the capabilities that differ from the shared baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolSupportV10 {
    pub support: ProtocolSupport,
    pub absent: Vec<String>,
}

impl ProtocolSupportV10 {
    pub fn to_value(&self) -> Value {
        let mut value = self.support.to_value();
        if let Value::Object(map) = &mut value {
            map.insert("absent".into(), self.absent.clone().into());
        }
        value
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityLists {
    pub capabilities: Vec<String>,
    pub absent: Vec<String>,
}

fn protocol_version(value: &Value) -> Option<u32> {
    as_number(value).filter(|n| is_safe_integer(*n) && (1.0..=65_535.0).contains(n)).map(|n| n as u32)
}

fn dedupe(list: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    list.iter().filter(|item| seen.insert(item.as_str())).cloned().collect()
}

fn capability_list(value: &Value, maximum: usize) -> Option<Vec<String>> {
    let items = value.as_array()?;
    if items.len() > maximum {
        return None;
    }
    items.iter().map(|item| item.as_str().filter(|s| is_capability_name(s)).map(str::to_string)).collect()
}

/// `decodeTeamProtocolSupportProviderAware(value, maximumCapabilities)`; v1 uses 64 and v9 256.
pub fn decode_support(value: &Value, maximum_capabilities: usize) -> Result<ProtocolSupport> {
    let fail = || ProtocolError::new(SUPPORT_ERROR);
    let map = value.as_object().ok_or_else(fail)?;
    let app_version = map.get("appVersion").and_then(Value::as_str).filter(|s| utf16_len(s) <= 64).ok_or_else(fail)?;
    let protocol = map.get("protocol").and_then(Value::as_object).ok_or_else(fail)?;
    let minimum = protocol.get("minimum").and_then(protocol_version).ok_or_else(fail)?;
    let maximum = protocol.get("maximum").and_then(protocol_version).ok_or_else(fail)?;
    if minimum > maximum {
        return Err(fail());
    }
    let capabilities = map.get("capabilities").and_then(|c| capability_list(c, maximum_capabilities)).ok_or_else(fail)?;
    Ok(ProtocolSupport {
        app_version: app_version.to_string(),
        protocol: ProtocolRange { minimum, maximum },
        capabilities: dedupe(&capabilities),
    })
}

/// `decodeTeamProtocolSupportV1`: at most 64 capabilities.
pub fn decode_support_v1(value: &Value) -> Result<ProtocolSupport> {
    decode_support(value, registry().limit_of(1))
}

/// The v3..v8 decoder (`decodeTeamProtocolSupportProviderAware` with its default limit, 64).
pub fn decode_support_provider_aware(value: &Value) -> Result<ProtocolSupport> {
    decode_support(value, registry().limit_of(4))
}

/// `decodeTeamProtocolSupportV9`: at most 256 capabilities.
pub fn decode_support_v9(value: &Value) -> Result<ProtocolSupport> {
    decode_support(value, registry().limit_of(TEAM_PROTOCOL_V9))
}

/// `readTeamCapabilitiesV10`: `None` where the lists are not valid.
pub fn read_capability_lists_v10(capabilities: &Value, absent: &Value) -> Option<CapabilityLists> {
    let limit = registry().limit_of(TEAM_PROTOCOL_V10);
    let absent_limit = registry().limit_of(TEAM_PROTOCOL_V9);
    let capabilities = capability_list(capabilities, limit)?;
    let absent = capability_list(absent, absent_limit)?;
    Some(CapabilityLists { capabilities: dedupe(&capabilities), absent: dedupe(&absent) })
}

pub fn decode_capability_lists_v10(capabilities: &Value, absent: &Value) -> Result<CapabilityLists> {
    read_capability_lists_v10(capabilities, absent).ok_or_else(|| ProtocolError::new(LISTS_ERROR))
}

/// `hasTeamProtocolV10Lists`: the answer carries an `absent` key.
pub fn has_v10_lists(value: &Value) -> bool {
    value.as_object().is_some_and(|map| map.contains_key("absent"))
}

/// `decodeTeamProtocolSupportV10`.
pub fn decode_support_v10(value: &Value) -> Result<ProtocolSupportV10> {
    let support = decode_support(value, registry().limit_of(TEAM_PROTOCOL_V10))?;
    let map = value.as_object().ok_or_else(|| ProtocolError::new(SUPPORT_ERROR))?;
    let capabilities_value: Value = support.capabilities.clone().into();
    let lists = decode_capability_lists_v10(&capabilities_value, map.get("absent").unwrap_or(&Value::Null))?;
    // `absent` missing is `undefined` in TypeScript: not an array, so the lists fail.
    if !map.contains_key("absent") {
        return Err(ProtocolError::new(LISTS_ERROR));
    }
    Ok(ProtocolSupportV10 {
        support: ProtocolSupport { capabilities: lists.capabilities, ..support },
        absent: lists.absent,
    })
}

/// `expandTeamCapabilitiesV10`: the baseline minus `absent`, plus the listed capabilities.
pub fn expand_capabilities_v10(lists: &CapabilityLists) -> Vec<String> {
    let absent: HashSet<&str> = lists.absent.iter().map(String::as_str).collect();
    let mut all: Vec<String> = registry().v10_baseline().into_iter().filter(|c| !absent.contains(c.as_str())).collect();
    all.extend(lists.capabilities.iter().cloned());
    dedupe(&all)
}

/// `encodeTeamCapabilitiesV10`: the capabilities that are not in the baseline, and the baseline ones that are missing.
pub fn encode_capabilities_v10(capabilities: &[String]) -> CapabilityLists {
    let served: HashSet<&str> = capabilities.iter().map(String::as_str).collect();
    let baseline = registry().v10_baseline();
    let baseline_set: HashSet<&str> = baseline.iter().map(String::as_str).collect();
    let listed: Vec<String> = dedupe(capabilities)
        .into_iter()
        .filter(|c| !baseline_set.contains(c.as_str()) || c == TEAM_LONG_CAPABILITY_LISTS_CAPABILITY)
        .collect();
    CapabilityLists {
        capabilities: listed,
        absent: baseline.iter().filter(|c| !served.contains(c.as_str())).cloned().collect(),
    }
}

/// `teamCapabilityLists`: below v10 the list goes as is; from v10 it is split into list and absent list.
pub fn capability_lists(protocol: Option<i64>, capabilities: &[String]) -> (Vec<String>, Option<Vec<String>>) {
    match protocol {
        Some(p) if p >= i64::from(TEAM_PROTOCOL_V10) => {
            let lists = encode_capabilities_v10(capabilities);
            if lists.absent.is_empty() { (lists.capabilities, None) } else { (lists.capabilities, Some(lists.absent)) }
        }
        _ => (capabilities.to_vec(), None),
    }
}

/// `teamCapabilityHeaders`.
pub fn capability_headers(protocol: Option<i64>, capabilities: &[String]) -> Vec<(String, String)> {
    let (list, absent) = capability_lists(protocol, capabilities);
    let mut headers = vec![(TEAM_CAPABILITIES_HEADER.to_string(), list.join(","))];
    if let Some(absent) = absent {
        headers.push((TEAM_ABSENT_CAPABILITIES_HEADER.to_string(), absent.join(",")));
    }
    headers
}

/// `decodeTeamProtocolSupportExpanded`: a v10 answer is expanded to the full capability list.
pub fn decode_support_expanded(value: &Value) -> Result<ProtocolSupport> {
    if !has_v10_lists(value) {
        return decode_support_v9(value);
    }
    let support = decode_support_v10(value)?;
    let lists = CapabilityLists { capabilities: support.support.capabilities.clone(), absent: support.absent.clone() };
    Ok(ProtocolSupport {
        app_version: support.support.app_version,
        protocol: support.support.protocol,
        capabilities: expand_capabilities_v10(&lists),
    })
}

// ------------------------------------------------------------------ negotiation

/// `highestCommonTeamProtocol`.
pub fn highest_common_protocol(local: ProtocolRange, remote: ProtocolRange) -> Option<u32> {
    let minimum = local.minimum.max(remote.minimum);
    let maximum = local.maximum.min(remote.maximum);
    (minimum <= maximum).then_some(maximum)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateDirection {
    ClientUpdateRequired,
    HostUpdateRequired,
}

impl UpdateDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            UpdateDirection::ClientUpdateRequired => "client_update_required",
            UpdateDirection::HostUpdateRequired => "host_update_required",
        }
    }
}

/// `teamProtocolUpdateDirection`: who has to update when there is no common version.
pub fn protocol_update_direction(local: ProtocolRange, remote: ProtocolRange) -> Option<UpdateDirection> {
    if highest_common_protocol(local, remote).is_some() {
        return None;
    }
    Some(if local.maximum < remote.minimum {
        UpdateDirection::ClientUpdateRequired
    } else {
        UpdateDirection::HostUpdateRequired
    })
}

/// `TEAM_WEBRTC_CLIENT_PROTOCOL`: the desktop and mobile peers speak v3..v9 over WebRTC.
pub const WEBRTC_CLIENT_PROTOCOL: ProtocolRange = ProtocolRange { minimum: TEAM_PROTOCOL_V3, maximum: TEAM_PROTOCOL_V9 };
/// `TEAM_WEB_CLIENT_PROTOCOL`: the web client speaks v3..v10.
pub const WEB_CLIENT_PROTOCOL: ProtocolRange = ProtocolRange { minimum: TEAM_PROTOCOL_V3, maximum: TEAM_PROTOCOL_V10 };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Negotiated {
    pub protocol: Option<u32>,
    pub update: Option<UpdateDirection>,
}

/// `teamWebRtcClientProtocol`.
pub fn negotiate(host: ProtocolRange, client: ProtocolRange) -> Negotiated {
    Negotiated { protocol: highest_common_protocol(client, host), update: protocol_update_direction(client, host) }
}

/// `readTeamHostCompatibility`. A v10 host answers the v9 shape to a peer that did not send the v10 headers,
/// so after a first read that has no lists, a client that reaches v10 reads once more.
pub async fn read_host_compatibility<F, Fut, E>(
    mut read: F,
    client: ProtocolRange,
) -> std::result::Result<(ProtocolSupport, Negotiated), E>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = std::result::Result<Value, E>>,
    E: From<ProtocolError>,
{
    let first = read().await?;
    let support = decode_support_expanded(&first)?;
    let negotiated = negotiate(support.protocol, client);
    if has_v10_lists(&first) || negotiated.update.is_some() || negotiated.protocol.unwrap_or(0) < TEAM_PROTOCOL_V10 {
        return Ok((support, negotiated));
    }
    let second = read().await?;
    Ok((decode_support_expanded(&second)?, negotiated))
}

// -------------------------------------------------------------- request headers

/// A request header as Node holds it: one text, or a list of texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderValue {
    One(String),
    Many(Vec<String>),
}

impl HeaderValue {
    fn joined(&self) -> String {
        match self {
            HeaderValue::One(text) => text.clone(),
            HeaderValue::Many(items) => items.join(","),
        }
    }

    /// `firstHeaderValue`.
    fn first(&self) -> Option<String> {
        let first = match self {
            HeaderValue::One(text) => text.split(',').next().map(str::to_string),
            HeaderValue::Many(items) => items.first().cloned(),
        };
        first.map(|text| text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}').to_string())
    }
}

/// `requestProtocol`: the `CodeBot-Protocol-Version` header, or v1 when it is missing or not a safe integer.
pub fn request_protocol(header: impl Fn(&str) -> Option<HeaderValue>) -> i64 {
    let raw = header(TEAM_PROTOCOL_VERSION_HEADER).and_then(|value| value.first()).filter(|text| !text.is_empty());
    let Some(raw) = raw else { return 1 };
    match number_from_text(&raw) {
        Some(number) if is_safe_integer(number) => number as i64,
        _ => 1,
    }
}

fn header_capability_list(header: &impl Fn(&str) -> Option<HeaderValue>, name: &str) -> Option<Vec<String>> {
    let value = header(name).map(|v| v.joined()).unwrap_or_default();
    if value.is_empty() {
        return Some(Vec::new());
    }
    if utf16_len(&value) > 8_192 {
        return None;
    }
    Some(value.split(',').map(|item| item.trim().to_string()).collect())
}

/// `requestCapabilityListsV10`.
pub fn request_capability_lists_v10(header: impl Fn(&str) -> Option<HeaderValue>) -> Option<CapabilityLists> {
    let capabilities: Value = header_capability_list(&header, TEAM_CAPABILITIES_HEADER)?.into();
    let absent: Value = header_capability_list(&header, TEAM_ABSENT_CAPABILITIES_HEADER)?.into();
    read_capability_lists_v10(&capabilities, &absent)
}

/// `requestCapabilities`: the capabilities a peer announced, limited to the ones this host knows.
pub fn request_capabilities(header: impl Fn(&str) -> Option<HeaderValue>) -> Vec<String> {
    let protocol = request_protocol(&header);
    let reg = registry();
    if protocol >= i64::from(TEAM_PROTOCOL_V10) {
        return match request_capability_lists_v10(&header) {
            Some(lists) => expand_capabilities_v10(&lists).into_iter().filter(|c| reg.is_current(c)).collect(),
            None => Vec::new(),
        };
    }
    let value = header(TEAM_CAPABILITIES_HEADER).map(|v| v.joined()).unwrap_or_default();
    let max_text = if protocol >= i64::from(TEAM_PROTOCOL_V9) { 8_192 } else { 4_096 };
    if value.is_empty() || utf16_len(&value) > max_text {
        return Vec::new();
    }
    let items: Vec<String> = value.split(',').map(|item| item.trim().to_string()).collect();
    if items.len() > reg.capability_limit(Some(protocol)) {
        return Vec::new();
    }
    dedupe(&items.into_iter().filter(|c| reg.is_current(c)).collect::<Vec<_>>())
}
