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

/// Days from civil date (proleptic Gregorian), Howard Hinnant's algorithm.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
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

/// `new Date(ms).toISOString()`.
pub fn iso(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60, rest % 1000)
}

/// `Date.parse(text)` for the ISO form that `toISOString` writes (`YYYY-MM-DDTHH:MM:SS[.mmm]Z`); `None` otherwise (NaN).
pub fn parse_iso(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' || !text.ends_with('Z') {
        return None;
    }
    let num = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, s) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let ms = if b.len() > 20 && b[19] == b'.' { text.get(20..text.len() - 1)?.parse::<i64>().ok().map(|f| f * 10_i64.pow(3u32.saturating_sub((text.len() - 21) as u32))).unwrap_or(0) } else { 0 };
    Some(days_from_civil(y, mo, d) * 86_400_000 + h * 3_600_000 + mi * 60_000 + s * 1000 + ms)
}

/// `Date.parse(text)` for an ISO date-time with any number of fraction digits and a `Z` or `+HH:MM` offset. A date-time
/// without an offset is local time in JS; the loop has no time zone, so it reads it as UTC.
pub fn parse_any_iso(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() < 16 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' {
        return None;
    }
    let num = |from: usize, to: usize| text.get(from..to).filter(|t| t.bytes().all(|c| c.is_ascii_digit())).and_then(|t| t.parse::<i64>().ok());
    let (y, mo, d, h, mi) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 24 || mi > 59 {
        return None;
    }
    let mut at = 16;
    let mut seconds = 0;
    let mut ms = 0;
    if b.get(at) == Some(&b':') {
        seconds = num(at + 1, at + 3)?;
        at += 3;
        if b.get(at) == Some(&b'.') {
            let start = at + 1;
            let mut end = start;
            while end < b.len() && b[end].is_ascii_digit() {
                end += 1;
            }
            if end == start {
                return None;
            }
            let digits = &text[start..end.min(start + 3)];
            ms = digits.parse::<i64>().ok()? * 10_i64.pow(3 - digits.len() as u32);
            at = end;
        }
    }
    let offset = match &text[at..] {
        "" | "Z" | "z" => 0,
        rest if rest.len() == 6 && (rest.starts_with('+') || rest.starts_with('-')) && rest.as_bytes()[3] == b':' => {
            let sign = if rest.starts_with('-') { -1 } else { 1 };
            let oh: i64 = rest[1..3].parse().ok()?;
            let om: i64 = rest[4..6].parse().ok()?;
            sign * (oh * 3_600_000 + om * 60_000)
        }
        _ => return None,
    };
    Some(days_from_civil(y, mo, d) * 86_400_000 + h * 3_600_000 + mi * 60_000 + seconds * 1000 + ms - offset)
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
        for ms in [0_i64, 1_767_225_600_010, 1_800_000_000_123, 951_782_400_000] {
            assert_eq!(parse_iso(&iso(ms)), Some(ms));
        }
        assert_eq!(iso(1_767_225_600_010), "2026-01-01T00:00:00.010Z");
        assert_eq!(parse_iso("nope"), None);
    }
}
