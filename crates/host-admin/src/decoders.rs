//! The response decoders of the remote branches (packages/contracts and the team protocol files): each takes the JSON
//! body of the host and gives the value that the TypeScript decoder gives (a new object with its own key order), or
//! the decoder's text. The remote layer turns a refused body into `error.remote.unsafeData`.
use serde_json::{Map, Value, json};

use crate::settings::{
    ADVANCED_FEATURE_IDS, RESPONSE_STYLES, UPDATE_RESTART_MODES, claude_compact_window_tokens,
    decode_machine_alert_settings, is_automatic_turn_limit, is_host_agent_task_limit, is_host_turn_limit,
    normalize_advanced_features,
};
use crate::values::{boolean, js_length, normalized, number, one_of, record, safe_integer, string};

pub type Decoder = fn(&Value) -> Result<Value, String>;

fn get<'a>(fields: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    fields.get(name)
}

fn object<'a>(value: &'a Value, message: &str) -> Result<&'a Map<String, Value>, String> {
    record(value).ok_or_else(|| message.to_owned())
}

/// `acceptEmpty`: any body; the answer is `undefined`.
pub fn accept_empty(_: &Value) -> Result<Value, String> {
    Ok(Value::Null)
}

const UPDATE_PHASES: [&str; 9] =
    ["idle", "checking", "available", "downloading", "ready", "installing", "up-to-date", "error", "unsupported"];
const UPDATE_FAILURE_CODES: [&str; 3] = ["check_failed", "download_failed", "install_failed"];
const REMOTE_UPDATES_STATES: [&str; 3] = ["allowed", "disabled", "managed"];
const HOST_RELEASE_PHASES: [&str; 6] = ["idle", "checking", "available", "up-to-date", "error", "unavailable"];

/// `decodeScheduledUpdateRestart`.
fn decode_scheduled_update_restart(value: &Value) -> Result<Value, String> {
    let message = "Invalid scheduled restart.";
    let fields = object(value, message)?;
    let requested_by = match get(fields, "requestedBy") {
        Some(Value::Null) => Value::Null,
        Some(Value::String(text)) => Value::String(text.clone()),
        _ => return Err(message.into()),
    };
    let mode = get(fields, "mode").and_then(|v| one_of(&UPDATE_RESTART_MODES, v)).ok_or(message)?;
    let waiting: Vec<Value> = match get(fields, "waitingFor") {
        Some(Value::Array(items)) if items.iter().all(Value::is_string) => items.clone(),
        _ => return Err(message.into()),
    };
    Ok(json!({ "requestedBy": requested_by, "mode": mode, "waitingFor": waiting }))
}

fn nullable(fields: &Map<String, Value>, name: &str, valid: impl Fn(&Value) -> bool) -> Option<Value> {
    match get(fields, name) {
        Some(Value::Null) => Some(Value::Null),
        Some(value) if valid(value) => Some(normalized(value)),
        _ => None,
    }
}

/// `decodeHostUpdateStatus`.
pub fn host_update_status(value: &Value) -> Result<Value, String> {
    let message = "Invalid host update status.";
    let fields = object(value, message)?;
    let phase = get(fields, "phase").and_then(|v| one_of(&UPDATE_PHASES, v)).ok_or(message)?;
    let current = get(fields, "currentVersion").and_then(string).ok_or(message)?;
    let available = nullable(fields, "availableVersion", Value::is_string).ok_or(message)?;
    let progress = nullable(fields, "progress", |v| number(v).is_some()).ok_or(message)?;
    let error_code = nullable(fields, "errorCode", |v| one_of(&UPDATE_FAILURE_CODES, v).is_some()).ok_or(message)?;
    let remote = get(fields, "remoteUpdates").and_then(|v| one_of(&REMOTE_UPDATES_STATES, v)).ok_or(message)?;
    let auto_download = get(fields, "autoDownload").and_then(boolean).ok_or(message)?;
    let auto_install = get(fields, "autoInstall").and_then(boolean).ok_or(message)?;
    let restart = match get(fields, "restart") {
        Some(Value::Null) => Value::Null,
        Some(restart) => decode_scheduled_update_restart(restart)?,
        None => decode_scheduled_update_restart(&Value::Null)?,
    };
    Ok(json!({
        "phase": phase,
        "currentVersion": current,
        "availableVersion": available,
        "progress": progress,
        "errorCode": error_code,
        "remoteUpdates": remote,
        "autoDownload": auto_download,
        "autoInstall": auto_install,
        "restart": restart,
    }))
}

