//! State-machine tests of `ConversationRuntime` with an in-memory store (hand-written expectations from the TS rules;
//! not yet replayed against a recording, see status/p4-runtime.md).
use codebot_runtime::conversation_runtime::*;
use codebot_runtime::snapshot_cache::DEFAULT_LIMITS;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Default)]
struct Store {
    thread: Option<String>,
    pages: HashMap<String, Vec<Value>>,
    persisted: Vec<Value>,
    streamed: Vec<Value>,
    reads: usize,
    deleted: Vec<String>,
    stored_sigs: HashMap<String, String>,
    revision: i64,
    tx: bool,
    tx_log: Vec<&'static str>,
}

impl ConversationStore for Store {
    fn agent(&mut self, _id: &str) -> Option<AgentThreadInfo> {
        Some(AgentThreadInfo { thread_id: self.thread.clone(), updated_at: "t0".into() })
    }
    fn owns_thread(&mut self, t: &str) -> bool {
        self.thread.as_deref() == Some(t)
    }
    fn ensure_thread_id_now(&mut self, _id: &str) -> Res<String> {
        Ok(self.thread.get_or_insert_with(|| "th-1".into()).clone())
    }
    fn restore_thread_identity(&mut self, _id: &str, t: Option<&str>, _u: &str) -> Res<()> {
        self.thread = t.map(str::to_string);
        Ok(())
    }
    fn read_conversation_page_latest(&mut self, agent: &str, t: Option<&str>, _l: usize) -> Res<Value> {
        self.reads += 1;
        let msgs = t.and_then(|t| self.pages.get(t)).cloned().unwrap_or_default();
        Ok(json!({"agentId": agent, "threadId": t, "activeTurnId": null, "revision": self.revision, "messages": msgs}))
    }
    fn deleted_conversation_message_ids(&mut self, _t: &str) -> Res<Vec<String>> {
        Ok(self.deleted.clone())
    }
    fn changed_conversation_messages(&mut self, _t: &str, ms: &[Value]) -> Res<Vec<Value>> {
        Ok(ms.iter().filter(|m| self.stored_sigs.get(m["id"].as_str().unwrap()).map(String::as_str) != Some(&m.to_string())).cloned().collect())
    }
    fn persist_conversation_changes(&mut self, input: &Value) -> Res<i64> {
        self.revision += 1;
        for m in input["changedMessages"].as_array().unwrap() {
            self.stored_sigs.insert(m["id"].as_str().unwrap().into(), m.to_string());
        }
        self.persisted.push(input.clone());
        Ok(self.revision)
    }
    fn persist_streaming_message(&mut self, input: &Value) -> Res<i64> {
        self.revision += 1;
        self.streamed.push(input.clone());
        Ok(self.revision)
    }
    fn in_transaction(&mut self) -> bool {
        self.tx
    }
    fn begin_transaction(&mut self, nested: bool) -> Res<()> {
        if nested {
            return Ok(());
        }
        self.tx = true;
        self.tx_log.push("begin");
        Ok(())
    }
    fn commit_transaction(&mut self, nested: bool) -> Res<()> {
        if nested {
            return Ok(());
        }
        self.tx = false;
        self.tx_log.push("commit");
        Ok(())
    }
    fn rollback_transaction(&mut self, nested: bool) {
        if nested {
            return;
        }
        self.tx = false;
        self.tx_log.push("rollback");
    }
}

fn msg(id: &str, text: &str) -> Value {
    json!({"id": id, "role": "assistant", "text": text, "createdAt": "2026-01-01T00:00:00.000Z", "status": "completed"})
}

fn runtime() -> ConversationRuntime<Store> {
    let mut store = Store { thread: Some("th-1".into()), ..Default::default() };
    store.pages.insert("th-1".into(), vec![msg("a", "one")]);
    ConversationRuntime::new(store, DEFAULT_LIMITS)
}

#[test]
fn ensure_snapshot_reads_once_then_uses_cache() {
    let mut rt = runtime();
    let s = rt.ensure_snapshot("ag", Some("th-1")).unwrap();
    assert_eq!(s["messages"].as_array().unwrap().len(), 1);
    rt.ensure_snapshot("ag", Some("th-1")).unwrap();
    assert_eq!(rt.store.reads, 1);
}

