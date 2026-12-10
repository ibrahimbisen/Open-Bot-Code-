//! The leftover limits contract (`packages/contracts/src/ipc-leftover-limits.ts`): the payload decoders of the channels
//! and `decodeLeftoverOverview` for the answer of a remote server.
use serde_json::{Map, Value, json};

use super::model::is_agent_provider;
use super::store::{is_job, is_provider_account_id, is_settings, is_started_job, limits};
use crate::error::ChannelError;
use crate::js::{
    IDENTIFIER_LIMIT, MAX_SAFE_INTEGER, integer_in_range, is_bounded_string, is_identifier, is_null, js_trim, number,
    number_value,
};

/// `PROVIDER_ACCOUNT_LABEL_MAX_LENGTH`.
const ACCOUNT_LABEL_LIMIT: usize = 60;

fn invalid(message: &str) -> ChannelError {
    ChannelError::plain(message)
}

fn pick(value: &Value, keys: &[&str]) -> Value {
    let mut picked = Map::new();
    for key in keys {
        picked.insert((*key).to_owned(), value.get(*key).cloned().unwrap_or(Value::Null));
    }
    Value::Object(picked)
}

fn numbers(mut value: Value, keys: &[&str]) -> Value {
    for key in keys {
        if let Some(n) = value.get(*key).and_then(Value::as_f64) {
            value[*key] = number_value(n);
        }
    }
    value
}

/// `parseLeftoverSettings(value)`.
pub fn parse_settings(value: Option<&Value>) -> Result<Value, ChannelError> {
    match value.filter(|settings| is_settings(settings)) {
        Some(settings) => Ok(settings_of(settings)),
        None => Err(invalid("Invalid leftover settings.")),
    }
}

fn settings_of(settings: &Value) -> Value {
    numbers(
        pick(settings, &["hidden", "minLeftPercent", "resetWithinHours", "jobMode", "floorPercent"]),
        &["minLeftPercent", "resetWithinHours", "floorPercent"],
    )
}

/// `parseAddLeftoverJob(value)`: `{ prompt: prompt.trim(), agentId }`.
pub fn parse_add_job(value: Option<&Value>) -> Result<(String, String), ChannelError> {
    let input = value.filter(|input| input.is_object());
    let prompt = input.and_then(|input| input.get("prompt"));
    let agent_id = input.and_then(|input| input.get("agentId"));
    let valid = input.is_some()
        && is_bounded_string(prompt, limits::PROMPT)
        && prompt.and_then(Value::as_str).is_some_and(|text| !js_trim(text).is_empty())
        && is_identifier(agent_id);
    match (valid, prompt.and_then(Value::as_str), agent_id.and_then(Value::as_str)) {
        (true, Some(prompt), Some(agent_id)) => Ok((js_trim(prompt).to_owned(), agent_id.to_owned())),
        _ => Err(invalid("Invalid leftover job.")),
    }
}

/// `parseLeftoverJobInput(value)`: the job id.
pub fn parse_job_input(value: Option<&Value>) -> Result<String, ChannelError> {
    value
        .filter(|input| input.is_object())
        .and_then(|input| input.get("jobId"))
        .filter(|id| is_identifier(Some(id)))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| invalid("Invalid leftover job."))
}

fn is_seconds(value: Option<&Value>) -> bool {
    number(value).is_some_and(|n| n.is_finite() && n >= 0.0)
}

fn is_window(value: Option<&Value>) -> bool {
    let Some(window) = value.filter(|window| window.is_object()) else { return false };
    number(window.get("leftPercent")).is_some_and(|left| (0.0..=100.0).contains(&left))
        && (is_null(window.get("resetsAt")) || is_seconds(window.get("resetsAt")))
        && (is_null(window.get("windowMinutes")) || integer_in_range(window.get("windowMinutes"), 0.0, MAX_SAFE_INTEGER))
}

fn nullable_window(value: Option<&Value>) -> bool {
    is_null(value) || is_window(value)
}

fn is_account(value: &Value) -> bool {
    value.is_object()
        && is_agent_provider(value.get("provider"))
        && is_provider_account_id(value.get("accountId"))
        && (is_null(value.get("label")) || is_bounded_string(value.get("label"), ACCOUNT_LABEL_LIMIT))
        && nullable_window(value.get("fiveHour"))
        && nullable_window(value.get("weekly"))
        && value.get("matchesRule").is_some_and(Value::is_boolean)
}

fn is_person(value: &Value) -> bool {
    value.is_object()
        && is_bounded_string(value.get("personId"), IDENTIFIER_LIMIT)
        && is_bounded_string(value.get("name"), limits::NAME)
        && value.get("self").is_some_and(Value::is_boolean)
        && value.get("hidden").is_some_and(Value::is_boolean)
        && value
            .get("accounts")
            .and_then(Value::as_array)
            .is_some_and(|accounts| accounts.len() <= limits::ACCOUNTS && accounts.iter().all(is_account))
}

