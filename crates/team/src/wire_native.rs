//! Hand-ported leaf checks of the per-route body decoders (closures the interpreter cannot read from the source).
//! Each function is named in `tests/ts/wire-leaves.ts` and verified against the TypeScript closure by `tests/wire.rs`.
//! A native gets its schema object (`message` and other parameters) and the value (`None` is `undefined`).

use serde_json::{Map, Value};

use crate::error::ProtocolError;
use crate::js::{as_number, is_safe_integer, utf16_len};
use crate::wire::{js_space, Check, Schema};

pub type NativeFn = fn(&Value, Option<&Value>) -> Result<Value, ProtocolError>;
type Res = Result<Value, ProtocolError>;

pub fn lookup(name: &str) -> Option<NativeFn> {
    Some(match name {
        "sessionValue" => session_value,
        "sessionOverrides" => session_overrides,
        "sessionOption" => session_option,
        "countRange" => count_range,
        "pinsTime" => pins_time,
        "requestId" => request_id,
        "creditAmount" => credit_amount,
        "threadTitle" => thread_title,
        "safeMode" => safe_mode,
        "eventPointer" => event_pointer,
        "eventValue" => event_value,
        "crmDetails" => crm_details,
        "crmApply" => crm_apply,
        "clearTarget" => clear_target,
        "routineDate" => routine_date,
        "fieldMap" => field_map,
        "httpSignInAnswer" => http_sign_in_answer,
        "permissionAnswer" => permission_answer,
        "signInStorage" => sign_in_storage,
        "clientPresence" => client_presence,
        "clientAnswer" => client_answer,
        "agentTaskConversation" => |_, value| crate::conversation::agent_task_conversation(value),
        "threadSearchPage" => |_, value| crate::conversation::thread_search_page(value),
        "releasedSchedule" => |_, value| crate::conversation::released_schedule(value),
        _ => return None,
    })
}

fn err(message: &str) -> ProtocolError {
    ProtocolError::new(message)
}

fn message(params: &Value) -> &str {
    params.get("message").and_then(Value::as_str).unwrap_or_default()
}

