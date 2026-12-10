//! The payload checks of the routine channels (`parseCreateRoutine` ... `parseListChannelRoutineRuns` and
//! `parseRoutineCalendar` of `src/main/ipc/agent-inputs.ts`), with the same error texts and the same order of checks.
//! The parsed inputs are the JSON objects the TypeScript parsers return (the same keys, in the same order).
use super::inputs::{Checked, IDENTIFIER, object, require_string};
use codebot_workflows::schedule::{Schedule, parse_js_date, to_iso};
use serde_json::{Map, Value, json};

/// `INPUT_LIMITS.routineName`.
pub const ROUTINE_NAME: usize = 80;
/// `INPUT_LIMITS.routineInstruction`.
pub const ROUTINE_INSTRUCTION: usize = 100_000;
/// `INPUT_LIMITS.routineRunsPage`.
pub const ROUTINE_RUNS_PAGE: i64 = 100;
/// `INPUT_LIMITS.routineCalendarDays`.
pub const ROUTINE_CALENDAR_DAYS: i64 = 44;
/// The `maxLength` of `timezone`.
const TIMEZONE: usize = 128;
/// `ROUTINE_LIMIT_POLICIES`.
const LIMIT_POLICIES: &[&str] = &["wait", "skip"];
/// `ROUTINE_MISSED_POLICIES`.
const MISSED_POLICIES: &[&str] = &["skip", "run-once"];
/// `ROUTINE_RUN_PLACES`.
const RUN_PLACES: &[&str] = &["chat", "thread"];
const DAY_MS: i64 = 86_400_000;

/// The owner of a routine: an agent (`agentId`) or a channel (`channelId`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Agent,
    Channel,
}

impl Owner {
    pub fn field(self) -> &'static str {
        match self {
            Owner::Agent => "agentId",
            Owner::Channel => "channelId",
        }
    }
}

fn text(record: &Map<String, Value>, field: &str, max: usize) -> Checked<Value> {
    require_string(record.get(field), field, max).map(Value::String)
}

/// `parseRoutineSchedule`: `isRoutineSchedule`, then `structuredClone` (every key is kept).
fn schedule(value: Option<&Value>) -> Checked<Value> {
    match value {
        Some(value) if Schedule::from_value(value).is_some() => Ok(value.clone()),
        _ => Err("Invalid routine schedule.".into()),
    }
}

/// `optionalLimitPolicy`, `optionalMissedPolicy`, `optionalRunPlace`: absent is fine; else one of `allowed`.
fn optional_choice(
    parsed: &mut Map<String, Value>,
    record: &Map<String, Value>,
    field: &str,
    allowed: &[&str],
    message: &str,
) -> Checked<()> {
    let Some(value) = record.get(field) else { return Ok(()) };
    match value.as_str() {
        Some(choice) if allowed.contains(&choice) => {
            parsed.insert(field.into(), value.clone());
            Ok(())
        }
        _ => Err(message.into()),
    }
}

fn boolean(value: Option<&Value>) -> Checked<Value> {
    match value {
        Some(Value::Bool(flag)) => Ok(Value::Bool(*flag)),
        _ => Err("active must be a boolean.".into()),
    }
}

/// `parseCreateRoutine` / `parseCreateChannelRoutine` (a channel routine has no `runIn`).
pub fn create(value: &Value, owner: Owner) -> Checked<Value> {
    let record = object(value).ok_or_else(|| "Invalid routine creation request.".to_owned())?;
    let active = boolean(record.get("active"))?;
    let mut parsed = Map::new();
    parsed.insert(owner.field().into(), text(record, owner.field(), IDENTIFIER)?);
    parsed.insert("name".into(), text(record, "name", ROUTINE_NAME)?);
    parsed.insert("instruction".into(), text(record, "instruction", ROUTINE_INSTRUCTION)?);
    parsed.insert("active".into(), active);
    parsed.insert("timezone".into(), text(record, "timezone", TIMEZONE)?);
    parsed.insert("schedule".into(), schedule(record.get("schedule"))?);
    policies(&mut parsed, record, owner)?;
    Ok(Value::Object(parsed))
}