/// `decodeHostReleaseStatus` (`decodeHostReleaseStatusFromHost`).
pub fn host_release_status(value: &Value) -> Result<Value, String> {
    const METHODS: [&str; 7] = ["self-update", "host-manager", "hosted", "system", "container", "manual", "unavailable"];
    let message = "Invalid host release status.";
    let fields = object(value, message)?;
    let current = get(fields, "currentVersion").and_then(string).filter(|v| js_length(v) <= 64).ok_or(message)?;
    let latest = match get(fields, "latestVersion") {
        Some(Value::Null) => Value::Null,
        Some(Value::String(text)) if js_length(text) <= 64 => Value::String(text.clone()),
        _ => return Err(message.into()),
    };
    let phase = get(fields, "phase").and_then(|v| one_of(&HOST_RELEASE_PHASES, v)).ok_or(message)?;
    let method = get(fields, "method").and_then(|v| one_of(&METHODS, v)).ok_or(message)?;
    Ok(json!({ "currentVersion": current, "latestVersion": latest, "phase": phase, "method": method }))
}

/// `decodeHostTimezoneSettings`.
pub fn host_timezone_settings(value: &Value) -> Result<Value, String> {
    let message = "Invalid server timezone.";
    let fields = object(value, message)?;
    let timezone = nullable(fields, "timezone", Value::is_string).ok_or(message)?;
    let system = get(fields, "systemTimezone").and_then(string).ok_or(message)?;
    Ok(json!({ "timezone": timezone, "systemTimezone": system }))
}

fn nullable_limit(fields: &Map<String, Value>, name: &str, valid: fn(&Value) -> Option<Value>) -> Option<Value> {
    match get(fields, name) {
        Some(Value::Null) => Some(Value::Null),
        Some(value) => valid(value),
        None => None,
    }
}

/// `decodeHostTurnLimits`.
pub fn host_turn_limits(value: &Value) -> Result<Value, String> {
    let message = "Invalid turn limit.";
    let fields = object(value, message)?;
    let default = get(fields, "defaultAgentTaskLimit").and_then(is_host_agent_task_limit).ok_or(message)?;
    Ok(json!({
        "turnLimit": nullable_limit(fields, "turnLimit", is_host_turn_limit).ok_or(message)?,
        "automaticTurnLimit": nullable_limit(fields, "automaticTurnLimit", is_automatic_turn_limit).ok_or(message)?,
        "agentTaskLimit": nullable_limit(fields, "agentTaskLimit", is_host_agent_task_limit).ok_or(message)?,
        "defaultAgentTaskLimit": default,
    }))
}

/// `decodeHostPersonality`.
pub fn host_personality(value: &Value) -> Result<Value, String> {
    let message = "Invalid server personality.";
    let style = object(value, message)?.get("responseStyle").and_then(|v| one_of(&RESPONSE_STYLES, v)).ok_or(message)?;
    Ok(json!({ "responseStyle": style }))
}

fn counts(fields: &Map<String, Value>, value: &str, valid: fn(i64) -> bool, message: &str) -> Result<Value, String> {
    let count = |item: &Value| safe_integer(item).filter(|n| valid(*n));
    let current = get(fields, value).and_then(count).ok_or(message)?;
    let choices: Vec<i64> = match get(fields, "choices") {
        Some(Value::Array(items)) => items.iter().map(count).collect::<Option<_>>().ok_or(message)?,
        _ => return Err(message.into()),
    };
    let mut answer = Map::new();
    answer.insert(value.into(), Value::from(current));
    answer.insert("choices".into(), json!(choices));
    Ok(Value::Object(answer))
}

/// `decodeHostAgentMemoryLimit`.
pub fn host_agent_memory_limit(value: &Value) -> Result<Value, String> {
    let message = "Invalid agent memory limit.";
    counts(object(value, message)?, "limit", |n| n > 0, message)
}

/// `decodeHostMemoryReview`.
pub fn host_memory_review(value: &Value) -> Result<Value, String> {
    let message = "Invalid memory review setting.";
    counts(object(value, message)?, "interval", |n| n >= 0, message)
}

/// `decodeHostSkillLearning`.
pub fn host_skill_learning(value: &Value) -> Result<Value, String> {
    let message = "Invalid skill learning setting.";
    let fields = object(value, message)?;
    let mode = get(fields, "mode").and_then(string).ok_or(message)?;
    let choices = match get(fields, "choices") {
        Some(Value::Array(items)) if items.iter().all(Value::is_string) => items.clone(),
        _ => return Err(message.into()),
    };
    Ok(json!({ "mode": mode, "choices": choices }))
}

fn enabled(value: &Value, message: &str) -> Result<Value, String> {
    let on = object(value, message)?.get("enabled").and_then(boolean).ok_or(message)?;
    Ok(json!({ "enabled": on }))
}