/// `isDynamicRecord`: an object that is not an array.
fn record(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

fn ident(value: Option<&Value>) -> Res {
    Schema::Identifier.decode(value)
}

fn text(max: usize, value: Option<&Value>) -> Res {
    Schema::Text(max, None).decode(value)
}

fn flag(value: Option<&Value>) -> Res {
    Schema::Boolean.decode(value)
}

fn fields(required: Vec<(&str, Schema)>, optional: Vec<(&str, Schema)>) -> Schema {
    Schema::Fields {
        required: required.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
        optional: optional.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
    }
}

fn text_check(max_length: usize, non_empty: bool, message: &str) -> Schema {
    Schema::Check(Box::new(Check { text: true, non_empty, max_length: Some(max_length), message: message.to_string(), ..Check::default() }))
}

/// The entries of an object in JavaScript order.
fn entries(map: &Map<String, Value>) -> Vec<(&String, &Value)> {
    crate::wire::js_entries(map)
}

fn setting_id(value: Option<&Value>) -> Res {
    text_check(256, true, "Invalid session setting id.").decode(value)
}

fn session_value(_: &Value, value: Option<&Value>) -> Res {
    match value {
        Some(Value::Bool(b)) => Ok((*b).into()),
        other => text(4096, other),
    }
}

fn session_overrides(params: &Value, value: Option<&Value>) -> Res {
    let _ = params;
    let Some(map) = record(value).filter(|m| m.len() <= 64) else { return Err(err("Invalid session setting overrides.")) };
    let mut out = Map::new();
    for (key, entry) in entries(map) {
        setting_id(Some(&Value::String(key.clone())))?;
        out.insert(key.clone(), session_value(params, Some(entry))?);
    }
    Ok(Value::Object(out))
}

fn session_option(_: &Value, value: Option<&Value>) -> Res {
    let bad = || err("Invalid session setting.");
    let Some(map) = record(value) else { return Err(bad()) };
    let kind = map.get("type").and_then(Value::as_str).filter(|k| *k == "boolean" || *k == "select").ok_or_else(bad)?;
    let base = fields(
        vec![("id", text_check(256, true, "Invalid session setting id.")), ("name", Schema::Text(4096, None))],
        vec![("description", Schema::Text(16384, None)), ("category", Schema::Text(256, None))],
    )
    .decode(value)?;
    let Value::Object(mut out) = base else { return Err(bad()) };
    out.insert("type".into(), kind.into());
    if kind == "boolean" {
        out.insert("currentValue".into(), flag(map.get("currentValue"))?);
    } else {
        out.insert("currentValue".into(), text(4096, map.get("currentValue"))?);
        let Some(options) = map.get("options").and_then(Value::as_array).filter(|o| o.len() <= 4096) else { return Err(err("Invalid session settings list.")) };
        let choice = fields(
            vec![("value", Schema::Text(4096, None)), ("name", Schema::Text(4096, None))],
            vec![("description", Schema::Text(16384, None)), ("group", Schema::Text(4096, None))],
        );
        let decoded = options.iter().map(|o| choice.decode(Some(o))).collect::<Result<Vec<_>, _>>()?;
        out.insert("options".into(), Value::Array(decoded));
    }
    Ok(Value::Object(out))
}

/// `count(value)` first, then a range with the own message.
fn count_range(params: &Value, value: Option<&Value>) -> Res {
    let decoded = Schema::Count.decode(value)?;
    let n = as_number(&decoded).unwrap_or(f64::NAN);
    let min = params.get("min").and_then(Value::as_f64).unwrap_or(f64::NEG_INFINITY);
    let max = params.get("max").and_then(Value::as_f64).unwrap_or(f64::INFINITY);
    if n < min || n > max {
        return Err(err(message(params)));
    }
    Ok(decoded)
}

/// `nullable(string(64))`, then not empty and a time `Date.parse` understands.
fn pins_time(params: &Value, value: Option<&Value>) -> Res {
    match value {
        Some(Value::Null) => Ok(Value::Null),
        other => {
            let decoded = text(64, other)?;
            let s = decoded.as_str().unwrap_or_default();
            if s.is_empty() || crate::jsdate::parse(s).is_none() {
                return Err(err(message(params)));
            }
            Ok(decoded)
        }
    }
}

/// A number, or a text of 1 to 128 units.
fn request_id(params: &Value, value: Option<&Value>) -> Res {
    match value {
        Some(Value::Number(_)) => Ok(value.cloned().unwrap_or(Value::Null)),
        Some(Value::String(s)) if (1..=128).contains(&utf16_len(s)) => Ok(Value::String(s.clone())),
        _ => Err(err(message(params))),
    }
}

/// JavaScript `Math.round`.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

fn credit_amount(params: &Value, value: Option<&Value>) -> Res {
    let ok = value.and_then(Value::as_f64).is_some_and(|v| {
        if !v.is_finite() || v < 0.0 {
            return false;
        }
        let tenths = js_round(v * 10.0);
        is_safe_integer(tenths) && (v * 10.0 - tenths).abs() < 1e-6
    });
    if ok { Ok(value.cloned().unwrap_or(Value::Null)) } else { Err(err(message(params))) }
}

fn thread_title(params: &Value, value: Option<&Value>) -> Res {
    let bad = || err(message(params));
    let Some(Value::String(s)) = value else { return Err(bad()) };
    let trimmed = s.trim_matches(js_space);
    if trimmed.is_empty() || utf16_len(trimmed) > 120 || trimmed.chars().any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}') {
        return Err(bad());
    }
    Ok(trimmed.into())
}

fn safe_mode(params: &Value, value: Option<&Value>) -> Res {
    match value {
        None | Some(Value::Null) => Ok(Value::Null),
        Some(Value::Object(m)) if m.is_empty() => Ok(Value::Null),
        _ => Err(err(message(params))),
    }
}