fn policies(parsed: &mut Map<String, Value>, record: &Map<String, Value>, owner: Owner) -> Checked<()> {
    optional_choice(parsed, record, "limitPolicy", LIMIT_POLICIES, "Invalid routine limit policy.")?;
    optional_choice(parsed, record, "missedPolicy", MISSED_POLICIES, "Invalid routine missed-run policy.")?;
    if owner == Owner::Agent {
        optional_choice(parsed, record, "runIn", RUN_PLACES, "Invalid routine run place.")?;
    }
    Ok(())
}

/// `parseUpdateRoutine` / `parseUpdateChannelRoutine`: at least one change.
pub fn update(value: &Value, owner: Owner) -> Checked<Value> {
    let record = object(value).ok_or_else(|| "Invalid routine update request.".to_owned())?;
    let mut parsed = Map::new();
    parsed.insert(owner.field().into(), text(record, owner.field(), IDENTIFIER)?);
    parsed.insert("routineId".into(), text(record, "routineId", IDENTIFIER)?);
    if record.contains_key("name") {
        parsed.insert("name".into(), text(record, "name", ROUTINE_NAME)?);
    }
    if record.contains_key("instruction") {
        parsed.insert("instruction".into(), text(record, "instruction", ROUTINE_INSTRUCTION)?);
    }
    if record.contains_key("active") {
        parsed.insert("active".into(), boolean(record.get("active"))?);
    }
    if record.contains_key("schedule") {
        parsed.insert("schedule".into(), schedule(record.get("schedule"))?);
    }
    policies(&mut parsed, record, owner)?;
    if parsed.len() == 2 {
        return Err("A routine update is required.".into());
    }
    Ok(Value::Object(parsed))
}

/// `parseDeleteRoutine` / `parseDeleteChannelRoutine` (also `parseTestRoutine` / `parseTestChannelRoutine`).
pub fn reference(value: &Value, owner: Owner) -> Checked<Value> {
    let record = object(value).ok_or_else(|| "Invalid routine deletion request.".to_owned())?;
    Ok(json!({
        owner.field(): text(record, owner.field(), IDENTIFIER)?,
        "routineId": text(record, "routineId", IDENTIFIER)?,
    }))
}

/// `parseListRoutineRuns` / `parseListChannelRoutineRuns`: the reference and a `limit` of 1 to 100 (50 when absent).
pub fn list_runs(value: &Value, owner: Owner) -> Checked<Value> {
    let mut parsed = reference(value, owner)?;
    let record = object(value).ok_or_else(|| "Invalid routine history request.".to_owned())?;
    let limit = match record.get("limit") {
        None | Some(Value::Null) => 50,
        Some(limit) => limit
            .as_f64()
            .filter(|limit| limit.fract() == 0.0 && (1.0..=ROUTINE_RUNS_PAGE as f64).contains(limit))
            .map(|limit| limit as i64)
            .ok_or_else(|| "Invalid routine history limit.".to_owned())?,
    };
    parsed["limit"] = json!(limit);
    Ok(parsed)
}

/// `parseRoutineCalendar`: `new Date(from)` and `new Date(to)` (in this computer's zone, like the main process), at
/// most 44 days apart; the result is the two times in milliseconds.
pub fn calendar(value: &Value) -> Checked<(i64, i64)> {
    let invalid = || "Invalid routine calendar range.".to_owned();
    let record = object(value).ok_or_else(|| "Invalid routine calendar request.".to_owned())?;
    let from = parse_js_date(&require_string(record.get("from"), "from", IDENTIFIER)?);
    let to = parse_js_date(&require_string(record.get("to"), "to", IDENTIFIER)?);
    let (Some(from), Some(to)) = (from, to) else { return Err(invalid()) };
    let length = to - from;
    if length <= 0 || length > ROUTINE_CALENDAR_DAYS * DAY_MS {
        return Err(invalid());
    }
    Ok((from, to))
}