/// `decodeHostBrowsingMemory`.
pub fn host_browsing_memory(value: &Value) -> Result<Value, String> {
    enabled(value, "Invalid browsing memory setting.")
}

/// `decodeMachineAlertSettings`.
pub fn machine_alert_settings(value: &Value) -> Result<Value, String> {
    decode_machine_alert_settings(value)
}

/// `decodePromptCacheTtlSetting`.
pub fn prompt_cache_ttl_setting(value: &Value) -> Result<Value, String> {
    let message = "Invalid prompt cache time.";
    let ttl =
        object(value, message)?.get("ttl").and_then(|v| one_of(&crate::settings::PROMPT_CACHE_TTLS, v)).ok_or(message)?;
    Ok(json!({ "ttl": ttl }))
}

/// `decodeClaudeUserSetupResponse`.
pub fn claude_user_setup(value: &Value) -> Result<Value, String> {
    enabled(value, "Invalid Claude setup setting.")
}

/// `decodeClaudeChromeSetting`.
pub fn claude_chrome(value: &Value) -> Result<Value, String> {
    enabled(value, "Invalid Claude in Chrome setting.")
}

/// `decodeHostBrowserSwitch`.
pub fn host_browser_switch(value: &Value) -> Result<Value, String> {
    enabled(value, "Invalid browser switch.")
}

/// `decodeHostBrowserTabLimit`.
pub fn host_browser_tab_limit(value: &Value) -> Result<Value, String> {
    let message = "Invalid browser tab limit.";
    let limit = object(value, message)?.get("limit").and_then(crate::settings::browser_agent_tab_limit).ok_or(message)?;
    Ok(json!({ "limit": limit }))
}

/// `decodeAdvancedFeatureSettings`.
pub fn advanced_feature_settings(value: &Value) -> Result<Value, String> {
    let message = "Invalid advanced features.";
    let fields = object(value, message)?;
    if ADVANCED_FEATURE_IDS.iter().any(|id| fields.get(*id).and_then(boolean).is_none()) {
        return Err(message.into());
    }
    Ok(Value::Object(normalize_advanced_features(value)))
}

/// `decodeCacheExpiryCompactionResponse`.
pub fn cache_expiry_compaction(value: &Value) -> Result<Value, String> {
    enabled(value, "Invalid cache expiry compaction setting.")
}

/// `decodeProjectScaffoldSetting` of a Team API answer.
pub fn project_scaffold(value: &Value) -> Result<Value, String> {
    codebot_workflows::scaffold::ScaffoldSetting::decode(value).map(|setting| setting.to_value())
}

/// `decodeClaudeCompactWindowResponse`: null or a safe integer from 100,000 to 1,000,000.
pub fn claude_compact_window(value: &Value) -> Result<Value, String> {
    let message = "Invalid Claude compaction size.";
    let fields = object(value, message)?;
    let tokens = fields.get("tokens").and_then(claude_compact_window_tokens).ok_or(message)?;
    Ok(json!({ "tokens": tokens }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoders_copy_the_known_fields_in_their_order() {
        let status = json!({
            "restart": null, "autoInstall": true, "autoDownload": false, "remoteUpdates": "managed",
            "errorCode": null, "progress": 0.5, "availableVersion": "2.0.0", "currentVersion": "1.0.0",
            "phase": "downloading", "extra": 1,
        });
        assert_eq!(
            host_update_status(&status).unwrap().to_string(),
            r#"{"phase":"downloading","currentVersion":"1.0.0","availableVersion":"2.0.0","progress":0.5,"errorCode":null,"remoteUpdates":"managed","autoDownload":false,"autoInstall":true,"restart":null}"#
        );
        let mut missing = status.clone();
        missing.as_object_mut().unwrap().remove("restart");
        assert_eq!(host_update_status(&missing).unwrap_err(), "Invalid scheduled restart.");
        assert_eq!(
            host_turn_limits(&json!({ "defaultAgentTaskLimit": 4, "turnLimit": "unlimited", "automaticTurnLimit": null, "agentTaskLimit": 8.0 })).unwrap().to_string(),
            r#"{"turnLimit":"unlimited","automaticTurnLimit":null,"agentTaskLimit":8,"defaultAgentTaskLimit":4}"#
        );
        assert!(host_turn_limits(&json!({ "defaultAgentTaskLimit": 4, "turnLimit": null, "automaticTurnLimit": null })).is_err());
        assert_eq!(host_memory_review(&json!({ "interval": 10, "choices": [0, 10] })).unwrap(), json!({ "interval": 10, "choices": [0, 10] }));
        assert!(host_agent_memory_limit(&json!({ "limit": 0, "choices": [] })).is_err());
        assert!(advanced_feature_settings(&json!({ "routines": true })).is_err());
    }
}
