//! Replays `tests/fixtures/queue-steer.json` (recorded by `tools/record-queue-steer.ts` from the real
//! `QueueControls.steer` with logging fakes). The fake ports answer from the recorded returns, per kind and in order;
//! the whole call log (as JSON text, so key order counts) and the failure must equal the TS ones.
use codebot_runtime::queue_controls::QueueControlsPorts;
use codebot_runtime::queue_controls::steer::{SteerFailure, SteerPorts, steer};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};

struct Fake {
    returns: HashMap<String, VecDeque<Value>>,
    log: Vec<Value>,
    live: HashMap<String, Value>,
}

fn entry(kind: &str, fields: Value, ret: Option<Value>) -> Value {
    let mut map = Map::new();
    map.insert("k".into(), json!(kind));
    if let Value::Object(fields) = fields {
        map.extend(fields);
    }
    if let Some(ret) = ret {
        map.insert("ret".into(), ret);
    }
    Value::Object(map)
}

fn key(agent_id: &str, thread_id: Option<&str>) -> String {
    format!("{agent_id}|{}", thread_id.unwrap_or("null"))
}

impl Fake {
    fn call(&mut self, kind: &str, fields: Value) -> Value {
        let ret = self
            .returns
            .get_mut(kind)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| panic!("unexpected call {kind}"));
        self.log.push(entry(kind, fields, Some(ret.clone())));
        ret
    }
    fn note(&mut self, kind: &str, fields: Value) {
        self.log.push(entry(kind, fields, None));
    }
    fn result(&mut self, kind: &str, fields: Value) -> Result<(), String> {
        match self.call(kind, fields).as_str() {
            Some("ok") => Ok(()),
            _ => Err(format!("{kind} failed")),
        }
    }
    fn text(&mut self, kind: &str, fields: Value) -> Option<String> {
        self.call(kind, fields).as_str().map(str::to_string)
    }
    fn flag(&mut self, kind: &str, fields: Value) -> bool {
        self.call(kind, fields).as_bool().unwrap()
    }
    fn messages(&self, agent_id: &str, thread_id: Option<&str>) -> Value {
        self.live[&key(agent_id, thread_id)]["messages"].clone()
    }
}