/// The parsed calendar range as TypeScript returns it (`{ from: from.toISOString(), to: to.toISOString() }`).
pub fn calendar_input(range: (i64, i64)) -> Value {
    json!({ "from": to_iso(range.0), "to": to_iso(range.1) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn daily() -> Value {
        json!({ "kind": "daily", "time": "09:00" })
    }

    #[test]
    fn a_new_routine_is_checked_in_the_typescript_order() {
        let ok = json!({"agentId": "a", "name": "n", "instruction": "i", "active": true, "timezone": "UTC", "schedule": daily(), "runIn": "thread"});
        let parsed = create(&ok, Owner::Agent).expect("valid");
        assert_eq!(parsed["runIn"], "thread");
        assert_eq!(parsed["schedule"], daily());
        assert!(create(&ok, Owner::Channel).is_err(), "a channel routine needs channelId");
        for (payload, message) in [
            (json!([]), "Invalid routine creation request."),
            (json!({"agentId": "a"}), "active must be a boolean."),
            (json!({"active": true}), "agentId is required."),
            (json!({"agentId": "a", "active": true, "name": "x".repeat(81)}), "name is too long."),
            (json!({"agentId": "a", "active": true, "name": "n", "instruction": "i", "timezone": "UTC", "schedule": {}}), "Invalid routine schedule."),
            (
                json!({"agentId": "a", "active": true, "name": "n", "instruction": "i", "timezone": "UTC", "schedule": daily(), "limitPolicy": null}),
                "Invalid routine limit policy.",
            ),
            (
                json!({"agentId": "a", "active": true, "name": "n", "instruction": "i", "timezone": "UTC", "schedule": daily(), "missedPolicy": "x"}),
                "Invalid routine missed-run policy.",
            ),
            (
                json!({"agentId": "a", "active": true, "name": "n", "instruction": "i", "timezone": "UTC", "schedule": daily(), "runIn": "x"}),
                "Invalid routine run place.",
            ),
        ] {
            assert_eq!(create(&payload, Owner::Agent).err().as_deref(), Some(message), "{payload}");
        }
        let channel = json!({"channelId": "c", "name": "n", "instruction": "i", "active": false, "timezone": "UTC", "schedule": daily(), "runIn": "x"});
        assert!(create(&channel, Owner::Channel).expect("runIn is not read").get("runIn").is_none());
    }

    #[test]
    fn an_update_needs_a_change() {
        assert_eq!(update(&json!({"agentId": "a", "routineId": "r"}), Owner::Agent).err().as_deref(), Some("A routine update is required."));
        assert_eq!(update(&json!({"agentId": "a", "routineId": "r", "active": 1}), Owner::Agent).err().as_deref(), Some("active must be a boolean."));
        let parsed = update(&json!({"agentId": "a", "routineId": "r", "missedPolicy": "run-once"}), Owner::Agent).expect("valid");
        assert_eq!(parsed, json!({"agentId": "a", "routineId": "r", "missedPolicy": "run-once"}));
    }

    #[test]
    fn run_lists_have_a_limit() {
        assert_eq!(list_runs(&json!({"agentId": "a", "routineId": "r"}), Owner::Agent).expect("valid")["limit"], 50);
        assert_eq!(list_runs(&json!({"agentId": "a", "routineId": "r", "limit": 7.0}), Owner::Agent).expect("valid")["limit"], 7);
        for limit in [json!(0), json!(101), json!(1.5), json!("5")] {
            let payload = json!({"agentId": "a", "routineId": "r", "limit": limit});
            assert_eq!(list_runs(&payload, Owner::Agent).err().as_deref(), Some("Invalid routine history limit."));
        }
        assert_eq!(list_runs(&json!(null), Owner::Channel).err().as_deref(), Some("Invalid routine deletion request."));
    }

    #[test]
    fn a_calendar_range_is_at_most_44_days() {
        let range = calendar(&json!({"from": "2026-12-01T00:00:00.000Z", "to": "2026-12-08T00:00:00Z"})).expect("valid");
        assert_eq!(calendar_input(range), json!({"from": "2026-12-01T00:00:00.000Z", "to": "2026-12-08T00:00:00.000Z"}));
        for (payload, message) in [
            (json!({"from": "2026-12-08T00:00:00Z", "to": "2026-12-01T00:00:00Z"}), "Invalid routine calendar range."),
            (json!({"from": "2026-01-01T00:00:00Z", "to": "2026-03-01T00:00:00Z"}), "Invalid routine calendar range."),
            (json!({"from": "nonsense", "to": "2026-03-01T00:00:00Z"}), "Invalid routine calendar range."),
            (json!({"to": "2026-03-01T00:00:00Z"}), "from is required."),
            (json!("x"), "Invalid routine calendar request."),
        ] {
            assert_eq!(calendar(&payload).err().as_deref(), Some(message), "{payload}");
        }
    }
}
