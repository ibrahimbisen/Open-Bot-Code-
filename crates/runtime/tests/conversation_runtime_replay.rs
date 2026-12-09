//! Replays `tests/fixtures/conversation-runtime.json`: random operation sequences recorded from the REAL TS
//! `ConversationRuntime` (change detection and signatures, ensure/set snapshot, forgetDeletedMessage, forgetAgent,
//! execution and side threads, nested transactions) against an in-memory store that mirrors the recorder's store.
//! Each step compares the result, the store calls, the published events and a probe of the whole state.
use codebot_runtime::conversation_runtime::*;
use codebot_runtime::snapshot_cache::TS_LIMITS;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

#[derive(Clone, Default)]
struct Thread {
    revision: i64,
    active: Value,
    messages: Vec<Value>,
}

#[derive(Clone, Default)]
struct Data {
    threads: HashMap<String, Thread>,
    deleted: HashMap<String, Vec<String>>,
}

#[derive(Default)]
struct Db {
    data: Data,
    agents: HashMap<String, (Option<String>, String)>,
    stack: Vec<Data>,
    calls: Vec<Value>,
}

fn ids(list: &[Value]) -> Vec<Value> {
    list.iter().map(|m| m["id"].clone()).collect()
}

impl ConversationStore for Db {
    fn agent(&mut self, id: &str) -> Option<AgentThreadInfo> {
        self.agents.get(id).map(|(t, u)| AgentThreadInfo { thread_id: t.clone(), updated_at: u.clone() })
    }
    fn owns_thread(&mut self, t: &str) -> bool {
        self.agents.values().any(|(th, _)| th.as_deref() == Some(t))
    }
    fn ensure_thread_id_now(&mut self, id: &str) -> Res<String> {
        self.calls.push(json!({"k": "ensureThread", "agent": id}));
        let a = self.agents.get_mut(id).ok_or("no agent")?;
        Ok(a.0.get_or_insert_with(|| format!("th-{id}")).clone())
    }
    fn restore_thread_identity(&mut self, id: &str, t: Option<&str>, updated: &str) -> Res<()> {
        self.calls.push(json!({"k": "restore", "agent": id, "thread": t}));
        let a = self.agents.get_mut(id).ok_or("no agent")?;
        *a = (t.map(str::to_string), updated.to_string());
        Ok(())
    }
    fn read_conversation_page_latest(&mut self, agent: &str, t: Option<&str>, _l: usize) -> Res<Value> {
        self.calls.push(json!({"k": "read", "agent": agent, "thread": t}));
        let th = match t {
            Some(t) => self.data.threads.entry(t.to_string()).or_default().clone(),
            None => Thread { active: Value::Null, ..Default::default() },
        };
        let from = th.messages.len().saturating_sub(100);
        Ok(json!({"agentId": agent, "threadId": t, "activeTurnId": th.active, "revision": th.revision, "messages": th.messages[from..]}))
    }
    fn deleted_conversation_message_ids(&mut self, t: &str) -> Res<Vec<String>> {
        self.calls.push(json!({"k": "deleted", "thread": t}));
        Ok(self.data.deleted.get(t).cloned().unwrap_or_default())
    }
    fn changed_conversation_messages(&mut self, t: &str, ms: &[Value]) -> Res<Vec<Value>> {
        let stored = self.data.threads.entry(t.to_string()).or_default().messages.clone();
        let ret: Vec<Value> = ms.iter().filter(|m| stored.iter().find(|x| x["id"] == m["id"]).is_none_or(|old| old != *m)).cloned().collect();
        self.calls.push(json!({"k": "changed", "thread": t, "ids": ids(ms), "ret": ids(&ret)}));
        Ok(ret)
    }
    fn persist_conversation_changes(&mut self, i: &Value) -> Res<i64> {
        let thread = i["threadId"].as_str().unwrap().to_string();
        let t = self.data.threads.entry(thread.clone()).or_default();
        for m in i["changedMessages"].as_array().unwrap() {
            match t.messages.iter().position(|x| x["id"] == m["id"]) {
                Some(at) => t.messages[at] = m.clone(),
                None => t.messages.push(m.clone()),
            }
        }
        let removed: Vec<&Value> = i["removedMessageIds"].as_array().unwrap().iter().collect();
        t.messages.retain(|m| !removed.contains(&&m["id"]));
        t.active = i["activeTurnId"].clone();
        t.revision += 1;
        let rev = t.revision;
        self.calls.push(json!({"k": "persist", "agent": i["agentId"], "thread": thread, "active": i["activeTurnId"], "changed": ids(i["changedMessages"].as_array().unwrap()), "removed": i["removedMessageIds"], "event": i["eventType"], "detail": i["detail"], "ret": rev}));
        Ok(rev)
    }
    fn persist_streaming_message(&mut self, i: &Value) -> Res<i64> {
        let snap = &i["snapshot"];
        let thread = snap["threadId"].as_str().unwrap().to_string();
        let t = self.data.threads.entry(thread.clone()).or_default();
        if let Some(m) = snap["messages"].as_array().unwrap().iter().find(|x| x["id"] == i["messageId"]) {
            match t.messages.iter().position(|x| x["id"] == i["messageId"]) {
                Some(at) => t.messages[at] = m.clone(),
                None => t.messages.push(m.clone()),
            }
        }
        t.active = snap["activeTurnId"].clone();
        t.revision += 1;
        let rev = t.revision;
        self.calls.push(json!({"k": "stream", "thread": thread, "id": i["messageId"], "event": i["eventType"], "detail": i["detail"], "ret": rev}));
        Ok(rev)
    }
    fn in_transaction(&mut self) -> bool {
        !self.stack.is_empty()
    }
    fn begin_transaction(&mut self, _nested: bool) -> Res<()> {
        self.stack.push(self.data.clone());
        Ok(())
    }
    fn commit_transaction(&mut self, _nested: bool) -> Res<()> {
        self.stack.pop();
        Ok(())
    }
    fn rollback_transaction(&mut self, _nested: bool) {
        if let Some(back) = self.stack.pop() {
            self.data = back;
        }
    }
}