fn event_pointer(params: &Value, value: Option<&Value>) -> Res {
    let decoded = text(2048, value)?;
    let pointer = decoded.as_str().unwrap_or_default();
    if !pointer.is_empty() {
        let bytes: Vec<char> = pointer.chars().collect();
        let bad_escape = bytes.iter().enumerate().any(|(i, c)| *c == '~' && !matches!(bytes.get(i + 1), Some('0') | Some('1')));
        if !pointer.starts_with('/') || bad_escape {
            return Err(err(message(params)));
        }
    }
    Ok(decoded)
}

fn event_value(params: &Value, value: Option<&Value>) -> Res {
    match value {
        Some(Value::Null) | Some(Value::String(_)) | Some(Value::Bool(_)) | Some(Value::Number(_)) => Ok(value.cloned().unwrap_or(Value::Null)),
        _ => Err(err(message(params))),
    }
}

fn crm_details(params: &Value, value: Option<&Value>) -> Res {
    let bad = || err(message(params));
    let Some(map) = record(value).filter(|m| m.len() <= 16) else { return Err(bad()) };
    let mut out = Map::new();
    for (key, item) in entries(map) {
        if utf16_len(key) > 48 {
            return Err(bad());
        }
        match item {
            Value::Null | Value::Number(_) => {}
            Value::String(s) if utf16_len(s) <= 4000 => {}
            _ => return Err(bad()),
        }
        out.insert(key.clone(), item.clone());
    }
    Ok(Value::Object(out))
}

fn crm_apply(_: &Value, value: Option<&Value>) -> Res {
    if record(value).is_some_and(|m| m.get("ok") == Some(&Value::Bool(false))) {
        return fields(vec![("ok", Schema::Boolean), ("conflict", Schema::OneOf(vec!["revision".into()]))], vec![]).decode(value);
    }
    fields(vec![("ok", Schema::Boolean), ("id", Schema::Nullable(Box::new(Schema::Identifier)))], vec![]).decode(value)
}

fn clear_target(params: &Value, value: Option<&Value>) -> Res {
    let profile = Schema::Pattern { regex: regex::Regex::new("^[0-9a-f]{32}$").expect("regex"), message: "Invalid browser profile id.".into() };
    let decoded = fields(vec![], vec![("profileId", profile), ("agentId", Schema::Identifier)]).decode(value)?;
    if decoded.as_object().map_or(0, Map::len) != 1 {
        return Err(err(message(params)));
    }
    Ok(decoded)
}

fn http_sign_in_answer(params: &Value, value: Option<&Value>) -> Res {
    let bad = || err(message(params));
    let Some(map) = record(value) else { return Err(bad()) };
    if map.get("cancel") == Some(&Value::Bool(true)) && map.keys().all(|k| k == "tabId" || k == "cancel") {
        return fields(vec![("tabId", Schema::Identifier), ("cancel", Schema::Boolean)], vec![]).decode(value);
    }
    if map.keys().any(|k| k != "tabId" && k != "username" && k != "password") {
        return Err(bad());
    }
    fields(vec![("tabId", Schema::Identifier), ("username", Schema::Text(1024, None)), ("password", Schema::Text(4096, None))], vec![]).decode(value)
}

fn bounded(value: Option<&Value>, min: f64, max: f64) -> bool {
    matches!(value, Some(Value::Number(_))) && value.and_then(Value::as_f64).is_some_and(|n| n.is_finite() && n >= min && n <= max)
}

