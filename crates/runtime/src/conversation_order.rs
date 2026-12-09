//! Port of `sortConversationMessages` (`packages/contracts/src/conversation-order.ts`) over JSON messages. The comparator is
//! not guaranteed to be a total order, so arrays of fewer than 64 elements are sorted with the same steps as V8's
//! TimSort (run detection plus binary insertion), which makes the result identical even for inconsistent comparisons;
//! longer arrays use a stable merge sort (identical whenever the comparison is consistent).
//! Dates are the ISO forms the stores write (others sort last). Replayed against the real TS (`tests/conversation_order.rs`).

use crate::routine_timer::parse_iso;
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::HashMap;

const NOT_A_TIME: f64 = 9_007_199_254_740_991.0;

fn message_time(m: &Value) -> f64 {
    let t = m.get("createdAt").and_then(Value::as_str).map_or(f64::NAN, parse_iso);
    if t.is_finite() { t } else { NOT_A_TIME }
}

fn turn_id(m: &Value) -> Option<&str> {
    m.get("turnId").and_then(Value::as_str).filter(|t| !t.is_empty())
}

fn rank(m: &Value) -> u8 {
    let author = m.get("author").and_then(Value::as_str);
    let incoming = m.get("exchange").and_then(|e| e.get("direction")).and_then(Value::as_str) == Some("incoming");
    if incoming || author == Some("user") {
        return 0;
    }
    let item = m.get("itemType").and_then(Value::as_str);
    if author == Some("assistant") && matches!(item, Some("commentary" | "plan")) {
        return 1;
    }
    if m.get("exchange").and_then(|e| e.get("direction")).and_then(Value::as_str) == Some("outgoing") {
        return 2;
    }
    if author == Some("assistant") { 3 } else { 2 }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn steer_times(messages: &[Value]) -> HashMap<String, f64> {
    let mut user_times: Vec<(String, Vec<f64>)> = vec![];
    let mut first: HashMap<String, f64> = HashMap::new();
    let mut question: HashMap<String, f64> = HashMap::new();
    for m in messages {
        let Some(turn) = turn_id(m) else { continue };
        let time = message_time(m);
        let f = first.entry(turn.to_string()).or_insert(time);
        *f = f.min(time);
        if truthy(m.get("questionPrompt")) {
            let q = question.entry(turn.to_string()).or_insert(time);
            *q = q.min(time);
        }
        if rank(m) != 0 {
            continue;
        }
        match user_times.iter_mut().find(|(t, _)| t == turn) {
            Some((_, v)) => v.push(time),
            None => user_times.push((turn.to_string(), vec![time])),
        }
    }
    let mut steered: HashMap<String, f64> = HashMap::new();
    for (turn, mut times) in user_times {
        times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        if let Some(second) = times.get(1) {
            steered.insert(turn, *second);
        }
    }
    for m in messages {
        let Some(turn) = turn_id(m) else { continue };
        if rank(m) != 0 {
            continue;
        }
        let time = message_time(m);
        let starts_after = if truthy(m.get("steered")) { first.get(turn) } else { question.get(turn) };
        let steer_at = steered.get(turn).copied();
        if let Some(after) = starts_after
            && time > *after
            && steer_at.is_none_or(|s| time < s)
        {
            steered.insert(turn.to_string(), time);
        }
    }
    steered
}

struct Entry {
    message: Value,
    index: usize,
    group: usize,
}

struct Group {
    started_at: f64,
    first_index: usize,
}

fn compare(a: &Entry, b: &Entry, groups: &[Group], steered: &HashMap<String, f64>) -> f64 {
    if a.group != b.group {
        let (l, r) = (&groups[a.group], &groups[b.group]);
        if l.started_at != r.started_at {
            return l.started_at - r.started_at;
        }
        if l.first_index != r.first_index {
            return l.first_index as f64 - r.first_index as f64;
        }
    }
    let (left, right) = (&a.message, &b.message);
    if let (Some(lt), Some(rt)) = (turn_id(left), turn_id(right))
        && lt == rt
    {
        let steer_at = steered.get(lt).copied();
        let left_steered = steer_at.is_some_and(|s| message_time(left) >= s);
        let right_steered = steer_at.is_some_and(|s| message_time(right) >= s);
        if left_steered != right_steered {
            return if left_steered { 1.0 } else { -1.0 };
        }
        let difference = if left_steered { 0 } else { rank(left) as i32 - rank(right) as i32 };
        if difference != 0 {
            return difference as f64;
        }
    }
    let time = message_time(left) - message_time(right);
    if time != 0.0 && !time.is_nan() {
        return time;
    }
    a.index as f64 - b.index as f64
}

/// V8 `Array.prototype.sort` for fewer than 64 elements: initial run detection, then binary insertion.
fn v8_small_sort<T>(a: &mut [T], cmp: &dyn Fn(&T, &T) -> f64) {
    let n = a.len();
    if n < 2 {
        return;
    }
    let mut run = 2;
    let descending = cmp(&a[1], &a[0]) < 0.0;
    let mut idx = 2;
    while idx < n {
        let order = cmp(&a[idx], &a[idx - 1]);
        if descending {
            if order >= 0.0 {
                break;
            }
        } else if order < 0.0 {
            break;
        }
        run += 1;
        idx += 1;
    }
    if descending {
        a[..run].reverse();
    }
    for start in run..n {
        let (mut left, mut right) = (0, start);
        while left < right {
            let mid = left + ((right - left) >> 1);
            if cmp(&a[start], &a[mid]) < 0.0 {
                right = mid;
            } else {
                left = mid + 1;
            }
        }
        a[left..=start].rotate_right(1);
    }
}

pub fn sort_conversation_messages(messages: &[Value]) -> Vec<Value> {
    let mut groups: Vec<Group> = vec![];
    let mut keys: HashMap<String, usize> = HashMap::new();
    let mut entries: Vec<Entry> = vec![];
    for (index, m) in messages.iter().enumerate() {
        let key = match turn_id(m) {
            Some(t) => format!("turn:{t}"),
            None => format!("message:{index}"),
        };
        let time = message_time(m);
        let group = match keys.get(&key) {
            Some(&g) => {
                groups[g].started_at = groups[g].started_at.min(time);
                groups[g].first_index = groups[g].first_index.min(index);
                g
            }
            None => {
                groups.push(Group { started_at: time, first_index: index });
                keys.insert(key, groups.len() - 1);
                groups.len() - 1
            }
        };
        entries.push(Entry { message: m.clone(), index, group });
    }
    let steered = steer_times(messages);
    let cmp = |a: &Entry, b: &Entry| compare(a, b, &groups, &steered);
    if entries.len() < 64 {
        v8_small_sort(&mut entries, &cmp);
    } else {
        entries.sort_by(|a, b| cmp(a, b).partial_cmp(&0.0).unwrap_or(Ordering::Equal));
    }
    entries.into_iter().map(|e| e.message).collect()
}

pub fn call(name: &str, p: &Value) -> Option<Result<Value, crate::service::ServiceError>> {
    Some(Ok(match name {
        "sort" => Value::Array(sort_conversation_messages(p.get("messages").and_then(Value::as_array).map_or(&[][..], Vec::as_slice))),
        _ => return None,
    }))
}