fn sum(s: Option<&Value>) -> Value {
    match s {
        None => Value::Null,
        Some(s) => json!({"g": s["agentId"], "t": s["threadId"], "a": s["activeTurnId"], "r": s["revision"], "m": s["messages"].as_array().unwrap().iter().map(|m| json!([m["id"], m["text"], m["status"]])).collect::<Vec<_>>()}),
    }
}

fn apply(snap: &mut Value, list: &Value) {
    let Some(list) = list.as_array() else { return };
    for m in list {
        let msgs = snap["messages"].as_array_mut().unwrap();
        match m["k"].as_str().unwrap() {
            "add" => msgs.push(m["msg"].clone()),
            "text" => {
                if let Some(x) = msgs.iter_mut().find(|y| y["id"] == m["id"]) {
                    x["text"] = m["text"].clone();
                }
            }
            "remove" => {
                if let Some(i) = msgs.iter().position(|y| y["id"] == m["id"]) {
                    msgs.remove(i);
                }
            }
            "active" => snap["activeTurnId"] = m["turn"].clone(),
            "status" => {
                if let Some(x) = msgs.iter_mut().find(|y| y["id"] == m["id"]) {
                    x["status"] = m["status"].clone();
                }
            }
            other => panic!("mutation {other}"),
        }
    }
}

fn target(v: &Value) -> Target {
    let id = v["id"].as_str().unwrap().to_string();
    if v["kind"] == "agent" { Target::Agent(id) } else { Target::Execution(id) }
}

fn loaded(rt: &ConversationRuntime<Db>, t: &Target) -> Option<Value> {
    match t {
        Target::Agent(id) => rt.loaded_snapshot(id).cloned(),
        Target::Execution(id) => rt.loaded_execution_snapshot(id).cloned(),
    }
}