fn permission_answer(params: &Value, value: Option<&Value>) -> Res {
    let bad = || err(message(params));
    let allowed = ["tabId", "requestId", "allow", "always", "location"];
    let Some(map) = record(value).filter(|m| m.keys().all(|k| allowed.contains(&k.as_str())) && matches!(m.get("allow"), Some(Value::Bool(_)))) else { return Err(bad()) };
    let allow = map.get("allow") == Some(&Value::Bool(true));
    let tab_id = ident(map.get("tabId"))?;
    let request_id = ident(map.get("requestId"))?;
    if map.get("location").is_some() && !allow {
        return Err(bad());
    }
    let always = map.get("always");
    if let Some(a) = always {
        match a {
            Value::Bool(b) if !*b || allow => {}
            _ => return Err(bad()),
        }
    }
    let mut out = Map::new();
    out.insert("tabId".into(), tab_id);
    out.insert("requestId".into(), request_id);
    out.insert("allow".into(), allow.into());
    if always == Some(&Value::Bool(true)) {
        out.insert("always".into(), true.into());
    }
    if let Some(location) = map.get("location") {
        let loc_bad = || err("Invalid browser location.");
        let Some(l) = location.as_object().filter(|l| l.keys().all(|k| k == "latitude" || k == "longitude" || k == "accuracyMeters")) else { return Err(loc_bad()) };
        let accuracy = l.get("accuracyMeters");
        if !bounded(l.get("latitude"), -90.0, 90.0) || !bounded(l.get("longitude"), -180.0, 180.0) || !(accuracy == Some(&Value::Null) || bounded(accuracy, 0.0, 100_000.0)) {
            return Err(loc_bad());
        }
        let mut o = Map::new();
        o.insert("latitude".into(), l["latitude"].clone());
        o.insert("longitude".into(), l["longitude"].clone());
        o.insert("accuracyMeters".into(), l["accuracyMeters"].clone());
        out.insert("location".into(), Value::Object(o));
    }
    Ok(Value::Object(out))
}

/// `isBrowserSignInOrigin`: a http(s) URL that is its own origin.
fn is_sign_in_origin(text: &str) -> bool {
    url::Url::parse(text).is_ok_and(|u| (u.scheme() == "https" || u.scheme() == "http") && u.origin().ascii_serialization() == text)
}

fn sign_in_storage(params: &Value, value: Option<&Value>) -> Res {
    const TEXT: usize = 256 * 1024;
    let entry = fields(vec![("name", Schema::Text(TEXT, None)), ("value", Schema::Text(TEXT, None))], vec![]);
    let list = Schema::List { inner: Box::new(entry), max: 1000, message: None, empty_message: None };
    let decoded = fields(vec![("origin", Schema::Text(300, None)), ("entries", list)], vec![]).decode(value)?;
    let origin = decoded["origin"].as_str().unwrap_or_default();
    let total: usize = decoded["entries"].as_array().map_or(0, |items| items.iter().map(|i| utf16_len(i["name"].as_str().unwrap_or_default()) + utf16_len(i["value"].as_str().unwrap_or_default())).sum());
    if !is_sign_in_origin(origin) || total > TEXT {
        return Err(err(message(params)));
    }
    Ok(decoded)
}

const INVALID_CLIENT: &str = "Invalid client browser value.";

fn client_text(value: Option<&Value>, max: usize, min: usize) -> Result<String, ProtocolError> {
    match value {
        Some(Value::String(s)) if utf16_len(s) >= min && utf16_len(s) <= max => Ok(s.clone()),
        _ => Err(err(INVALID_CLIENT)),
    }
}

fn client_tab(value: Option<&Value>) -> Res {
    let Some(map) = record(value) else { return Err(err(INVALID_CLIENT)) };
    let Some(Value::Bool(active)) = map.get("active") else { return Err(err(INVALID_CLIENT)) };
    let id = match map.get("id") {
        Some(Value::String(s)) if (1..=64).contains(&utf16_len(s)) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') => s.clone(),
        _ => return Err(err(INVALID_CLIENT)),
    };
    let mut out = Map::new();
    out.insert("id".into(), id.into());
    out.insert("url".into(), client_text(map.get("url"), 8192, 0)?.into());
    out.insert("title".into(), client_text(map.get("title"), 500, 0)?.into());
    out.insert("active".into(), (*active).into());
    Ok(Value::Object(out))
}

