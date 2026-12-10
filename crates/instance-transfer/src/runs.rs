//! The routine runs in a transfer file (`src/main/instance-transfer-runs.ts`): `transferRuns` for the export and
//! `decodeRuns` for the import, with the times read as `Date.parse` and written as `toISOString`.
use codebot_app_catalog::js::{iso_string, js_len, js_slice_to};
use codebot_cloud_sync::dates::{self, LocalOffset};
use serde_json::{Map, Value, json};

const ROUTINE_RUNS_PAGE: usize = 100;
const IDENTIFIER: usize = 128;
const ROUTINE_NAME: usize = 80;
const ROUTINE_INSTRUCTION: usize = 100_000;
const ROUTINE_RUN_SOURCES: &[&str] = &["test", "script", "webhook"];
const AGENT_FINISHED: &[&str] = &["succeeded", "failed", "interrupted", "cancelled"];
const CHANNEL_FINISHED: &[&str] = &["succeeded", "failed", "cancelled"];
const ALL_STATUSES: &[&str] = &["queued", "running", "needs-attention", "succeeded", "failed", "interrupted", "cancelled"];
const ERROR_LIMIT: usize = 4000;

fn copy(out: &mut Map<String, Value>, run: &Value, key: &str) {
    out.insert(key.to_owned(), run.get(key).cloned().unwrap_or(Value::Null));
}

/// `transferRuns`: the fields of the runs (`RoutineRunFields`) that go into the file.
pub fn transfer_runs(runs: &[Value]) -> Vec<Value> {
    runs.iter()
        .map(|run| {
            let mut out = Map::new();
            copy(&mut out, run, "id");
            copy(&mut out, run, "kind");
            if run.get("source").is_some_and(truthy) {
                copy(&mut out, run, "source");
            }
            for key in ["scheduledFor", "routineName", "instruction", "status", "error"] {
                copy(&mut out, run, key);
            }
            if run.get("missed").is_some_and(truthy) {
                copy(&mut out, run, "missed");
            }
            copy(&mut out, run, "createdAt");
            copy(&mut out, run, "updatedAt");
            Value::Object(out)
        })
        .collect()
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0 && !number.is_nan()),
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}

fn bounded(value: Option<&Value>, limit: usize) -> Option<&str> {
    value.and_then(Value::as_str).filter(|text| !text.is_empty() && js_len(text) <= limit)
}

fn iso_time(value: Option<&Value>, local: &LocalOffset) -> Option<String> {
    let text = value?.as_str().filter(|text| js_len(text) <= 64)?;
    // V8's `Date.parse` answers NaN for an ISO date with white space after it (recorded: `transfer-runs.json`);
    // the shared parser trims both ends first, so this case is refused here.
    if text.ends_with(char::is_whitespace) && text.trim_start_matches(['+', '-']).starts_with(|c: char| c.is_ascii_digit()) {
        let head = text.trim_start_matches(['+', '-']);
        if head.split('-').next().is_some_and(|year| (4..=6).contains(&year.len()) && year.bytes().all(|b| b.is_ascii_digit())) && head.contains('-') {
            return None;
        }
    }
    iso_string(dates::parse_in(text, local)?)
}

/// `decodeMissed`: `Ok(None)` when there is none, `Err(())` when it is invalid (the run is left out).
fn decode_missed(value: Option<&Value>, local: &LocalOffset) -> Result<Option<Value>, ()> {
    let Some(value) = value else { return Ok(None) };
    let record = value.as_object().ok_or(())?;
    let count = record.get("count").and_then(Value::as_f64).ok_or(())?;
    if count.fract() != 0.0 || count < 1.0 || count > 9_007_199_254_740_991.0 {
        return Err(());
    }
    let count = record["count"].clone();
    match record.get("until") {
        Some(Value::Null) => Ok(Some(json!({ "count": count, "until": null }))),
        until => iso_time(until, local).map(|until| Some(json!({ "count": count, "until": until }))).ok_or(()),
    }
}

/// `decodeRuns(values, channel)` with the local time zone of the computer.
pub fn decode_runs(values: Option<&[Value]>, channel: bool) -> Vec<Value> {
    decode_runs_in(values, channel, &dates::system_offset)
}

/// `decodeRuns` with `local` as the local time zone (milliseconds to add to UTC at a local time).
pub fn decode_runs_in(values: Option<&[Value]>, channel: bool, local: &LocalOffset) -> Vec<Value> {
    let values = values.unwrap_or(&[]);
    values[..values.len().min(ROUTINE_RUNS_PAGE)]
        .iter()
        .filter_map(|value| {
            let run = value.as_object()?;
            let id = bounded(run.get("id"), IDENTIFIER)?;
            let kind = run.get("kind").and_then(Value::as_str).filter(|kind| matches!(*kind, "scheduled" | "manual"))?;
            let source = run.get("source");
            if source.is_some_and(|source| !source.as_str().is_some_and(|text| ROUTINE_RUN_SOURCES.contains(&text))) {
                return None;
            }
            let scheduled = iso_time(run.get("scheduledFor"), local)?;
            let created = iso_time(run.get("createdAt"), local)?;
            let updated = iso_time(run.get("updatedAt"), local)?;
            let name = bounded(run.get("routineName"), ROUTINE_NAME)?;
            let instruction = bounded(run.get("instruction"), ROUTINE_INSTRUCTION)?;
            let status = run.get("status").and_then(Value::as_str).filter(|status| ALL_STATUSES.contains(status))?;
            let error = match run.get("error") {
                Some(Value::Null) => None,
                Some(Value::String(text)) => Some(text.as_str()),
                _ => return None,
            };
            let missed = decode_missed(run.get("missed"), local).ok()?;
            let finished = if channel { CHANNEL_FINISHED } else { AGENT_FINISHED };
            let status = if finished.contains(&status) { status } else if channel { "cancelled" } else { "interrupted" };
            let mut out = Map::new();
            out.insert("id".to_owned(), json!(id));
            out.insert("kind".to_owned(), json!(kind));
            if let Some(source) = source {
                out.insert("source".to_owned(), source.clone());
            }
            out.insert("scheduledFor".to_owned(), json!(scheduled));
            out.insert("routineName".to_owned(), json!(name));
            out.insert("instruction".to_owned(), json!(instruction));
            out.insert("status".to_owned(), json!(status));
            let error = error.filter(|text| !text.is_empty()).map(|text| js_slice_to(text, ERROR_LIMIT));
            out.insert("error".to_owned(), error.map_or(Value::Null, |text| json!(text)));
            if let Some(missed) = missed {
                out.insert("missed".to_owned(), missed);
            }
            out.insert("createdAt".to_owned(), json!(created));
            out.insert("updatedAt".to_owned(), json!(updated));
            Some(Value::Object(out))
        })
        .collect()
}