impl QueueControlsPorts for Fake {
    fn has_channel_assignment(&mut self, delivery_id: &str) -> bool {
        self.flag("channelAssignment", json!({ "deliveryId": delivery_id }))
    }
    fn get_delivery(&mut self, id: &str) -> Option<Value> {
        Some(self.call("getDelivery", json!({ "id": id }))).filter(|v| !v.is_null())
    }
    fn cancel(&mut self, _: &str, _: &str) -> Result<(), String> {
        unreachable!()
    }
    fn emit_queue(&mut self, agent_id: &str) {
        self.note("emitQueue", json!({ "agentId": agent_id }));
    }
    fn queue_snapshot(&mut self, _: &str) -> Value {
        unreachable!()
    }
    fn schedule_drain(&mut self, agent_id: &str) {
        self.note("scheduleDrain", json!({ "agentId": agent_id }));
    }
    fn finished_queue_edit_action(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<Option<String>, String> {
        unreachable!()
    }
    fn discard_draft(&mut self, _: &str) -> Result<(), String> {
        unreachable!()
    }
    fn matches_finished_queue_save(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: &[String],
        _: &[String],
    ) -> bool {
        unreachable!()
    }
    fn begin_queue_edit(&mut self, _: &str, _: &str, _: &str) -> Result<(), String> {
        unreachable!()
    }
    fn retain_queue_edit_attachments(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: &[String],
    ) -> Result<(), String> {
        unreachable!()
    }
    fn update_queued_message(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: &[String],
        _: &[String],
        _: Option<&str>,
        _: Option<&Value>,
    ) -> Result<(), String> {
        unreachable!()
    }
    fn finish_queue_edit(&mut self, _: &str, _: &str, _: &str) -> Result<(), String> {
        unreachable!()
    }
    fn has_snapshot_to_update(&mut self, _: &str) -> bool {
        unreachable!()
    }
    fn sync_mailbox_messages(&mut self, _: &str) {
        unreachable!()
    }
    fn emit_conversation_updated(&mut self, _: &str) {
        unreachable!()
    }
    fn list_queue(&mut self, _: &str) -> Value {
        unreachable!()
    }
    fn lane_queued_ids(&mut self, _: &str, _: Option<&str>) -> Vec<String> {
        unreachable!()
    }
    fn queued_delivery_ids(&mut self, _: &str) -> Vec<String> {
        unreachable!()
    }
    fn queued_execution_delivery_ids(&mut self, _: &str) -> Vec<String> {
        unreachable!()
    }
    fn reorder_queue(&mut self, _: &str, _: &[String]) -> Result<(), String> {
        unreachable!()
    }
}

impl SteerPorts for Fake {
    fn store_existing(&mut self, agent_id: &str) -> Result<Value, String> {
        let ret = self.call("existing", json!({ "id": agent_id }));
        if ret == json!("fail") {
            Err("existing failed".into())
        } else {
            Ok(ret)
        }
    }
    fn require_ready_client(&mut self, agent: &Value) -> Result<Value, String> {
        let ret = self.call("requireReadyClient", json!({ "agentId": agent["id"] }));
        if ret == json!("throw") {
            Err("client not ready".into())
        } else {
            Ok(ret)
        }
    }
    fn task_thread_id(&mut self, delivery_id: &str) -> Option<String> {
        self.text("taskThreadId", json!({ "id": delivery_id }))
    }
    fn routine_session(&mut self, agent_id: &str, public_thread_id: &str) -> Option<String> {
        self.text(
            "routineSession",
            json!({ "agentId": agent_id, "threadId": public_thread_id }),
        )
    }
    fn task_session(&mut self, task_thread_id: &str, provider: &str) -> Option<String> {
        self.text(
            "taskSession",
            json!({ "threadId": task_thread_id, "provider": provider }),
        )
    }
    fn agent_session(&mut self, agent_id: &str) -> Option<String> {
        self.text("agentSession", json!({ "agentId": agent_id }))
    }
    fn ensure_snapshot(&mut self, agent_id: &str, thread_id: Option<&str>) -> Value {
        let ret = self.call(
            "ensureSnapshot",
            json!({ "agentId": agent_id, "threadId": thread_id }),
        );
        self.live.insert(key(agent_id, thread_id), ret.clone());
        ret
    }
    fn model_for_turn(&mut self, agent_id: &str, turn_id: &str) -> Option<String> {
        self.text(
            "modelForTurn",
            json!({ "agentId": agent_id, "turnId": turn_id }),
        )
    }
    fn config_revision(&mut self, client: &Value) -> Value {
        self.call("configRevision", json!({ "client": client["name"] }))
    }
    fn serves_client(&mut self, model: &str, provider: &str, revision: &Value) -> bool {
        self.flag(
            "servesClient",
            json!({ "model": model, "provider": provider, "revision": revision }),
        )
    }
    fn mark_steer_fallback(&mut self, delivery_id: &str, reason: &str) -> Result<(), String> {
        self.result(
            "markSteerFallback",
            json!({ "id": delivery_id, "reason": reason }),
        )
    }
    fn endpoints_available(&mut self) -> Value {
        self.call("available", json!({}))
    }
    fn agent_steers_turns(&mut self, runtime: &Value, models: &Value) -> bool {
        self.flag(
            "agentSteersTurns",
            json!({ "runtime": runtime, "models": models }),
        )
    }
    fn mark_steering(&mut self, delivery_id: &str, turn_id: &str) -> Result<(), String> {
        self.result(
            "markSteering",
            json!({ "id": delivery_id, "turnId": turn_id }),
        )
    }
    fn run_for_delivery(&mut self, delivery_id: &str) -> Value {
        self.call("runForDelivery", json!({ "id": delivery_id }))
    }
    fn find_deliveries_by_turn(&mut self, agent_id: &str, turn_id: &str) -> Vec<Value> {
        let ret = self.call(
            "findDeliveriesByTurn",
            json!({ "agentId": agent_id, "turnId": turn_id }),
        );
        ret.as_array().unwrap().clone()
    }
    fn has_own_reply_from(&mut self, request_id: &str) -> bool {
        self.flag("hasOwnReplyFrom", json!({ "id": request_id }))
    }
    fn store_list(&mut self) -> Vec<Value> {
        self.call("storeList", json!({}))
            .as_array()
            .unwrap()
            .clone()
    }
    fn linked_run_for_delivery(&mut self, delivery_id: &str) -> Value {
        self.call("linkedRunForDelivery", json!({ "id": delivery_id }))
    }
    fn skipped_before(&mut self, run: &Value) -> Value {
        self.call("skippedBefore", json!({ "run": run["id"] }))
    }
    fn workflow_run_source(&mut self, delivery_id: &str) -> Value {
        self.call("workflowRunSource", json!({ "id": delivery_id }))
    }
    fn woken_waits(&mut self, delivery_id: &str) -> Value {
        self.call("wokenWaits", json!({ "id": delivery_id }))
    }
    fn continues_wait(&mut self, delivery_id: &str) -> bool {
        self.flag("continuesWait", json!({ "id": delivery_id }))
    }
    fn timezone_for_delivery(&mut self, delivery_id: &str) -> Value {
        self.call("timezoneForDelivery", json!({ "id": delivery_id }))
    }
    fn answered_routine(&mut self, delivery: &Value) -> Value {
        self.call("answeredRoutine", json!({ "id": delivery["id"] }))
    }
    fn follows_up_own_answer(&mut self, delivery: &Value) -> bool {
        self.flag("followsUpOwnAnswer", json!({ "id": delivery["id"] }))
    }
    fn task_report(&mut self, context: &Value) -> Value {
        self.call("taskReport", json!({ "id": context["delivery"]["id"] }))
    }
    fn task_report_waiting(&mut self, context: &Value) -> Value {
        self.call(
            "taskReportWaiting",
            json!({ "id": context["delivery"]["id"] }),
        )
    }
    fn tag_references(&mut self, agent_id: &str, thread_id: Option<&str>) -> Value {
        self.call(
            "tagReferences",
            json!({ "agentId": agent_id, "threadId": thread_id }),
        )
    }
    fn live_voice_relayed(&mut self, delivery_id: &str) -> Value {
        self.call("liveVoiceRelayed", json!({ "id": delivery_id }))
    }
    fn comes_from_chrome(&mut self, delivery_id: &str) -> bool {
        self.flag("fromChrome", json!({ "id": delivery_id }))
    }
    fn delivery_prompt_input(&mut self, context: &Value, options: &Value) -> Vec<Value> {
        let ret = self.call(
            "deliveryPromptInput",
            json!({ "context": context, "options": options }),
        );
        ret.as_array().unwrap().clone()
    }
    fn steer_request(&mut self, client: &Value, params: &Value) -> Result<Value, String> {
        let ret = self.call(
            "steerRequest",
            json!({ "client": client["name"], "method": "turn/steer", "params": params }),
        );
        if ret == json!("fail") {
            Err("turn/steer failed".into())
        } else {
            Ok(ret)
        }
    }
    fn restore_unsteered(&mut self, delivery_id: &str, turn_id: &str) -> Result<(), String> {
        self.result(
            "restoreUnsteered",
            json!({ "id": delivery_id, "turnId": turn_id }),
        )
    }
    fn sync_snapshot_mailbox(&mut self, agent_id: &str, thread_id: Option<&str>) {
        let messages = self.messages(agent_id, thread_id);
        self.note(
            "syncMailboxMessages",
            json!({ "key": key(agent_id, thread_id), "messages": messages }),
        );
    }
    fn mark_running(&mut self, delivery_id: &str, turn_id: &str) -> Result<(), String> {
        self.result(
            "markRunning",
            json!({ "id": delivery_id, "turnId": turn_id }),
        )
    }
    fn is_execution_thread(&mut self, thread_id: &Value) -> bool {
        self.flag("isExecutionThread", json!({ "threadId": thread_id }))
    }
    fn prompt_message(&mut self, context: &Value, delivery: &Value) -> Value {
        self.call(
            "promptMessage",
            json!({ "context": context, "delivery": delivery }),
        )
    }
    fn push_steered_message(&mut self, agent_id: &str, thread_id: Option<&str>, message: &Value) {
        let snapshot = self.live.get_mut(&key(agent_id, thread_id)).unwrap();
        snapshot["messages"]
            .as_array_mut()
            .unwrap()
            .push(message.clone());
    }
    fn sync_delivery_message(
        &mut self,
        agent_id: &str,
        thread_id: Option<&str>,
        delivery_id: &str,
    ) {
        let messages = self.messages(agent_id, thread_id);
        self.note(
            "syncDeliveryMessage",
            json!({ "key": key(agent_id, thread_id), "id": delivery_id, "messages": messages }),
        );
    }
    fn emit_snapshot(
        &mut self,
        agent_id: &str,
        thread_id: Option<&str>,
        reason: Option<&str>,
        details: Option<&Value>,
    ) {
        let messages = self.messages(agent_id, thread_id);
        self.note(
            "emitConversation",
            json!({ "key": key(agent_id, thread_id), "messages": messages, "reason": reason, "details": details }),
        );
    }
}

#[test]
fn queue_steer_matches_ts() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/queue-steer.json"
    );
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let scenarios = fixture["scenarios"].as_array().unwrap();
    let (mut joined, mut failed) = (0, 0);
    for (index, scenario) in scenarios.iter().enumerate() {
        let recorded = scenario["log"].as_array().unwrap();
        let mut returns: HashMap<String, VecDeque<Value>> = HashMap::new();
        for e in recorded {
            if let Some(ret) = e.get("ret") {
                returns
                    .entry(e["k"].as_str().unwrap().to_string())
                    .or_default()
                    .push_back(ret.clone());
            }
        }
        let mut fake = Fake {
            returns,
            log: Vec::new(),
            live: HashMap::new(),
        };
        let busy = scenario["busyModeSteer"].as_bool().unwrap();
        let outcome = steer(&mut fake, &scenario["input"], busy);
        for (i, (got, want)) in fake.log.iter().zip(recorded).enumerate() {
            assert_eq!(
                got.to_string(),
                want.to_string(),
                "scenario {index}: log entry {i} differs"
            );
        }
        assert_eq!(
            fake.log.len(),
            recorded.len(),
            "scenario {index}: log length"
        );
        let failure = match &outcome {
            Ok(()) => Value::Null,
            Err(SteerFailure {
                message,
                unsupported,
            }) => {
                failed += 1;
                json!({ "message": message, "unsupported": unsupported })
            }
        };
        assert_eq!(failure, scenario["failure"], "scenario {index}: failure");
        if recorded
            .iter()
            .any(|e| e["k"] == "emitConversation" && e["reason"] == "queue.message-steered")
        {
            joined += 1;
        }
    }
    assert!(
        scenarios.len() >= 900 && joined > 50 && failed > 300,
        "coverage: {joined} joined, {failed} failed"
    );
}