fn client_presence(_: &Value, value: Option<&Value>) -> Res {
    let bad = || err(INVALID_CLIENT);
    let Some(map) = record(value) else { return Err(bad()) };
    let (Some(Value::Bool(sharing)), Some(Value::Array(tabs))) = (map.get("sharing"), map.get("tabs")) else { return Err(bad()) };
    if tabs.len() > 50 {
        return Err(bad());
    }
    let tabs = tabs.iter().map(|t| client_tab(Some(t))).collect::<Result<Vec<_>, _>>()?;
    let mut out = Map::new();
    out.insert("sharing".into(), (*sharing).into());
    out.insert("tabs".into(), Value::Array(tabs));
    Ok(Value::Object(out))
}

fn client_result(value: Option<&Value>) -> Res {
    let Some(map) = record(value) else { return Err(err(INVALID_CLIENT)) };
    let image = if map.get("image") == Some(&Value::Null) {
        Value::Null
    } else {
        let image = client_text(map.get("image"), 800_000, 1)?;
        let body = image.trim_end_matches('=');
        if image.len() - body.len() > 2 || body.is_empty() || !body.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/') {
            return Err(err(INVALID_CLIENT));
        }
        image.into()
    };
    let text = client_text(map.get("text"), 64_000, 0)?;
    let tab = if map.get("tab") == Some(&Value::Null) { Value::Null } else { client_tab(map.get("tab"))? };
    let mut out = Map::new();
    out.insert("text".into(), text.into());
    out.insert("image".into(), image);
    out.insert("tab".into(), tab);
    Ok(Value::Object(out))
}

fn client_answer(_: &Value, value: Option<&Value>) -> Res {
    let Some(map) = record(value) else { return Err(err(INVALID_CLIENT)) };
    let id = client_text(map.get("id"), 128, 1)?;
    let mut out = Map::new();
    out.insert("id".into(), id.into());
    if map.get("ok") == Some(&Value::Bool(true)) {
        out.insert("ok".into(), true.into());
        out.insert("result".into(), client_result(map.get("result"))?);
        return Ok(Value::Object(out));
    }
    let code = map.get("code").and_then(Value::as_str).filter(|c| ["denied", "not-shared", "not-found", "timeout", "failed"].contains(c));
    if map.get("ok") != Some(&Value::Bool(false)) || code.is_none() {
        return Err(err(INVALID_CLIENT));
    }
    out.insert("ok".into(), false.into());
    out.insert("error".into(), client_text(map.get("error"), 2000, 0)?.into());
    out.insert("code".into(), code.unwrap_or_default().into());
    Ok(Value::Object(out))
}

/// `YYYY-MM-DD` that names a real day (years 0 to 99 never round-trip through `Date.UTC`).
fn routine_date(params: &Value, value: Option<&Value>) -> Res {
    let bad = || err(message(params));
    let Some(Value::String(s)) = value else { return Err(bad()) };
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !digits(0..4) || !digits(5..7) || !digits(8..10) {
        return Err(bad());
    }
    let (year, month, day): (u32, u32, u32) = (s[0..4].parse().unwrap_or(0), s[5..7].parse().unwrap_or(0), s[8..10].parse().unwrap_or(0));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    if year < 100 || day < 1 || day > days {
        return Err(bad());
    }
    Ok(s.as_str().into())
}

/// An object of at most 32 named values (name 1 to 64 units): a boolean, a finite number or a text up to 20000 units.
fn field_map(params: &Value, value: Option<&Value>) -> Res {
    let bad = || err(message(params));
    let value_message = params.get("valueMessage").and_then(Value::as_str).unwrap_or_default();
    let Some(map) = record(value) else { return Err(bad()) };
    if map.len() > 32 || map.keys().any(|k| k.is_empty() || utf16_len(k) > 64) {
        return Err(bad());
    }
    let mut out = Map::new();
    for (key, item) in entries(map) {
        match item {
            Value::Bool(_) | Value::Number(_) => {}
            Value::String(s) if utf16_len(s) <= 20_000 => {}
            _ => return Err(err(value_message)),
        }
        out.insert(key.clone(), item.clone());
    }
    Ok(Value::Object(out))
}