fn run_tx(rt: &mut ConversationRuntime<Db>, spec: &Value) -> Result<(), String> {
    let agent = spec["agent"].as_str().unwrap();
    let side = if spec["kind"] == "thread" { spec["thread"].as_str() } else { None };
    let mut tx = rt.begin_transaction(agent, side)?;
    apply(&mut tx.snapshot, &spec["muts"]);
    if spec.get("inner").is_some() {
        let res = run_tx(rt, &spec["inner"]);
        if let Err(e) = res
            && spec["innerCaught"] != true
        {
            rt.end_transaction(tx, false)?;
            return Err(e);
        }
    }
    if spec["fail"] == true {
        rt.end_transaction(tx, false)?;
        return Err("boom".into());
    }
    rt.end_transaction(tx, true)
}

fn probe(rt: &mut ConversationRuntime<Db>) -> Value {
    let mut agents = Map::new();
    for a in ["a1", "a2", "a3"] {
        let threads = |v: Vec<Value>| Value::Array(v.iter().map(|s| s["threadId"].clone()).collect());
        agents.insert(a.into(), json!({
            "s": sum(rt.loaded_snapshot(a)),
            "pub": rt.has_published_conversation(a),
            "w": rt.working_snapshot(a).map_or(Value::Null, |s| s["threadId"].clone()),
            "any": rt.any_working_snapshot(a).map_or(Value::Null, |s| s["threadId"].clone()),
            "task": threads(rt.working_task_snapshots(a)),
            "chan": threads(rt.working_channel_snapshots(a)),
        }));
    }
    let mut exec = Map::new();
    for t in ["x1", "x2", "x3"] {
        exec.insert(t.into(), json!({"s": sum(rt.loaded_execution_snapshot(t)), "is": rt.is_execution_thread(Some(t)), "task": rt.is_task_thread(Some(t)), "chan": rt.channel_for_thread(Some(t))}));
    }
    let db: Map<String, Value> = rt.store.data.threads.iter().map(|(k, v)| (k.clone(), json!([v.revision, v.active, ids(&v.messages)]))).collect();
    let identity: Map<String, Value> = ["a1", "a2", "a3"].iter().map(|a| (a.to_string(), json!(rt.store.agents[*a].0))).collect();
    json!({"agents": agents, "exec": exec, "db": db, "identity": identity})
}

