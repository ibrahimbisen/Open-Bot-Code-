//! Small helpers of the turn lifecycle: JS-flavoured JSON access, ISO time, message shapes.
use serde_json::{Map, Value, json};

/// `getString(record, key)`: the string at `key` when `record` is an object.
pub fn gs<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.as_object()?.get(key)?.as_str()
}

/// `getRecord(record, key)`.
pub fn gr<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    let found = v.as_object()?.get(key)?;
    found.is_object().then_some(found)
}

/// `getArray(record, key)`.
pub fn ga<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.as_object().and_then(|o| o.get(key)).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// JS truthiness of an optional string: `undefined`, `null` and `""` are false.
pub fn some_text(s: Option<&str>) -> Option<&str> {
    s.filter(|t| !t.is_empty())
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `new Date(ms).toISOString()`: years 0 to 9999 as `YYYY`, others as `+YYYYYY` / `-YYYYYY` (the expanded years of
/// ECMA-262). JS throws a `RangeError` past ±8.64e15 ms; such a time never reaches here (every time is a clock reading or
/// a `Date.parse` result, which is in range), and the same format is written for it.
pub fn iso(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    let year = if (0..=9999).contains(&y) { format!("{y:04}") } else { format!("{}{:06}", if y < 0 { '-' } else { '+' }, y.unsigned_abs()) };
    format!("{year}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60, rest % 1000)
}

/// `Date.parse(text)` as V8 runs it (`codebot_workflows::jsdate`): the ISO form first (any number of fraction digits, of
/// which the first three count; `24:00` only as the end of a day; no leap second, month 13 or offset `+24:00`), then V8's
/// legacy parser (`Wed, 09 Dec 2026 10:00:00 GMT`, `2026-12-09 10:00:00+0100`, ...). A date-time that names no zone is
/// local time of this computer, as in the app's main process (`TZ`, else the system setting); a date alone is UTC.
/// `None` is NaN, also past ±8.64e15 ms. The TS reads every timestamp of the turn loop with `Date.parse`
/// (`createdAt` of a delivery, `startedAt` of a trace or a subagent, a Google `quotaResetTimeStamp`).
pub fn date_parse(text: &str) -> Option<i64> {
    codebot_workflows::jsdate::parse_local(text)
}

/// `Date.parse(text)`; the same as [`date_parse`] (the name of the narrow reader it replaced, kept for its callers).
pub fn parse_iso(text: &str) -> Option<i64> {
    date_parse(text)
}

/// `Date.parse(text)`; the same as [`date_parse`] (the name of the narrow reader it replaced, kept for its callers).
pub fn parse_any_iso(text: &str) -> Option<i64> {
    date_parse(text)
}

/// `newAssistantMessage(id, turnId)`.
pub fn new_assistant_message(id: &str, turn_id: &str, now: &str) -> Value {
    json!({ "id": id, "turnId": turn_id, "author": "assistant", "text": "", "createdAt": now, "status": "streaming", "itemType": "agentMessage" })
}

pub fn messages(snapshot: &Value) -> &[Value] {
    snapshot.get("messages").and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

pub fn messages_mut(snapshot: &mut Value) -> &mut Vec<Value> {
    let object = snapshot.as_object_mut().expect("snapshot is an object");
    if !object.get("messages").is_some_and(Value::is_array) {
        object.insert("messages".into(), json!([]));
    }
    object.get_mut("messages").and_then(Value::as_array_mut).expect("messages")
}

pub fn find_message(snapshot: &Value, id: &str) -> Option<usize> {
    messages(snapshot).iter().position(|m| m.get("id").and_then(Value::as_str) == Some(id))
}

pub fn set(message: &mut Value, key: &str, value: Value) {
    if let Some(o) = message.as_object_mut() {
        o.insert(key.to_string(), value);
    }
}

pub fn text_of(message: &Value) -> &str {
    message.get("text").and_then(Value::as_str).unwrap_or("")
}

/// `isAgentAnswer(message)`.
pub fn is_agent_answer(message: &Value) -> bool {
    let item_type = gs(message, "itemType");
    gs(message, "author") == Some("assistant")
        && !matches!(item_type, Some("commentary" | "question_prompt" | "plan" | "subagents" | "routine_quiet_answer"))
        && !crate::js_text::js_trim(text_of(message)).is_empty()
}

/// `latestTurnAnswer(messages, turnId)`: index of the newest answer of the turn.
pub fn latest_turn_answer(messages: &[Value], turn_id: &str) -> Option<usize> {
    messages.iter().rposition(|m| gs(m, "turnId") == Some(turn_id) && is_agent_answer(m))
}

pub fn map_of(entries: &[(&str, Value)]) -> Value {
    let mut m = Map::new();
    for (k, v) in entries {
        m.insert((*k).to_string(), v.clone());
    }
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_round_trip() {
        for ms in [0_i64, 1_767_225_600_010, 1_800_000_000_123, 951_782_400_000, -1, -62_167_219_200_000, -62_167_219_200_001, 253_402_300_799_999, 253_402_300_800_000, 8_640_000_000_000_000, -8_640_000_000_000_000] {
            assert_eq!(parse_iso(&iso(ms)), Some(ms), "{}", iso(ms));
        }
        assert_eq!(iso(1_767_225_600_010), "2026-01-01T00:00:00.010Z");
        assert_eq!(parse_iso("nope"), None);
    }

    /// `new Date(ms).toISOString()` in Node 24 for the edges of the four-digit years and of the `Date` range.
    #[test]
    fn iso_writes_expanded_years_like_v8() {
        for (ms, want) in [
            (-1, "1969-12-31T23:59:59.999Z"),
            (-62_167_219_200_000, "0000-01-01T00:00:00.000Z"),
            (-62_167_219_200_001, "-000001-12-31T23:59:59.999Z"),
            (253_402_300_799_999, "9999-12-31T23:59:59.999Z"),
            (253_402_300_800_000, "+010000-01-01T00:00:00.000Z"),
            (8_640_000_000_000_000, "+275760-09-13T00:00:00.000Z"),
            (-8_640_000_000_000_000, "-271821-04-20T00:00:00.000Z"),
        ] {
            assert_eq!(iso(ms), want, "{ms}");
        }
    }

    /// A text that names no zone is local time: it follows the zone of this computer, never UTC by default.
    #[test]
    fn a_date_time_without_a_zone_is_local_time() {
        let zone = codebot_workflows::zone::Zone::system();
        let wall = 1_796_810_400_000; // 2026-12-09T10:00:00 on the wall clock
        assert_eq!(date_parse("2026-12-09T10:00:00"), Some(zone.utc_from_local(wall)));
        assert_eq!(date_parse("2026-12-09T10:00:00Z"), Some(wall));
        // A date alone is UTC (ES5 date-only form).
        assert_eq!(date_parse("2026-12-09"), Some(1_796_774_400_000));
    }
}
