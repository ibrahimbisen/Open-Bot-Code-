//! Replays `tests/fixtures/snapshot-cache.json` (the real `ConversationRuntime`): how a snapshot is bounded and which
//! agents stay cached when the total byte limit is passed (with the TS limits). The eviction rules (oldest first, a read
//! entry survives, exact accounting, nothing in use is dropped) have their own tests below.
use codebot_runtime::snapshot_cache::{Limits, SnapshotCache, TS_LIMITS, bounded_conversation_snapshot, messages_of};
use serde_json::{Value, json};

fn expand(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(expand).collect()),
        Value::Object(o) => match o.get("$repeat") {
            Some(r) => Value::String(r[0].as_str().unwrap().repeat(r[1].as_u64().unwrap() as usize)),
            None => Value::Object(o.iter().map(|(k, x)| (k.clone(), expand(x))).collect()),
        },
        other => other.clone(),
    }
}

fn ids(snapshot: &Value) -> Vec<String> {
    messages_of(snapshot).iter().map(|m| m["id"].as_str().unwrap().to_string()).collect()
}

#[test]
fn bounding_matches_ts() {
    let path = format!("{}/tests/fixtures/snapshot-cache.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for (n, c) in all["bounding"].as_array().unwrap().iter().enumerate() {
        let b = bounded_conversation_snapshot(&expand(&c["snapshot"]), &TS_LIMITS, 0, None);
        let got = json!(ids(&b.snapshot));
        assert_eq!(got, c["kept"], "bounding case {n}");
    }
}

