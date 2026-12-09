//! Replays `tests/fixtures/routine-scheduler.json`: the real `RoutineScheduler.processDue` (and `enqueueRun`) on a real
//! SQLite database. The fake ports return the recorded results in order and log every call in the recorded shape;
//! the whole log must equal the TypeScript one.
use codebot_runtime::routine_scheduler::{AgentRef, DueRoutine, RoutinePorts, Res, process_due};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

struct Fake {
    log: Rc<RefCell<Vec<Value>>>,
    returns: HashMap<String, VecDeque<Value>>,
    collapses: Vec<Value>,
    excluded: Vec<String>,
    mode: String,
    restarts: usize,
}

impl Fake {
    fn pop(&mut self, kind: &str, args: Value) -> Res<Value> {
        let entry = self.returns.get_mut(kind).and_then(VecDeque::pop_front).unwrap_or_else(|| panic!("unexpected {kind} call {args}"));
        let mut logged = json!({ "k": kind, "args": args });
        let result = if let Some(threw) = entry.get("threw") {
            logged["threw"] = threw.clone();
            Err(threw.as_str().unwrap().to_string())
        } else {
            logged["ret"] = entry["ret"].clone();
            Ok(entry["ret"].clone())
        };
        self.log.borrow_mut().push(logged);
        result
    }
    fn simple(&mut self, kind: &str, args: Value) -> Value {
        let entry = self.returns.get_mut(kind).and_then(VecDeque::pop_front).unwrap_or_else(|| panic!("unexpected {kind} call"));
        let mut logged = args;
        logged["k"] = json!(kind);
        logged["ret"] = entry["ret"].clone();
        self.log.borrow_mut().push(logged);
        entry["ret"].clone()
    }
    fn push(&mut self, entry: Value) {
        self.log.borrow_mut().push(entry);
    }
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

impl RoutinePorts for Fake {
    fn due(&mut self, now_iso: &str, excluded: &[String]) -> Res<Vec<DueRoutine>> {
        let v = self.pop("due", json!([now_iso, excluded]))?;
        Ok(v.as_array()
            .unwrap()
            .iter()
            .map(|d| DueRoutine { routine: d["routine"].clone(), trigger_id: s(&d["triggerId"]).into(), next_run_at: s(&d["nextRunAt"]).into() })
            .collect())
    }
    fn get(&mut self, agent_id: &str, routine_id: &str) -> Res<Option<Value>> {
        Ok(Some(self.pop("get", json!([agent_id, routine_id]))?).filter(|v| !v.is_null()))
    }
    fn get_record(&mut self, agent_id: &str, routine_id: &str) -> Res<Option<Value>> {
        Ok(Some(self.pop("getRecord", json!([agent_id, routine_id]))?).filter(|v| !v.is_null()))
    }
    fn active_runs(&mut self, agent_id: &str, routine_id: &str) -> Res<Vec<Value>> {
        Ok(self.pop("activeRuns", json!([agent_id, routine_id]))?.as_array().unwrap().clone())
    }
    fn list_runs(&mut self, agent_id: &str, routine_id: &str) -> Res<Vec<Value>> {
        Ok(self.pop("listRuns", json!([agent_id, routine_id]))?.as_array().unwrap().clone())
    }
    fn create_run(&mut self, routine: &Value, trigger_id: &str, start: &str, scheduled_for: &str) -> Res<Value> {
        self.pop("createRun", json!([routine, trigger_id, start, scheduled_for]))
    }
    fn complete_trigger(&mut self, routine_id: &str, trigger_id: &str, now_iso: &str) -> Res<()> {
        self.pop("completeTrigger", json!([routine_id, trigger_id, now_iso])).map(|_| ())
    }
    fn advance_trigger(&mut self, routine_id: &str, trigger_id: &str, next_run_at: &str) -> Res<()> {
        self.pop("advanceTrigger", json!([routine_id, trigger_id, next_run_at])).map(|_| ())
    }
    fn skip_occurrences(&mut self, routine: &Value, due: &str, scheduled_for: &str, next_run_at: &str, reason: &str) -> Res<()> {
        self.pop("skipOccurrences", json!([routine, due, scheduled_for, next_run_at, reason])).map(|_| ())
    }
    fn update_run_status(&mut self, run_id: &str, status: &str, error: Option<&str>) -> Res<Value> {
        self.pop("updateRunStatus", json!([run_id, status, error]))
    }
    fn attach_delivery(&mut self, run_id: &str, delivery_id: &str) -> Res<Value> {
        self.pop("attachDelivery", json!([run_id, delivery_id]))
    }
    fn collapse_missed(&mut self, schedule: &Value, timezone: &str, from: &str, _now: &str) -> Res<(String, String)> {
        let c = self.collapses.iter().find(|c| c["schedule"] == *schedule && c["timezone"] == timezone && c["from"] == from).unwrap_or_else(|| panic!("no collapse for {schedule} {from}"));
        match c.get("error") {
            Some(e) => Err(s(e).to_string()),
            None => Ok((s(&c["scheduledFor"]).into(), s(&c["nextRunAt"]).into())),
        }
    }
    fn excluded_agents(&self) -> Vec<String> {
        self.excluded.clone()
    }
    fn usage_limited(&mut self, agent_id: &str) -> bool {
        self.simple("usageLimited", json!({ "agentId": agent_id })).as_bool().unwrap()
    }
    fn delivery_status(&mut self, delivery_id: &str) -> Option<String> {
        self.simple("deliveryStatus", json!({ "id": delivery_id })).as_str().map(str::to_string)
    }
    fn emit_error(&mut self, code: &str, error: &str, agent_id: Option<&str>) {
        self.push(json!({ "k": "error", "code": code, "message": error, "agentId": agent_id }));
    }
    fn state_changed(&mut self, agent_id: &str) {
        self.push(json!({ "k": "changed", "agentId": agent_id }));
    }
    fn emit_queue(&mut self, _agent_id: &str) {}
    fn record_restart_activity(&mut self) {
        self.restarts += 1;
    }
    fn prepare_delivery(&mut self, agent_id: &str) -> Res<()> {
        self.push(json!({ "k": "prepare", "ids": [agent_id] }));
        if self.mode == "prepare-fail" { Err("prepare failed".into()) } else { Ok(()) }
    }
    fn validate_recipient(&mut self) -> Res<()> {
        if self.mode == "validate-fail" { Err("validate failed".into()) } else { Ok(()) }
    }
    fn get_or_create_agent(&mut self, agent_id: &str) -> Res<AgentRef> {
        Ok(AgentRef { id: agent_id.into(), thread_id: format!("t-{agent_id}") })
    }
    fn wait_thread(&mut self, _agent_id: &str, _wait_id: &str) -> Option<String> {
        None
    }
    fn routine_thread(&mut self, _agent_id: &str, _routine_id: &str, _routine_name: &str) -> Option<String> {
        None
    }
    fn enqueue(&mut self, payload: &Value) -> Res<Option<String>> {
        let entry = self.returns.get_mut("enqueue").and_then(VecDeque::pop_front).expect("unexpected enqueue");
        let mut logged = json!({ "k": "enqueue", "input": payload });
        let result = if self.mode == "deliver-fail" {
            Err("enqueue failed".to_string())
        } else {
            logged["ret"] = entry["ret"].clone();
            Ok(entry["ret"].as_str().map(str::to_string))
        };
        self.push(logged);
        result
    }
    fn cancel_now(&mut self, agent_id: &str, delivery_id: &str) {
        self.push(json!({ "k": "cancelNow", "agentId": agent_id, "id": delivery_id }));
    }
    fn append_run_transition(&mut self, _run: &Value, _updated: &Value, _status: &str) -> Res<()> {
        Ok(())
    }
    fn finish_queued(&mut self, _run: &Value, _agent: &AgentRef, _thread: Option<&str>, _delivery_id: &str, _wait_id: Option<&str>) -> Res<()> {
        Ok(())
    }
}

#[test]
fn process_due_matches_ts() {
    let path = format!("{}/tests/fixtures/routine-scheduler.json", env!("CARGO_MANIFEST_DIR"));
    let scenarios: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut totals = HashMap::<String, usize>::new();
    for (n, sc) in scenarios.iter().enumerate() {
        let recorded = sc["log"].as_array().unwrap();
        let mut returns: HashMap<String, VecDeque<Value>> = HashMap::new();
        for e in recorded {
            let k = s(&e["k"]);
            if !matches!(k, "active" | "changed" | "error" | "prepare" | "cancelNow") {
                returns.entry(k.to_string()).or_default().push_back(e.clone());
            }
            *totals.entry(k.to_string()).or_default() += 1;
        }
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut fake = Fake {
            log: log.clone(),
            returns,
            collapses: sc["collapses"].as_array().unwrap().clone(),
            excluded: sc["excluded"].as_array().unwrap().iter().map(|v| s(v).to_string()).collect(),
            mode: s(&sc["mode"]).to_string(),
            restarts: 0,
        };
        let after = sc["activeAfter"].as_u64();
        let mut calls = 0u64;
        let active_log = log.clone();
        process_due(&mut fake, sc["now"].as_f64().unwrap(), &mut || {
            let ok = after.is_none_or(|a| calls < a);
            calls += 1;
            active_log.borrow_mut().push(json!({ "k": "active", "ret": ok }));
            ok
        });
        let got = log.borrow().clone();
        for (i, (g, r)) in got.iter().zip(recorded.iter()).enumerate() {
            assert_eq!(g, r, "scenario {n} entry {i}");
        }
        assert_eq!(got.len(), recorded.len(), "scenario {n} length");
        assert_eq!(fake.restarts as u64, sc["restarts"].as_u64().unwrap(), "scenario {n} restart activity");
    }
    for kind in ["createRun", "skipOccurrences", "completeTrigger", "updateRunStatus", "attachDelivery", "cancelNow", "listRuns", "error"] {
        assert!(totals.get(kind).copied().unwrap_or(0) > 0, "no {kind} case");
    }
}