fn list_of(value: &Value, key: &str, limit: usize, check: fn(&Value) -> bool) -> bool {
    value.get(key).and_then(Value::as_array).is_some_and(|items| items.len() <= limit && items.iter().all(check))
}

fn window_of(window: &Value) -> Value {
    if window.is_null() { Value::Null } else { pick(window, &["leftPercent", "resetsAt", "windowMinutes"]) }
}

/// `decodeLeftoverOverview(value)`: the overview with only its known fields, or the decoder's text.
pub fn decode_overview(value: &Value) -> Result<Value, String> {
    let valid = value.is_object()
        && list_of(value, "people", limits::PEOPLE, is_person)
        && value.get("settings").is_some_and(is_settings)
        && list_of(value, "jobs", limits::JOBS, is_job)
        && list_of(value, "started", limits::RECENT, is_started_job);
    if !valid {
        return Err("Invalid leftover limits.".to_owned());
    }
    let items = |key: &str| value.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let people: Vec<Value> = items("people")
        .iter()
        .map(|person| {
            let accounts: Vec<Value> = person["accounts"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|account| {
                    json!({
                        "provider": account["provider"],
                        "accountId": account["accountId"],
                        "label": account["label"],
                        "fiveHour": window_of(&account["fiveHour"]),
                        "weekly": window_of(&account["weekly"]),
                        "matchesRule": account["matchesRule"],
                    })
                })
                .collect();
            json!({
                "personId": person["personId"],
                "name": person["name"],
                "self": person["self"],
                "hidden": person["hidden"],
                "accounts": accounts,
            })
        })
        .collect();
    let jobs: Vec<Value> =
        items("jobs").iter().map(|job| pick(job, &["id", "prompt", "agentId", "state", "createdAt"])).collect();
    let started: Vec<Value> = items("started")
        .iter()
        .map(|job| pick(job, &["id", "prompt", "agentId", "provider", "accountId", "taskId", "startedAt"]))
        .collect();
    Ok(json!({ "people": people, "settings": settings_of(&value["settings"]), "jobs": jobs, "started": started }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_decode_as_the_contract_decodes_them() {
        let settings = json!({ "hidden": true, "minLeftPercent": 10.0, "resetWithinHours": 168, "jobMode": "auto",
            "floorPercent": 0, "extra": 1 });
        assert_eq!(
            parse_settings(Some(&settings)).unwrap(),
            json!({ "hidden": true, "minLeftPercent": 10, "resetWithinHours": 168, "jobMode": "auto", "floorPercent": 0 })
        );
        for bad in [json!(null), json!({ "hidden": 1 }), json!({ "hidden": false, "minLeftPercent": 0,
            "resetWithinHours": 1, "jobMode": "ask", "floorPercent": 0 })] {
            assert_eq!(parse_settings(Some(&bad)).unwrap_err().message, "Invalid leftover settings.");
        }
        assert_eq!(parse_settings(None).unwrap_err().message, "Invalid leftover settings.");
        assert_eq!(
            parse_add_job(Some(&json!({ "prompt": "  run it \n", "agentId": "a1" }))).unwrap(),
            ("run it".to_owned(), "a1".to_owned())
        );
        for bad in [json!({ "prompt": "  ", "agentId": "a1" }), json!({ "prompt": "x", "agentId": "" }), json!([])] {
            assert_eq!(parse_add_job(Some(&bad)).unwrap_err().message, "Invalid leftover job.");
        }
        assert_eq!(parse_job_input(Some(&json!({ "jobId": "j" }))).unwrap(), "j");
        assert_eq!(parse_job_input(Some(&json!({ "jobId": 3 }))).unwrap_err().message, "Invalid leftover job.");
    }

    #[test]
    fn a_remote_overview_keeps_only_known_fields() {
        let window = json!({ "leftPercent": 40, "resetsAt": null, "windowMinutes": 300, "x": 1 });
        let overview = json!({
            "people": [{ "personId": "", "name": "A", "self": true, "hidden": false, "x": 1, "accounts": [
                { "provider": "codex", "accountId": "default", "label": null, "fiveHour": window, "weekly": null,
                  "matchesRule": false, "x": 2 }] }],
            "settings": { "hidden": false, "minLeftPercent": 50, "resetWithinHours": 36, "jobMode": "ask",
                "floorPercent": 20 },
            "jobs": [], "started": [], "extra": true,
        });
        let decoded = decode_overview(&overview).unwrap();
        assert_eq!(decoded["people"][0]["accounts"][0]["fiveHour"], json!({ "leftPercent": 40, "resetsAt": null,
            "windowMinutes": 300 }));
        assert!(decoded.get("extra").is_none());
        assert!(decoded["people"][0].get("x").is_none());
        let mut missing = overview.clone();
        missing["people"][0]["accounts"][0].as_object_mut().unwrap().remove("weekly");
        assert_eq!(decode_overview(&missing).unwrap_err(), "Invalid leftover limits.");
    }
}
