//! The webhook routines of the transfer (`#readWebhookRoutines`, `#importWebhookRoutines` and `decodeWebhookRoutine`
//! of `instance-transfer-service.ts`). Without the app's `WebhookRoutinesPort` the agents have none.
use codebot_app_catalog::agent_text::source_text;
use codebot_app_catalog::error::ChannelError;
use codebot_app_catalog::import::archive::error_text;
use serde_json::{Map, Value, json};

use crate::parts::WebhookRoutinesPort;

const LIMIT_POLICIES: [&str; 2] = ["wait", "skip"];
const MISSED_POLICIES: [&str; 2] = ["skip", "run-once"];
const RUN_PLACES: [&str; 2] = ["chat", "thread"];

fn truthy(value: &Value) -> bool {
    !(value.is_null() || value.as_bool() == Some(false) || value.as_str() == Some("") || value.as_f64() == Some(0.0))
}

/// `readWebhookRoutines(owner)`: the webhook routines of the owner as transfer routines. A failed read gives none.
pub async fn read_webhook_routines(port: Option<&dyn WebhookRoutinesPort>, owner: Value) -> Vec<Value> {
    let Some(port) = port else { return Vec::new() };
    let Ok(routines) = port.list(owner).await else { return Vec::new() };
    routines
        .iter()
        .filter(|routine| routine["trigger"]["kind"] == "webhook")
        .map(|routine| {
            let mut item = json!({
                "key": routine["id"], "name": routine["name"], "instruction": routine["instruction"],
                "active": routine["active"], "timezone": routine["timezone"],
                "eventType": routine["trigger"]["eventType"], "filters": routine["trigger"]["filters"],
            });
            for name in ["limitPolicy", "missedPolicy", "runIn"] {
                if truthy(&routine[name]) {
                    item[name] = routine[name].clone();
                }
            }
            item
        })
        .collect()
}

/// `isEventFilter(value)`: a pointer of at most 2048 characters (empty, or from the root, `~` only as `~0` or `~1`)
/// and a plain value.
fn is_event_filter(value: &Value) -> bool {
    let Some(pointer) = value.get("pointer").and_then(Value::as_str) else { return false };
    let bytes = pointer.as_bytes();
    let pointer_ok = pointer.encode_utf16().count() <= 2048
        && (pointer.is_empty()
            || (pointer.starts_with('/')
                && !bytes.iter().enumerate().any(|(at, byte)| *byte == b'~' && !matches!(bytes.get(at + 1), Some(b'0' | b'1')))));
    pointer_ok && matches!(value.get("value"), Some(Value::Null | Value::String(_) | Value::Bool(_) | Value::Number(_)))
}

fn known(choices: &[&str], value: &Value) -> Option<Value> {
    choices.iter().find(|choice| value.as_str() == Some(**choice)).map(|choice| json!(choice))
}

/// `decodeWebhookRoutine(value)`.
fn decode_webhook_routine(value: &Value) -> Option<Map<String, Value>> {
    if !value.is_object() {
        return None;
    }
    let text = |name: &str| value[name].is_string();
    let filters = value["filters"].as_array()?;
    if !(text("key") && text("name") && text("instruction") && value["active"].is_boolean() && text("timezone"))
        || !(value["eventType"].is_null() || value["eventType"].is_string())
        || !filters.iter().all(is_event_filter)
    {
        return None;
    }
    let mut out = Map::new();
    for name in ["key", "name", "instruction", "active", "timezone"] {
        out.insert(name.into(), value[name].clone());
    }
    out.insert("trigger".into(), json!({ "kind": "webhook", "eventType": value["eventType"], "filters": value["filters"] }));
    for (name, choices) in [("limitPolicy", &LIMIT_POLICIES[..]), ("missedPolicy", &MISSED_POLICIES[..]), ("runIn", &RUN_PLACES[..])] {
        if let Some(choice) = known(choices, &value[name]) {
            out.insert(name.into(), choice);
        }
    }
    Some(out)
}

/// `importWebhookRoutines(owner, values, ownerName, routineIds, warnings, fallbackTimezone, routinesOff)`.
#[allow(clippy::too_many_arguments)]
pub async fn import_webhook_routines(
    port: Option<&dyn WebhookRoutinesPort>,
    owner: Value,
    values: &[Value],
    owner_name: &str,
    routine_ids: &mut Map<String, Value>,
    warnings: &mut Vec<String>,
    fallback_timezone: &str,
    routines_off: bool,
) {
    let Some(port) = port else { return };
    for value in values {
        let Some(routine) = decode_webhook_routine(value) else { continue };
        let zone = routine["timezone"].as_str().unwrap_or_default();
        let name = routine["name"].as_str().unwrap_or_default();
        let mut input = Map::new();
        input.insert("owner".into(), owner.clone());
        input.insert("name".into(), routine["name"].clone());
        input.insert("instruction".into(), routine["instruction"].clone());
        input.insert("active".into(), json!(routine["active"] == Value::Bool(true) && !routines_off));
        input.insert("timezone".into(), json!(if codebot_catalog::agents::valid_timezone(zone) { zone } else { fallback_timezone }));
        input.insert("trigger".into(), routine["trigger"].clone());
        for policy in ["limitPolicy", "missedPolicy"] {
            if let Some(choice) = routine.get(policy) {
                input.insert(policy.into(), choice.clone());
            }
        }
        if owner["kind"] == "agent" {
            if let Some(place) = routine.get("runIn") {
                input.insert("runIn".into(), place.clone());
            }
        }
        match port.save(Value::Object(input)).await {
            Err(error) => warnings.push(source_text(
                "error.import.routineSkipped",
                &[("name", owner_name), ("routine", name), ("reason", &error_text(&ChannelError::plain(error.message)))],
            )),
            Ok(saved) => {
                let key = routine["key"].as_str().unwrap_or_default().to_owned();
                routine_ids.insert(key, saved["routine"]["id"].clone());
                warnings.push(source_text("error.import.transferRoutineWebhook", &[("name", owner_name), ("routine", name)]));
            }
        }
    }
}