fn step_args(rt: &mut ConversationRuntime<Db>, step: &Value) -> Result<Value, String> {
    let s = |k: &str| step[k].as_str().unwrap().to_string();
    Ok(match step["op"].as_str().unwrap() {
        "ensure" => sum(Some(&rt.ensure_snapshot(&s("agent"), step["thread"].as_str())?)),
        "snapshot" => sum(rt.snapshot(&s("agent"))?.as_ref()),
        op @ ("emitLive" | "emitFresh") => {
            let t = target(&step["target"]);
            let Some(live) = loaded(rt, &t) else { return Ok(json!("skip")) };
            let event = step["eventType"].as_str();
            if op == "emitFresh" {
                let mut fresh = live;
                apply(&mut fresh, &step["muts"]);
                rt.emit_detached(&mut fresh, event, None)?;
                sum(Some(&fresh))
            } else {
                rt.edit_snapshot(&t, |snap| apply(snap, &step["muts"]));
                rt.emit_conversation(&t, event, None)?;
                sum(loaded(rt, &t).as_ref())
            }
        }
        "emitReplaced" => {
            let t = target(&step["target"]);
            match loaded(rt, &t) {
                Some(live) if !live["messages"].as_array().unwrap().is_empty() => {
                    let id = s("messageId");
                    rt.edit_snapshot(&t, |snap| {
                        if let Some(m) = snap["messages"].as_array_mut().unwrap().iter_mut().find(|m| m["id"] == id.as_str()) {
                            m["text"] = step["text"].clone();
                        }
                    });
                    rt.emit_replaced_message(&t, &id, "message.delta")?;
                    sum(loaded(rt, &t).as_ref())
                }
                _ => json!("skip"),
            }
        }
        "set" => {
            rt.set_snapshot(&s("agent"), &step["snapshot"]);
            Value::Null
        }
        "register" => {
            match step["kind"].as_str().unwrap() {
                "task" => rt.register_task_thread(&s("agent"), &s("thread"))?,
                "channel" => rt.register_channel_thread(&s("agent"), &s("thread"), &s("channel"))?,
                _ => rt.register_execution_thread(&s("agent"), &s("thread"))?,
            }
            Value::Null
        }
        "forgetDeleted" => {
            let (thread, id) = (s("thread"), s("messageId"));
            if step["storeDelete"] == true {
                rt.store.data.deleted.entry(thread.clone()).or_default().push(id.clone());
                if let Some(t) = rt.store.data.threads.get_mut(&thread) {
                    t.messages.retain(|m| m["id"] != id.as_str());
                }
            }
            sum(rt.forget_deleted_message(&s("agent"), &thread, &id, step["revision"].as_i64().unwrap())?.as_ref())
        }
        "forgetAgent" => {
            rt.forget_agent(&s("agent"));
            Value::Null
        }
        "forgetThread" => {
            rt.forget_execution_thread(&s("thread"));
            Value::Null
        }
        "forgetHistory" => {
            rt.forget_deleted_history(&s("thread"));
            Value::Null
        }
        "evictIdle" => {
            rt.evict_idle_snapshots(step["now"].as_u64().unwrap());
            Value::Null
        }
        "remember" => {
            if let Some(live) = rt.loaded_snapshot(&s("agent")).cloned() {
                rt.remember_conversation_signature(&live);
            }
            Value::Null
        }
        "bind" => {
            rt.registry.bind_thread(&s("ext"), &s("agent"), Some(&s("public")));
            Value::Null
        }
        "tx" => {
            if let Err(e) = run_tx(rt, &step["spec"]) {
                assert_eq!(Some(e.as_str()), step["spec"]["err"].as_str(), "transaction error");
            } else {
                assert!(step["spec"].get("err").is_none(), "expected an error: {}", step["spec"]["err"]);
            }
            Value::Null
        }
        other => panic!("op {other}"),
    })
}

#[test]
fn matches_ts_conversation_runtime() {
    let path = format!("{}/tests/fixtures/conversation-runtime.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for (n, sc) in all["scenarios"].as_array().unwrap().iter().enumerate() {
        let mut db = Db::default();
        for (id, a) in sc["setup"]["agents"].as_object().unwrap() {
            db.agents.insert(id.clone(), (a["threadId"].as_str().map(str::to_string), a["updatedAt"].as_str().unwrap().to_string()));
        }
        for (id, t) in sc["setup"]["threads"].as_object().unwrap() {
            db.data.threads.insert(id.clone(), Thread { revision: t["revision"].as_i64().unwrap(), active: t["activeTurnId"].clone(), messages: t["messages"].as_array().unwrap().clone() });
        }
        for (id, d) in sc["setup"]["deleted"].as_object().unwrap() {
            db.data.deleted.insert(id.clone(), d.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect());
        }
        let mut rt = ConversationRuntime::new(db, TS_LIMITS);
        for (i, step) in sc["steps"].as_array().unwrap().iter().enumerate() {
            let at = format!("scenario {n} step {i} ({})", step["op"]);
            rt.set_now(step["clock"].as_u64().unwrap());
            let result = match step_args(&mut rt, step) {
                Ok(v) => v,
                Err(e) => json!({"err": e}),
            };
            assert_eq!(result, step["result"], "{at}: result");
            assert_eq!(Value::Array(std::mem::take(&mut rt.store.calls)), step["calls"], "{at}: store calls");
            let events: Vec<Value> = rt.take_events().iter().map(|e| json!({"type": e["type"], "s": sum(Some(&e["snapshot"]))})).collect();
            assert_eq!(Value::Array(events), step["events"], "{at}: events");
            assert_eq!(probe(&mut rt), step["probe"], "{at}: probe");
        }
    }
}