#[test]
fn emit_persists_only_changed_messages_and_skips_unchanged_chat() {
    let mut rt = runtime();
    rt.ensure_snapshot("ag", Some("th-1")).unwrap();
    let t = Target::Agent("ag".into());
    rt.edit_snapshot(&t, |s| s["messages"].as_array_mut().unwrap().push(msg("b", "two")));
    rt.emit_conversation(&t, None, None).unwrap();
    let changed: Vec<&str> = rt.store.persisted[0]["changedMessages"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert!(changed.contains(&"b"));
    assert_eq!(rt.take_events().len(), 1);
    rt.emit_conversation(&t, None, None).unwrap();
    assert_eq!(rt.store.persisted.len(), 1, "unchanged chat is not written again");
    assert!(rt.take_events().is_empty(), "unchanged chat is not published again");
    rt.edit_snapshot(&t, |s| s["messages"].as_array_mut().unwrap().retain(|m| m["id"] != "a"));
    rt.emit_conversation(&t, None, None).unwrap();
    assert_eq!(rt.store.persisted[1]["removedMessageIds"], json!(["a"]));
}

#[test]
fn turn_end_event_publishes_even_when_unchanged() {
    let mut rt = runtime();
    rt.ensure_snapshot("ag", Some("th-1")).unwrap();
    let t = Target::Agent("ag".into());
    rt.emit_conversation(&t, None, None).unwrap();
    rt.take_events();
    rt.emit_conversation(&t, Some("turn.completed"), None).unwrap();
    assert_eq!(rt.take_events().len(), 1);
}

#[test]
fn forget_deleted_message_removes_it_and_keeps_it_out() {
    let mut rt = runtime();
    rt.ensure_snapshot("ag", Some("th-1")).unwrap();
    let s = rt.forget_deleted_message("ag", "th-1", "a", 9).unwrap().unwrap();
    assert!(s["messages"].as_array().unwrap().is_empty());
    assert_eq!(s["revision"], 9);
}

#[test]
fn forget_agent_drops_state_and_reload_reads_storage() {
    let mut rt = runtime();
    rt.ensure_snapshot("ag", Some("th-1")).unwrap();
    rt.forget_agent("ag");
    assert!(rt.loaded_snapshot("ag").is_none());
    rt.ensure_snapshot("ag", Some("th-1")).unwrap();
    assert_eq!(rt.store.reads, 2);
}

#[test]
fn forgotten_thread_is_never_registered_or_emitted() {
    let mut rt = runtime();
    rt.register_execution_thread("ag", "side-1").unwrap();
    assert!(rt.is_execution_thread(Some("side-1")));
    rt.forget_execution_thread("side-1");
    rt.register_execution_thread("ag", "side-1").unwrap();
    assert!(!rt.is_execution_thread(Some("side-1")));
    let mut snap = json!({"agentId": "ag", "threadId": "side-1", "activeTurnId": null, "revision": 0, "messages": []});
    rt.emit_detached(&mut snap, None, None).unwrap();
    assert!(rt.take_events().is_empty());
}

#[test]
fn transaction_commit_and_rollback() {
    let mut rt = runtime();
    let tx = rt.begin_transaction("ag", None).unwrap();
    assert_eq!(tx.thread_id, "th-1");
    rt.end_transaction(tx, true).unwrap();
    assert_eq!(rt.store.tx_log, ["begin", "commit"]);
    assert_eq!(rt.take_events().len(), 1);
    let tx = rt.begin_transaction("ag", None).unwrap();
    rt.end_transaction(tx, false).unwrap();
    assert_eq!(rt.store.tx_log, ["begin", "commit", "begin", "rollback"]);
    assert!(rt.take_events().is_empty());
}

#[test]
fn nested_transaction_commit_effects_wait_for_the_outer_one() {
    let mut rt = runtime();
    let outer = rt.begin_transaction("ag", None).unwrap();
    let inner = rt.begin_transaction("ag", None).unwrap();
    rt.end_transaction(inner, true).unwrap();
    assert!(rt.take_events().is_empty(), "nothing is published before the outer commit");
    assert_eq!(rt.store.tx_log, ["begin"]);
    rt.end_transaction(outer, true).unwrap();
    assert_eq!(rt.store.tx_log, ["begin", "commit"]);
    assert_eq!(rt.take_events().len(), 2, "the queued inner publish, then the outer one");
}

#[test]
fn nested_commit_is_dropped_when_the_outer_transaction_rolls_back() {
    let mut rt = runtime();
    let outer = rt.begin_transaction("ag", None).unwrap();
    let inner = rt.begin_transaction("ag", None).unwrap();
    rt.end_transaction(inner, true).unwrap();
    rt.end_transaction(outer, false).unwrap();
    assert_eq!(rt.store.tx_log, ["begin", "rollback"]);
    assert!(rt.take_events().is_empty());
}