#[test]
fn total_limit_matches_ts() {
    let path = format!("{}/tests/fixtures/snapshot-cache.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut evicted = 0;
    // the debug build hashes about 7 MB texts per step (about 15 s per scenario): one scenario by default,
    // all of them with SNAPSHOT_CACHE_FULL=1
    let take = if std::env::var("SNAPSHOT_CACHE_FULL").is_ok() { usize::MAX } else { 1 };
    for (n, scenario) in all["total"].as_array().unwrap().iter().enumerate().take(take) {
        let mut cache = SnapshotCache::new(TS_LIMITS);
        for (i, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
            cache.now = step["clock"].as_u64().unwrap();
            let agent = step["agent"].as_str().unwrap();
            cache.keep_agent(agent, &expand(&step["snapshot"]), None);
            if let Some(read) = step["read"].as_str() {
                cache.touch_agent(read);
            }
            let loaded: Vec<Value> = ["a1", "a2", "a3", "a4", "a5", "a6", "a7", "a8", "a9", "a10"]
                .iter()
                .filter_map(|id| cache.agent_snapshot(id).map(|s| json!([id, messages_of(s).len()])))
                .collect();
            assert_eq!(Value::Array(loaded.clone()), step["loaded"], "total scenario {n} step {i}");
            assert_eq!(cache.total_bytes(), cache.recomputed_bytes(), "accounting scenario {n} step {i}");
            evicted += usize::from(loaded.len() < 5);
        }
    }
    assert!(evicted > 0);
}

fn message(id: &str, text_len: usize, created: u32) -> Value {
    json!({ "id": id, "author": "user", "source": "x", "status": "completed", "createdAt": format!("2026-01-01T00:00:{created:02}.000Z"), "text": "x".repeat(text_len) })
}

fn snapshot(agent: &str, messages: Vec<Value>, active: Option<&str>) -> Value {
    json!({ "agentId": agent, "threadId": format!("th-{agent}"), "activeTurnId": active, "revision": 1, "messages": messages })
}

const SMALL: Limits = Limits { snapshot_bytes: 10_000, total_bytes: 25_000, message_limit: 100, mailbox_limit: 100 };

#[test]
fn over_the_limit_drops_the_oldest_entry_first() {
    let mut cache = SnapshotCache::new(SMALL);
    for (i, agent) in ["a1", "a2", "a3", "a4"].iter().enumerate() {
        cache.now = 100 + i as u64;
        cache.keep_agent(agent, &snapshot(agent, vec![message("m", 8000, 1)], None), None);
        assert_eq!(cache.total_bytes(), cache.recomputed_bytes());
    }
    // each entry is about 8.2 KB: three fit under 25 KB, the fourth pushes the oldest (a1) out
    assert_eq!(cache.agent_ids(), vec!["a2", "a3", "a4"]);
    assert_eq!(cache.evicted_thread("a1"), Some("th-a1"));
    assert!(cache.total_bytes() <= SMALL.total_bytes);
}

#[test]
fn a_recently_used_entry_survives() {
    let mut cache = SnapshotCache::new(SMALL);
    for (i, agent) in ["a1", "a2", "a3"].iter().enumerate() {
        cache.now = 100 + i as u64;
        cache.keep_agent(agent, &snapshot(agent, vec![message("m", 8000, 1)], None), None);
    }
    cache.now = 500;
    cache.touch_agent("a1");
    cache.now = 600;
    cache.keep_agent("a4", &snapshot("a4", vec![message("m", 8000, 1)], None), None);
    // a2 is now the oldest, a1 was read after it was stored
    assert_eq!(cache.agent_ids(), vec!["a1", "a3", "a4"]);
}

#[test]
fn accounting_stays_exact_after_updates_and_deletes() {
    let mut cache = SnapshotCache::new(SMALL);
    cache.now = 1;
    cache.keep_agent("a1", &snapshot("a1", vec![message("m", 5000, 1)], None), None);
    cache.keep_agent("a2", &snapshot("a2", vec![message("m", 3000, 1)], None), None);
    let before = cache.total_bytes();
    // replacing an entry swaps its size, it does not add
    cache.keep_agent("a1", &snapshot("a1", vec![message("m", 2000, 1)], None), None);
    assert!(cache.total_bytes() < before);
    assert_eq!(cache.total_bytes(), cache.recomputed_bytes());
    cache.set_execution("t1", &snapshot("a1", vec![message("m", 1000, 1)], None), None);
    assert_eq!(cache.total_bytes(), cache.recomputed_bytes());
    cache.remove_agent("a2");
    assert_eq!(cache.total_bytes(), cache.recomputed_bytes());
    cache.remove_execution("t1");
    cache.remove_agent("a1");
    assert_eq!(cache.total_bytes(), 0);
    assert_eq!(cache.recomputed_bytes(), 0);
}

#[test]
fn nothing_is_dropped_while_it_is_in_use() {
    let mut cache = SnapshotCache::new(SMALL);
    // a1 is the oldest but a message of it is still being delivered: it cannot go
    cache.now = 1;
    let mut queued = message("m", 8500, 1);
    queued["delivery"] = json!({ "status": "queued", "position": 1 });
    cache.keep_agent("a1", &snapshot("a1", vec![queued], None), None);
    cache.now = 2;
    cache.keep_agent("a2", &snapshot("a2", vec![message("m", 8500, 1)], None), None);
    cache.now = 3;
    cache.keep_agent("a3", &snapshot("a3", vec![message("m", 8500, 1)], None), None);
    // over the limit: a2 is the oldest entry that is free to go
    assert_eq!(cache.agent_ids(), vec!["a1", "a3"]);
    assert_eq!(cache.total_bytes(), cache.recomputed_bytes());
}

#[test]
fn an_entry_with_only_active_messages_is_never_a_candidate() {
    let mut cache = SnapshotCache::new(SMALL);
    cache.now = 1;
    let mut live = message("live", 20_000, 1);
    live["turnId"] = json!("turn1");
    cache.keep_agent("a0", &snapshot("a0", vec![live], Some("turn1")), None);
    for (i, agent) in ["a1", "a2", "a3", "a4"].iter().enumerate() {
        cache.now = 10 + i as u64;
        cache.keep_agent(agent, &snapshot(agent, vec![message("m", 8500, 1)], None), None);
    }
    assert!(cache.agent_ids().contains(&"a0".to_string()));
    assert_eq!(cache.agent_ids().len(), 3);
    assert_eq!(cache.total_bytes(), cache.recomputed_bytes());
}

#[test]
fn an_entry_with_an_active_turn_is_trimmed_not_dropped() {
    let mut cache = SnapshotCache::new(Limits { snapshot_bytes: 30_000, total_bytes: 25_000, message_limit: 100, mailbox_limit: 100 });
    cache.now = 1;
    let mut active = message("live", 100, 9);
    active["turnId"] = json!("turn1");
    let mut messages: Vec<Value> = (0..4).map(|i| message(&format!("old{i}"), 5000, i)).collect();
    messages.push(active);
    cache.keep_agent("a1", &snapshot("a1", messages, Some("turn1")), None);
    cache.now = 2;
    cache.keep_agent("a2", &snapshot("a2", vec![message("m", 9000, 1)], None), None);
    // a1 (oldest, active turn) loses its oldest completed messages first and keeps the active one
    let kept = ids(cache.agent_snapshot("a1").unwrap());
    assert!(kept.contains(&"live".to_string()));
    assert!(kept.len() < 5, "{kept:?}");
    assert!(!kept.contains(&"old0".to_string()));
    assert!(cache.total_bytes() <= 25_000);
    assert_eq!(cache.total_bytes(), cache.recomputed_bytes());
    assert!(cache.agent_cached("a1").unwrap().omitted_ids.contains("old0"));
}
