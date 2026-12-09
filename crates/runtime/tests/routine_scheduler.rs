//! Replays `tests/fixtures/routine-scheduler.json`: the real `RoutineScheduler` (`processDue`, `reconcileDelivery`,
//! `resumePendingRuns`, `stopRun` with `interruptRuns`, `create`, `update`) on a real SQLite database. The fake ports
//! return the recorded results in order and log every call in the recorded shape; the whole log must equal the TS one.
use codebot_runtime::routine_extras::{DeleteOptions, delete_routine, duplicate, enqueue_handoff, mark_needs_attention, mark_running_for_turn, pause_for_agents_hidden_before_work, run_with_payload, runs_turn, test_routine};
use codebot_runtime::routine_ops::{MutationOptions, create, import_runs, receive_webhook, reconcile_delivery, resume_pending_runs, save_record, skip_missed, stop_run, update};
use codebot_runtime::redaction::Redactor;
use codebot_runtime::routine_tools::{INPUT_ERROR, handle_tool};
use codebot_runtime::routine_scheduler::{AgentRef, ConversationTx, DeliveryInfo, DueRoutine, Res, RoutinePorts, process_due};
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
    no_thread_id: bool,
    restarts: usize,
    ids: VecDeque<String>,
    times: VecDeque<String>,
    deleting: Vec<String>,
    schedule: Value,
    webhook_writer: bool,
}

/// Kinds that are only logged (the TS fakes return nothing and cannot fail).
const LOG_ONLY: [&str; 12] = ["restoreMailbox", "routineDeleted", "agentsChanged", "active", "changed", "error", "prepare", "cancelNow", "emitQueue", "scheduleDrain", "endTx", "arm"];

