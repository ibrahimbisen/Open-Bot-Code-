//! The snapshot helpers of `HostPortServer` (`src/backend/agent/rust-host-ports.ts`): an engine works on a JSON copy of
//! a live conversation snapshot, and the app writes back only what the engine changed against the copy it sent
//! ([`merge_snapshot`]), so changes that the app made in the meantime stay.
//!
//! JSON objects keep the key order of JavaScript objects: a changed key keeps its place, a new key goes last, and a
//! removed key leaves the others in order (`shift_remove`).
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

/// `sameJson`: equal JSON values, with no regard to key order. Numbers compare as JavaScript numbers.
pub fn same_json(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_json(x, y)),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(key, value)| b.get(key).is_some_and(|other| same_json(value, other)))
        }
        _ => left == right,
    }
}

/// `replaceInPlace(target, source)`: the keys that `source` lacks go, then `Object.assign`.
pub fn replace_in_place(target: &mut Map<String, Value>, source: &Map<String, Value>) {
    let gone: Vec<String> = target.keys().filter(|key| !source.contains_key(*key)).cloned().collect();
    for key in gone {
        target.shift_remove(&key);
    }
    for (key, value) in source {
        target.insert(key.clone(), value.clone());
    }
}

/// `applyChanges(target, base, copy, skip)`: each key whose value differs between `base` and `copy` takes the value
/// of `copy` in `target`, or leaves `target` when `copy` has none.
fn apply_changes(target: &mut Map<String, Value>, base: &Map<String, Value>, copy: &Map<String, Value>, skip: Option<&str>) {
    let mut keys: Vec<&String> = base.keys().collect();
    for key in copy.keys() {
        if !base.contains_key(key) {
            keys.push(key);
        }
    }
    for key in keys {
        if Some(key.as_str()) == skip {
            continue;
        }
        let (before, after) = (base.get(key), copy.get(key));
        let same = match (before, after) {
            (Some(a), Some(b)) => same_json(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            continue;
        }
        match after {
            Some(value) => {
                target.insert(key.clone(), value.clone());
            }
            None => {
                target.shift_remove(key);
            }
        }
    }
}

/// `messagesById`: the messages by id, when each message has a string id and no id is there twice.
fn message_ids(messages: Option<&Value>) -> Option<Vec<&str>> {
    let list = messages?.as_array()?;
    let mut seen = HashSet::new();
    let mut ids = Vec::with_capacity(list.len());
    for message in list {
        let id = message.get("id").and_then(Value::as_str)?;
        if !seen.insert(id) {
            return None;
        }
        ids.push(id);
    }
    Some(ids)
}

fn object(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

/// `mergeSnapshot(live, base, copy)`: writes into `live` what the engine changed from `base` (the snapshot it was
/// given) to `copy` (the snapshot it sent back).
///
/// - Snapshot fields: [`apply_changes`].
/// - Messages, when each list names each message once by id: the engine's list in its order. A message the engine
///   changed takes the changes into the live message; a message the engine did not change keeps the live one; a
///   message the engine did not change that the app removed stays removed; a message that only the app added stays
///   after the message it followed. Otherwise the whole field set, messages included, is taken from `copy`.
pub fn merge_snapshot(live: &mut Map<String, Value>, base: &Map<String, Value>, copy: &Map<String, Value>) {
    let base_ids = message_ids(base.get("messages"));
    let copy_ids = message_ids(copy.get("messages"));
    let live_ids: Option<Vec<String>> =
        message_ids(live.get("messages")).map(|ids| ids.into_iter().map(str::to_string).collect());
    let (Some(base_ids), Some(copy_ids), Some(live_ids)) = (base_ids, copy_ids, live_ids) else {
        apply_changes(live, base, copy, None);
        return;
    };
    let base_list = base.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
    let copy_list = copy.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
    let base_by_id: HashMap<&str, &Value> = base_ids.iter().copied().zip(base_list.iter()).collect();
    let live_index: HashMap<&str, usize> = live_ids.iter().enumerate().map(|(index, id)| (id.as_str(), index)).collect();
    let copy_id_set: HashSet<&str> = copy_ids.iter().copied().collect();
    let base_id_set: HashSet<&str> = base_ids.iter().copied().collect();
    apply_changes(live, base, copy, Some("messages"));

    let live_messages: Vec<Value> = live.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
    // Each merged message, with the index of the live message it is (`None`: a new copy of the engine's message).
    let mut merged: Vec<(Option<usize>, Value)> = Vec::new();
    for (id, message) in copy_ids.iter().zip(copy_list.iter()) {
        let before = base_by_id.get(id).copied();
        let current = live_index.get(*id).copied();
        match (before, current) {
            (Some(before), Some(index)) => {
                if same_json(before, message) {
                    merged.push((Some(index), live_messages[index].clone()));
                } else {
                    let mut target = object(&live_messages[index]);
                    apply_changes(&mut target, &object(before), &object(message), None);
                    merged.push((Some(index), Value::Object(target)));
                }
            }
            (before, current) => {
                if before.is_some_and(|before| same_json(before, message)) {
                    continue;
                }
                match current {
                    None => merged.push((None, message.clone())),
                    Some(index) => {
                        let mut target = object(&live_messages[index]);
                        apply_changes(&mut target, &object(before.unwrap_or(&Value::Null)), &object(message), None);
                        merged.push((Some(index), Value::Object(target)));
                    }
                }
            }
        }
    }
    let placed: HashSet<usize> = merged.iter().filter_map(|(index, _)| *index).collect();
    // The messages that only the app has, after the placed message they followed (`None`: before every placed one).
    let mut after: HashMap<Option<usize>, Vec<Value>> = HashMap::new();
    let mut previous: Option<usize> = None;
    for (index, id) in live_ids.iter().enumerate() {
        if placed.contains(&index) {
            previous = Some(index);
        } else if !base_id_set.contains(id.as_str()) && !copy_id_set.contains(id.as_str()) {
            after.entry(previous).or_default().push(live_messages[index].clone());
        }
    }
    let mut ordered: Vec<Value> = after.remove(&None).unwrap_or_default();
    for (index, message) in merged {
        ordered.push(message);
        if let Some(index) = index
            && let Some(following) = after.remove(&Some(index))
        {
            ordered.extend(following);
        }
    }
    live.insert("messages".into(), Value::Array(ordered));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    fn user(id: &str, status: &str) -> Value {
        json!({ "id": id, "author": "user", "delivery": { "id": id, "status": status } })
    }

    #[test]
    fn applies_what_the_engine_changed_against_its_base_and_keeps_what_the_app_changed() {
        let base = map(json!({ "agentId": "a", "revision": 1, "mode": "x", "messages": [user("u1", "running"), { "id": "a1", "text": "A" }] }));
        let mut live = map(json!({
            "agentId": "a", "revision": 2, "mode": "x", "extra": true,
            "messages": [user("u0", "completed"), { "id": "a1", "text": "A", "reactions": [] }, user("u1", "completed")],
        }));
        let copy = map(json!({ "agentId": "a", "revision": 1, "messages": [user("u1", "running"), { "id": "a1", "text": "AB" }, { "id": "a2" }] }));
        merge_snapshot(&mut live, &base, &copy);
        assert_eq!(
            Value::Object(live.clone()),
            json!({
                "agentId": "a", "revision": 2, "extra": true,
                "messages": [user("u0", "completed"), user("u1", "completed"), { "id": "a1", "text": "AB", "reactions": [] }, { "id": "a2" }],
            })
        );
        assert_eq!(live.keys().collect::<Vec<_>>(), ["agentId", "revision", "extra", "messages"]);
    }

    #[test]
    fn removes_what_the_engine_removed_keeps_the_apps_removal_and_lets_an_engine_change_win() {
        let base = map(json!({ "agentId": "a", "revision": 1, "messages": [{ "id": "m1" }, { "id": "m2" }, { "id": "m3", "text": "a" }] }));
        let mut live = map(json!({ "agentId": "a", "revision": 1, "messages": [{ "id": "m1" }, { "id": "m2" }] }));
        let copy = map(json!({ "agentId": "a", "revision": 1, "messages": [{ "id": "m2" }, { "id": "m3", "text": "b" }] }));
        merge_snapshot(&mut live, &base, &copy);
        assert_eq!(live["messages"], json!([{ "id": "m2" }, { "id": "m3", "text": "b" }]));
        let without = map(json!({ "agentId": "a", "revision": 1, "messages": [{ "id": "m1" }, { "id": "m2" }] }));
        merge_snapshot(&mut live, &without, &without.clone());
        assert_eq!(live["messages"], json!([{ "id": "m2" }, { "id": "m3", "text": "b" }]));
    }

    #[test]
    fn takes_the_whole_message_list_when_the_ids_do_not_name_each_message_once() {
        let base = map(json!({ "agentId": "a", "revision": 1, "messages": [{ "id": "m" }, { "id": "m" }] }));
        let mut live = map(json!({ "agentId": "a", "revision": 1, "messages": [{ "id": "m" }, { "id": "m" }, { "id": "n" }] }));
        merge_snapshot(&mut live, &base, &map(json!({ "agentId": "a", "revision": 1, "messages": [{ "id": "m" }] })));
        assert_eq!(live["messages"], json!([{ "id": "m" }]));
    }

    #[test]
    fn compares_json_values_without_the_key_order() {
        assert!(same_json(&json!({ "a": 1, "b": [1, { "c": null }] }), &json!({ "b": [1, { "c": null }], "a": 1 })));
        assert!(!same_json(&json!({ "a": 1 }), &json!({ "a": 1, "b": null })));
        assert!(!same_json(&json!([1, 2]), &json!([2, 1])));
        assert!(!same_json(&json!([]), &json!({})));
        assert!(same_json(&json!(1), &json!(1.0)));
    }

    #[test]
    fn replace_in_place_keeps_the_place_of_kept_keys() {
        let mut target = map(json!({ "a": 1, "b": 2, "c": 3 }));
        replace_in_place(&mut target, &map(json!({ "d": 4, "c": 5, "a": 6 })));
        assert_eq!(target.keys().collect::<Vec<_>>(), ["a", "c", "d"]);
        assert_eq!(Value::Object(target), json!({ "a": 6, "c": 5, "d": 4 }));
    }
}