impl Fake {
    fn entry(&mut self, kind: &str) -> Value {
        self.returns.get_mut(kind).and_then(VecDeque::pop_front).unwrap_or_else(|| panic!("unexpected {kind} call"))
    }
    /// Store-shaped call: `{k, args, ret | threw}`.
    fn store(&mut self, kind: &str, args: Value) -> Res<Value> {
        let entry = self.entry(kind);
        let mut logged = json!({ "k": kind, "args": args });
        let result = if let Some(threw) = entry.get("threw") {
            logged["threw"] = threw.clone();
            if entry["input"] == true {
                logged["input"] = json!(true);
            }
            Err(format!("{}{}", if entry["input"] == true { INPUT_ERROR } else { "" }, threw.as_str().unwrap()))
        } else {
            logged["ret"] = entry["ret"].clone();
            Ok(entry["ret"].clone())
        };
        self.push(logged);
        result
    }
    /// Field-shaped call: `{k, ...fields, ret?, threw?}`.
    fn fields(&mut self, kind: &str, fields: Value) -> Res<Value> {
        let entry = self.entry(kind);
        let mut logged = fields;
        logged["k"] = json!(kind);
        let result = if let Some(threw) = entry.get("threw") {
            logged["threw"] = threw.clone();
            if entry["input"] == true {
                logged["input"] = json!(true);
            }
            Err(format!("{}{}", if entry["input"] == true { INPUT_ERROR } else { "" }, threw.as_str().unwrap()))
        } else {
            if let Some(ret) = entry.get("ret") {
                logged["ret"] = ret.clone();
            }
            Ok(entry.get("ret").cloned().unwrap_or(Value::Null))
        };
        self.push(logged);
        result
    }
    fn push(&mut self, entry: Value) {
        self.log.borrow_mut().push(entry);
    }
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn opt(v: Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

impl RoutinePorts for Fake {
    fn due(&mut self, now_iso: &str, excluded: &[String]) -> Res<Vec<DueRoutine>> {
        let v = self.store("due", json!([now_iso, excluded]))?;
        Ok(v.as_array().unwrap().iter().map(|d| DueRoutine { routine: d["routine"].clone(), trigger_id: s(&d["triggerId"]).into(), next_run_at: s(&d["nextRunAt"]).into() }).collect())
    }
    fn get(&mut self, agent_id: &str, routine_id: &str) -> Res<Option<Value>> {
        Ok(Some(self.store("get", json!([agent_id, routine_id]))?).filter(|v| !v.is_null()))
    }
    fn get_record(&mut self, agent_id: &str, routine_id: &str) -> Res<Option<Value>> {
        Ok(Some(self.store("getRecord", json!([agent_id, routine_id]))?).filter(|v| !v.is_null()))
    }
    fn active_runs(&mut self, agent_id: &str, routine_id: &str) -> Res<Vec<Value>> {
        Ok(self.store("activeRuns", json!([agent_id, routine_id]))?.as_array().unwrap().clone())
    }
    fn list_runs(&mut self, agent_id: &str, routine_id: &str) -> Res<Vec<Value>> {
        Ok(self.store("listRuns", json!([agent_id, routine_id]))?.as_array().unwrap().clone())
    }
    fn create_run(&mut self, routine: &Value, trigger_id: Option<&str>, start: &str, scheduled_for: &str) -> Res<Value> {
        self.store("createRun", json!([routine, trigger_id, start, scheduled_for]))
    }
    fn complete_trigger(&mut self, routine_id: &str, trigger_id: &str, now_iso: &str) -> Res<()> {
        self.store("completeTrigger", json!([routine_id, trigger_id, now_iso])).map(|_| ())
    }
    fn advance_trigger(&mut self, routine_id: &str, trigger_id: &str, next_run_at: &str) -> Res<()> {
        self.store("advanceTrigger", json!([routine_id, trigger_id, next_run_at])).map(|_| ())
    }
    fn skip_occurrences(&mut self, routine: &Value, due: &str, scheduled_for: &str, next_run_at: &str, reason: &str) -> Res<()> {
        self.store("skipOccurrences", json!([routine, due, scheduled_for, next_run_at, reason])).map(|_| ())
    }
    fn update_run_status(&mut self, run_id: &str, status: &str, error: Option<&str>) -> Res<Value> {
        self.store("updateRunStatus", json!([run_id, status, error]))
    }
    fn attach_delivery(&mut self, run_id: &str, delivery_id: &str) -> Res<Value> {
        self.store("attachDelivery", json!([run_id, delivery_id]))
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
        self.fields("usageLimited", json!({ "agentId": agent_id })).unwrap().as_bool().unwrap()
    }
    fn delivery(&mut self, delivery_id: &str) -> Option<DeliveryInfo> {
        let ret = self.fields("delivery", json!({ "id": delivery_id })).unwrap();
        (!ret.is_null()).then(|| DeliveryInfo { status: s(&ret["status"]).into(), turn_id: opt(ret["turnId"].clone()), sender_kind: opt(ret["sender"]["kind"].clone()), sender_routine_id: opt(ret["sender"]["routineId"].clone()) })
    }
    fn emit_error(&mut self, code: &str, error: &str, agent_id: Option<&str>) {
        self.push(json!({ "k": "error", "code": code, "message": error.strip_prefix(INPUT_ERROR).unwrap_or(error), "agentId": agent_id }));
    }
    fn state_changed(&mut self, agent_id: &str) {
        self.push(json!({ "k": "changed", "agentId": agent_id }));
    }
    fn emit_queue(&mut self, agent_id: &str) {
        self.push(json!({ "k": "emitQueue", "agentId": agent_id }));
    }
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
        Ok(AgentRef { id: agent_id.into(), thread_id: if self.no_thread_id { None } else { Some(format!("t-{agent_id}")) } })
    }
    fn wait_thread(&mut self, agent_id: &str, task_id: &str) -> Option<String> {
        let ret = self.fields("waitThread", json!({ "agentId": agent_id, "taskId": task_id })).unwrap();
        opt(ret["taskId"].clone())
    }
    fn side_thread_of_wait(&mut self, agent_id: &str, wait_id: &str) -> Option<String> {
        opt(self.fields("sideThread", json!({ "agentId": agent_id, "waitId": wait_id })).unwrap())
    }
    fn routine_thread(&mut self, agent_id: &str, _routine_id: &str, routine_name: &str) -> Option<String> {
        let ret = self.fields("routineThread", json!({ "agentId": agent_id, "routineName": routine_name })).unwrap();
        opt(ret["taskId"].clone())
    }
    fn enqueue(&mut self, payload: &Value) -> Res<Option<String>> {
        let entry = self.entry("enqueue");
        let mut logged = json!({ "k": "enqueue", "input": payload });
        let failing = self.mode == "deliver-fail" || (entry.get("ret").is_none() && entry.get("threw").is_none());
        let result = if failing {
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
    fn deletion_in_progress(&mut self, agent_id: &str) -> bool {
        self.deleting.iter().any(|a| a == agent_id)
    }
    fn deletion_set(&mut self, agent_id: &str, deleting: bool) {
        self.deleting.retain(|a| a != agent_id);
        if deleting {
            self.deleting.push(agent_id.to_string());
        }
    }
    fn queued_delivery_ids(&mut self, agent_id: &str) -> Vec<String> {
        self.fields("queuedIds", json!({ "agentId": agent_id })).unwrap().as_array().unwrap().iter().map(|v| s(v).to_string()).collect()
    }
    fn restore_mailbox_state(&mut self) {
        self.push(json!({ "k": "restoreMailbox" }));
    }
    fn routine_deleted(&mut self, agent_id: &str, routine_id: &str) -> Res<()> {
        self.push(json!({ "k": "routineDeleted", "agentId": agent_id, "routineId": routine_id }));
        Ok(())
    }
    fn routine_delete(&mut self, agent_id: &str, routine_id: &str) -> Res<()> {
        self.store("delete", json!([agent_id, routine_id])).map(|_| ())
    }
    fn begin_db_tx(&mut self) -> Res<()> {
        Ok(())
    }
    fn end_db_tx(&mut self, _ok: bool) {}
    fn list_routines(&mut self, agent_id: &str) -> Res<Vec<Value>> {
        Ok(self.store("list", json!([agent_id]))?.as_array().unwrap().clone())
    }
    fn list_records(&mut self, agent_id: &str) -> Res<Vec<Value>> {
        Ok(self.store("listRecords", json!([agent_id]))?.as_array().unwrap().clone())
    }
    fn latest_run(&mut self, agent_id: &str, routine_id: &str) -> Res<Vec<Value>> {
        Ok(self.store("listRuns", json!([agent_id, routine_id, 1, true]))?.as_array().unwrap().clone())
    }
    fn queue_hold(&mut self, agent_id: &str, _delivery_id: &str) -> Option<String> {
        opt(self.fields("queueHold", json!({ "agentId": agent_id })).unwrap())
    }
    fn redact_text(&mut self, text: &str) -> String {
        Redactor::new().redact_text(text)
    }
    fn turn_sender_timezone(&mut self, agent_id: &str, turn_id: &str) -> Option<String> {
        opt(self.fields("turnTimezone", json!({ "agentId": agent_id, "turnId": turn_id })).unwrap())
    }
    fn default_timezone(&mut self) -> String {
        "UTC".into()
    }
    fn has_webhook_writer(&mut self) -> bool {
        self.webhook_writer
    }
    fn webhook_save(&mut self, input: &Value) -> Res<Value> {
        self.fields("webhookSave", json!({ "input": input }))
    }
    fn webhook_delete(&mut self, agent_id: &str, routine_id: &str) -> Res<()> {
        self.fields("webhookDelete", json!({ "agentId": agent_id, "routineId": routine_id })).map(|_| ())
    }
    fn tool_schedule(&mut self, _value: Option<&Value>) -> Res<Value> {
        match self.schedule.get("err") {
            Some(e) => Err(format!("{INPUT_ERROR}{}", s(e))),
            None => Ok(self.schedule["ok"].clone()),
        }
    }
    fn public_thread_id(&mut self, agent_id: &str, thread_id: &str) -> String {
        s(&self.fields("publicThread", json!({ "agentId": agent_id, "threadId": thread_id })).unwrap()).to_string()
    }
    fn is_task_thread(&mut self, thread_id: &str) -> bool {
        self.fields("isTaskThread", json!({ "threadId": thread_id })).unwrap().as_bool().unwrap()
    }
    fn delivery_for_turn(&mut self, turn_id: &str) -> Option<(String, String)> {
        let ret = self.fields("deliveryByTurn", json!({ "turnId": turn_id })).unwrap();
        (!ret.is_null()).then(|| (s(&ret["id"]).to_string(), s(&ret["kind"]).to_string()))
    }
    fn duplicate(&mut self, source: &str, target: &str, now_iso: &str) -> Res<Value> {
        self.store("duplicate", json!([source, target, now_iso]))
    }
    fn pause_hidden(&mut self, agent_ids: &[String]) -> Res<Vec<String>> {
        Ok(self.store("pauseForAgentsHiddenBeforeWork", json!([agent_ids]))?.as_array().unwrap().iter().map(|v| s(v).to_string()).collect())
    }
    fn hidden_agent_ids(&mut self) -> Vec<String> {
        let list = self.fields("listAgents", json!({})).unwrap();
        list.as_array().unwrap().iter().filter(|a| a.get("hiddenAt").is_some()).map(|a| s(&a["id"]).to_string()).collect()
    }
    fn find_agent(&mut self, agent_id: &str) -> Option<AgentRef> {
        let list = self.fields("listAgents", json!({})).unwrap();
        list.as_array().unwrap().iter().find(|a| s(&a["id"]) == agent_id).map(|a| AgentRef { id: s(&a["id"]).into(), thread_id: opt(a["threadId"].clone()) })
    }
    fn emit_agents_changed(&mut self) {
        self.fields("listAgents", json!({})).unwrap();
        self.push(json!({ "k": "agentsChanged" }));
    }
    fn run_for_delivery(&mut self, delivery_id: &str) -> Res<Option<Value>> {
        Ok(Some(self.store("runForDelivery", json!([delivery_id]))?).filter(|v| !v.is_null()))
    }
    fn pending_runs(&mut self) -> Res<Vec<Value>> {
        Ok(self.store("pendingRuns", json!([]))?.as_array().unwrap().clone())
    }
    fn routine_create(&mut self, input: &Value) -> Res<Value> {
        self.store("create", json!([input]))
    }
    fn routine_update(&mut self, input: &Value) -> Res<Value> {
        self.store("update", json!([input]))
    }
    fn save_record(&mut self, agent_id: &str, routine_id: Option<&str>, input: &Value) -> Res<Value> {
        self.store("saveRecord", json!([agent_id, routine_id, input]))
    }
    fn receive_webhook(&mut self, agent_id: &str, routine_id: &str, event: &Value) -> Res<Value> {
        self.store("receiveWebhook", json!([agent_id, routine_id, event]))
    }
    fn import_runs(&mut self, agent_id: &str, routine_id: &str, runs: &[Value]) -> Res<Vec<String>> {
        Ok(self.store("importRuns", json!([agent_id, routine_id, runs]))?.as_array().unwrap().iter().map(|v| s(v).to_string()).collect())
    }
    fn skip_missed(&mut self, now_iso: &str, held: Option<(&str, &str)>) -> Res<()> {
        let held = held.map(|(since, until)| json!({ "since": since, "until": until }));
        self.store("skipMissed", json!([now_iso, held])).map(|_| ())
    }
    fn has_next_queued(&mut self, agent_id: &str) -> bool {
        self.fields("nextQueued", json!({ "agentId": agent_id })).unwrap().as_bool().unwrap()
    }
    fn wake_for_run(&mut self, run: &Value, delivery_id: &str, wait_id: Option<&str>, task_id: Option<&str>) -> Res<Vec<(Option<String>, Vec<String>)>> {
        let ret = self.fields("wakeForRun", json!({ "run": run, "deliveryId": delivery_id, "waitId": wait_id, "taskId": task_id }))?;
        Ok(ret.as_array().unwrap().iter().map(|e| (opt(e[0].clone()), e[1].as_array().unwrap().iter().map(|w| s(w).to_string()).collect())).collect())
    }
    fn mark_woken(&mut self, agent_id: &str, wait_ids: &[String], woken_in: &str) -> Res<()> {
        self.fields("markWoken", json!({ "agentId": agent_id, "ids": wait_ids, "wokenIn": woken_in })).map(|_| ())
    }
    fn schedule_drain(&mut self, agent_id: &str) {
        self.push(json!({ "k": "scheduleDrain", "agentId": agent_id }));
    }
    fn await_drain(&mut self, agent_id: &str) -> Option<Res<()>> {
        let exists = self.fields("awaitDrain", json!({ "agentId": agent_id })).unwrap().as_bool().unwrap();
        exists.then_some(Ok(()))
    }
    fn interrupt(&mut self, agent_id: &str, turn_id: &str) -> Res<()> {
        self.fields("interrupt", json!({ "agentId": agent_id, "turnId": turn_id })).map(|_| ())
    }
    fn has_active_provider_session(&mut self, agent_id: &str) -> bool {
        self.fields("activeProviderSession", json!({ "agentId": agent_id })).unwrap().as_bool().unwrap()
    }
    fn arm(&mut self) {
        self.push(json!({ "k": "arm" }));
    }
    fn agent_known(&mut self, agent_id: &str) -> bool {
        self.fields("agentKnown", json!({ "id": agent_id })).unwrap().as_bool().unwrap()
    }
    fn has_routine_session(&mut self, agent_id: &str) -> bool {
        self.fields("hasRoutineSession", json!({ "agentId": agent_id })).unwrap().as_bool().unwrap()
    }
    fn ensure_snapshot(&mut self, agent_id: &str, thread_id: Option<&str>) -> Res<Value> {
        self.fields("ensureSnapshot", json!({ "agentId": agent_id, "threadId": thread_id }))
    }
    fn sync_mailbox_messages(&mut self, snapshot: &Value) -> Res<()> {
        self.fields("sync", json!({ "snapshot": snapshot })).map(|_| ())
    }
    fn emit_conversation(&mut self, snapshot: &Value, event: Option<(&str, Value)>) -> Res<()> {
        self.push(json!({ "k": "emitConversation", "snapshot": snapshot, "event": event.map(|(t, d)| json!([t, d])) }));
        Ok(())
    }
    fn begin_conversation_tx(&mut self, agent_id: &str, side_thread: Option<&str>) -> Res<ConversationTx> {
        let ret = self.fields("beginTx", json!({ "agentId": agent_id, "side": side_thread }))?;
        Ok(ConversationTx { thread_id: s(&ret["threadId"]).into(), snapshot: ret["snapshot"].clone() })
    }
    fn append_conversation_message(&mut self, input: &Value) -> Res<i64> {
        Ok(self.fields("appendMessage", json!({ "input": input }))?.as_i64().unwrap())
    }
    fn persist_conversation_changes(&mut self, input: &Value) -> Res<i64> {
        Ok(self.fields("persist", json!({ "input": input }))?.as_i64().unwrap())
    }
    fn end_conversation_tx(&mut self, _tx: ConversationTx, ok: bool) -> Res<()> {
        self.push(json!({ "k": "endTx", "ok": ok }));
        Ok(())
    }
    fn new_id(&mut self) -> String {
        self.ids.pop_front().expect("unexpected new id")
    }
    fn now_iso(&mut self) -> String {
        self.times.pop_front().expect("unexpected clock read")
    }
}

#[test]
fn scheduler_matches_ts() {
    let mut scenarios: Vec<Value> = vec![];
    for file in ["routine-scheduler.json", "routine-tools.json"] {
        let path = format!("{}/tests/fixtures/{file}", env!("CARGO_MANIFEST_DIR"));
        scenarios.extend(serde_json::from_str::<Vec<Value>>(&std::fs::read_to_string(path).unwrap()).unwrap());
    }
    let mut totals = HashMap::<String, usize>::new();
    for (n, sc) in scenarios.iter().enumerate() {
        let op = s(&sc["op"]);
        let recorded = sc["log"].as_array().unwrap();
        let mut returns: HashMap<String, VecDeque<Value>> = HashMap::new();
        let (mut ids, mut times) = (VecDeque::new(), VecDeque::new());
        for e in recorded {
            let k = s(&e["k"]);
            if !LOG_ONLY.contains(&k) && k != "result" {
                returns.entry(k.to_string()).or_default().push_back(e.clone());
            }
            if k == "createRun" && e["args"][1].is_null() {
                times.push_back(s(&e["args"][3]).to_string());
            }
            if k == "appendMessage" {
                ids.push_back(s(&e["input"]["message"]["id"]).to_string());
            }
            if k == "persist" {
                let list = e["input"]["changedMessages"].as_array().unwrap();
                for m in list {
                    ids.push_back(s(&m["id"]).to_string());
                }
                times.push_back(s(&list[list.len() - 1]["createdAt"]).to_string());
            }
            *totals.entry(k.to_string()).or_default() += 1;
        }
        let cfg = &sc["cfg"];
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut fake = Fake {
            log: log.clone(),
            returns,
            collapses: sc.get("collapses").and_then(Value::as_array).cloned().unwrap_or_default(),
            excluded: cfg["excluded"].as_array().unwrap().iter().map(|v| s(v).to_string()).collect(),
            mode: s(&cfg["mode"]).to_string(),
            no_thread_id: cfg["waitScenario"] == "no-thread-id",
            restarts: 0,
            ids,
            times,
            deleting: vec![],
            schedule: sc.get("schedule").cloned().unwrap_or(Value::Null),
            webhook_writer: cfg["webhook"] != false,
        };
        let result: Option<Res<Value>> = match op {
            "processDue" => {
                let after = cfg["activeAfter"].as_u64();
                let mut calls = 0u64;
                let active_log = log.clone();
                process_due(&mut fake, sc["now"].as_f64().unwrap(), &mut || {
                    let ok = after.is_none_or(|a| calls < a);
                    calls += 1;
                    active_log.borrow_mut().push(json!({ "k": "active", "ret": ok }));
                    ok
                });
                None
            }
            "reconcile" => Some(reconcile_delivery(&mut fake, &sc["delivery"]).map(|b| json!(b))),
            "resume" => Some(resume_pending_runs(&mut fake).map(|_| Value::Null)),
            "stop" => {
                let i = &sc["input"];
                Some(stop_run(&mut fake, s(&i["agentId"]), s(&i["routineId"]), s(&i["runId"])).map(|_| Value::Null))
            }
            "create" | "update" => {
                let o = &sc["options"];
                let options = MutationOptions { no_conversation_event: o["recordConversationEvent"] == false, turn_id: opt(o["turnId"].clone()), side_thread_id: opt(o["sideThreadId"].clone()) };
                Some(if op == "create" { create(&mut fake, &sc["input"], &options) } else { update(&mut fake, &sc["input"], &options) })
            }
            "save" => Some(save_record(&mut fake, s(&sc["agentId"]), sc["routineId"].as_str(), &sc["input"])),
            "webhook" => Some(receive_webhook(&mut fake, s(&sc["agentId"]), s(&sc["routineId"]), &sc["event"], false)),
            "import" => Some(import_runs(&mut fake, s(&sc["agentId"]), s(&sc["routineId"]), sc["runs"].as_array().unwrap()).map(|ids| json!(ids))),
            "skipMissed" => {
                let held = sc["held"].as_object().map(|h| (s(&h["since"]).to_string(), s(&h["until"]).to_string()));
                Some(skip_missed(&mut fake, s(&sc["now"]), held.as_ref().map(|(a, b)| (a.as_str(), b.as_str()))).map(|_| Value::Null))
            }
            "markNeedsAttention" => Some(mark_needs_attention(&mut fake, sc["turnId"].as_str()).map(|_| Value::Null)),
            "markRunningForTurn" => Some(mark_running_for_turn(&mut fake, sc["turnId"].as_str()).map(|_| Value::Null)),
            "runsTurn" => Some(Ok(json!(sc["turnId"].as_str().is_some_and(|t| runs_turn(&mut fake, t))))),
            "test" => Some(test_routine(&mut fake, s(&sc["agentId"]), s(&sc["routineId"]), sc["access"]["webhook"] == true)),
            "runWithPayload" => Some(run_with_payload(&mut fake, s(&sc["agentId"]), s(&sc["routineId"]), s(&sc["payload"]), s(&sc["source"]), sc["waitId"].as_str())),
            "duplicate" => Some(duplicate(&mut fake, s(&sc["source"]), s(&sc["target"]), s(&sc["now"]))),
            "pauseHidden" => Some(pause_for_agents_hidden_before_work(&mut fake).map(|n| json!(n))),
            "delete" => {
                let o = &sc["options"];
                let options = DeleteOptions { no_conversation_event: o["recordConversationEvent"] == false, turn_id: opt(o["turnId"].clone()), webhook: o["webhook"] == true };
                Some(delete_routine(&mut fake, s(&sc["agentId"]), s(&sc["routineId"]), &options).map(|_| Value::Null))
            }
            "handleTool" => Some(handle_tool(&mut fake, &sc["params"], s(&sc["sender"]), sc["byPerson"] == true).map(|v| v.unwrap_or(Value::Null))),
            "handoff" => {
                let i = &sc["input"];
                let paths: Vec<String> = i["sourcePaths"].as_array().map(|a| a.iter().map(|v| s(v).to_string()).collect()).unwrap_or_default();
                Some(enqueue_handoff(&mut fake, &i["run"], s(&i["agentId"]), s(&i["text"]), &paths, s(&i["idempotencyKey"])).map(Value::String))
            }
            other => panic!("unknown op {other}"),
        };
        if let Some(result) = result {
            let entry = match result {
                Ok(v) => json!({ "k": "result", "ret": v }),
                Err(e) => json!({ "k": "result", "threw": e.strip_prefix(INPUT_ERROR).unwrap_or(&e) }),
            };
            log.borrow_mut().push(entry);
        }
        let got = log.borrow().clone();
        for (i, (g, r)) in got.iter().zip(recorded.iter()).enumerate() {
            assert_eq!(g, r, "scenario {n} ({op}) entry {i}");
        }
        assert_eq!(got.len(), recorded.len(), "scenario {n} ({op}) length");
        if op == "processDue" {
            assert_eq!(fake.restarts as u64, sc["restarts"].as_u64().unwrap(), "scenario {n} restart activity");
        }
    }
    for kind in ["createRun", "skipOccurrences", "completeTrigger", "updateRunStatus", "attachDelivery", "cancelNow", "listRuns", "error", "wakeForRun", "markWoken", "beginTx", "appendMessage", "persist", "interrupt", "emitConversation", "runForDelivery", "pendingRuns", "create", "update", "saveRecord", "receiveWebhook", "importRuns", "skipMissed", "deliveryByTurn", "duplicate", "pauseForAgentsHiddenBeforeWork", "listAgents", "agentsChanged", "delete", "queuedIds", "restoreMailbox", "routineDeleted", "list", "listRecords", "webhookSave", "queueHold", "turnTimezone", "publicThread"] {
        assert!(totals.get(kind).copied().unwrap_or(0) > 0, "no {kind} case");
    }
}
