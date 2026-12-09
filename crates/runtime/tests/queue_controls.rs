//! Replays `tests/fixtures/queue-controls.json`: the real `QueueControls` (cancel, edit, update, reorder and the
//! edit-hold wake timer on a fake clock) with logging fakes. The fake ports answer from the recorded calls in order,
//! and the whole call log, the failure (message and kind) and the result must equal the TS ones.
use codebot_runtime::queue_controls::{QUEUE_EDIT_HOLD_MS, QueueControls, QueueControlsPorts};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};

struct Fake {
    returns: HashMap<String, VecDeque<Value>>,
    log: Vec<Value>,
}

impl Fake {
    fn call(&mut self, kind: &str, mut fields: Value) -> Value {
        let ret = self
            .returns
            .get_mut(kind)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| panic!("unexpected call {kind}"));
        fields["k"] = json!(kind);
        fields["ret"] = ret.clone();
        self.log.push(fields);
        ret
    }
    fn note(&mut self, kind: &str, mut fields: Value) {
        fields["k"] = json!(kind);
        self.log.push(fields);
    }
    /// A port that may fail: the recorded return is "ok" or "fail"; the TS fake failed with "<kind> failed".
    fn result(&mut self, kind: &str, fields: Value) -> Result<(), String> {
        match self.call(kind, fields).as_str() {
            Some("ok") => Ok(()),
            _ => Err(format!("{kind} failed")),
        }
    }
}

fn strings(v: Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect()
}

impl QueueControlsPorts for Fake {
    fn has_channel_assignment(&mut self, delivery_id: &str) -> bool {
        self.call("channelAssignment", json!({ "deliveryId": delivery_id }))
            .as_bool()
            .unwrap()
    }
    fn get_delivery(&mut self, id: &str) -> Option<Value> {
        Some(self.call("getDelivery", json!({ "id": id }))).filter(|v| !v.is_null())
    }
    fn cancel(&mut self, agent_id: &str, delivery_id: &str) -> Result<(), String> {
        self.result(
            "cancel",
            json!({ "agentId": agent_id, "deliveryId": delivery_id }),
        )
    }
    fn emit_queue(&mut self, agent_id: &str) {
        self.note("emitQueue", json!({ "agentId": agent_id }));
    }
    fn queue_snapshot(&mut self, agent_id: &str) -> Value {
        self.call("queueSnapshot", json!({ "agentId": agent_id }))
    }
    fn schedule_drain(&mut self, agent_id: &str) {
        self.note("scheduleDrain", json!({ "agentId": agent_id }));
    }
    fn finished_queue_edit_action(
        &mut self,
        agent_id: &str,
        delivery_id: &str,
        edit_id: &str,
    ) -> Result<Option<String>, String> {
        let ret = self.call(
            "finishedAction",
            json!({ "agentId": agent_id, "deliveryId": delivery_id, "editId": edit_id }),
        );
        Ok(ret.as_str().map(str::to_string))
    }
    fn discard_draft(&mut self, id: &str) -> Result<(), String> {
        self.result("discardDraft", json!({ "id": id }))
    }
    fn matches_finished_queue_save(
        &mut self,
        agent_id: &str,
        delivery_id: &str,
        edit_id: &str,
        text: &str,
        keep: &[String],
        drafts: &[String],
    ) -> bool {
        self.call("matchesFinishedSave", json!({ "agentId": agent_id, "deliveryId": delivery_id, "editId": edit_id, "text": text, "keep": keep, "drafts": drafts })).as_bool().unwrap()
    }
    fn begin_queue_edit(
        &mut self,
        agent_id: &str,
        delivery_id: &str,
        edit_id: &str,
    ) -> Result<(), String> {
        self.result(
            "beginEdit",
            json!({ "agentId": agent_id, "deliveryId": delivery_id, "editId": edit_id }),
        )
    }
    fn retain_queue_edit_attachments(
        &mut self,
        agent_id: &str,
        delivery_id: &str,
        edit_id: &str,
        drafts: &[String],
    ) -> Result<(), String> {
        self.result("retain", json!({ "agentId": agent_id, "deliveryId": delivery_id, "editId": edit_id, "drafts": drafts }))
    }
    fn update_queued_message(
        &mut self,
        agent_id: &str,
        delivery_id: &str,
        text: &str,
        keep: &[String],
        drafts: &[String],
        edit_id: Option<&str>,
        sender: Option<&Value>,
    ) -> Result<(), String> {
        self.result("updateQueued", json!({ "agentId": agent_id, "deliveryId": delivery_id, "text": text, "keep": keep, "drafts": drafts, "editId": edit_id, "sender": sender }))
    }
    fn finish_queue_edit(
        &mut self,
        agent_id: &str,
        delivery_id: &str,
        edit_id: &str,
    ) -> Result<(), String> {
        self.result(
            "finishEdit",
            json!({ "agentId": agent_id, "deliveryId": delivery_id, "editId": edit_id }),
        )
    }
    fn has_snapshot_to_update(&mut self, agent_id: &str) -> bool {
        self.call("snapshotToUpdate", json!({ "agentId": agent_id }))
            .as_bool()
            .unwrap()
    }
    fn sync_mailbox_messages(&mut self, agent_id: &str) {
        self.note("syncMailbox", json!({ "agentId": agent_id }));
    }
    fn emit_conversation_updated(&mut self, agent_id: &str) {
        self.note(
            "emitConversation",
            json!({ "agentId": agent_id, "eventType": "queue.message-updated" }),
        );
    }
    fn list_queue(&mut self, agent_id: &str) -> Value {
        self.call("listQueue", json!({ "agentId": agent_id }))
    }
    fn lane_queued_ids(&mut self, agent_id: &str, task_id: Option<&str>) -> Vec<String> {
        strings(self.call("lane", json!({ "agentId": agent_id, "taskId": task_id })))
    }
    fn queued_delivery_ids(&mut self, agent_id: &str) -> Vec<String> {
        strings(self.call("queuedIds", json!({ "agentId": agent_id })))
    }
    fn queued_execution_delivery_ids(&mut self, agent_id: &str) -> Vec<String> {
        strings(self.call("queuedExecIds", json!({ "agentId": agent_id })))
    }
    fn reorder_queue(&mut self, agent_id: &str, order: &[String]) -> Result<(), String> {
        self.result(
            "reorderQueue",
            json!({ "agentId": agent_id, "order": order }),
        )
    }
}

#[test]
fn queue_controls_match_ts() {
    let path = format!(
        "{}/tests/fixtures/queue-controls.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let (mut failed, mut rejected, mut timers) = (0, 0, 0);
    for (n, scenario) in all["scenarios"].as_array().unwrap().iter().enumerate() {
        let mut controls = QueueControls::new();
        for (m, op) in scenario["ops"].as_array().unwrap().iter().enumerate() {
            let mut returns: HashMap<String, VecDeque<Value>> = HashMap::new();
            for entry in op["log"].as_array().unwrap() {
                if let Some(ret) = entry.get("ret") {
                    returns
                        .entry(entry["k"].as_str().unwrap().to_string())
                        .or_default()
                        .push_back(ret.clone());
                }
            }
            let mut fake = Fake {
                returns,
                log: vec![],
            };
            let kind = op["kind"].as_str().unwrap();
            let input = &op["input"];
            let agent_id = op["agentId"].as_str().unwrap();
            let sender = op.get("sender").filter(|s| !s.is_null());
            let at = format!("scenario {n} op {m} ({kind})");
            let (outcome, before): (Result<Value, _>, usize) = (
                match kind {
                    "cancel" => controls
                        .cancel(&mut fake, agent_id, input["deliveryId"].as_str().unwrap())
                        .map(|()| Value::Null),
                    "edit" => controls.edit(&mut fake, agent_id, input, sender),
                    "update" => controls
                        .update(&mut fake, input, sender)
                        .map(|()| Value::Null),
                    "reorder" => controls.reorder(&mut fake, input).map(|()| Value::Null),
                    "advance" => {
                        controls.advance_to(&mut fake, input["to"].as_u64().unwrap());
                        Ok(Value::Null)
                    }
                    "dispose" => {
                        controls.dispose();
                        Ok(Value::Null)
                    }
                    other => panic!("unknown op {other}"),
                },
                controls.pending_wakes(),
            );
            assert_eq!(Value::Array(fake.log.clone()), op["log"], "{at}: calls");
            match outcome {
                Ok(result) => {
                    assert!(
                        op["failure"].is_null(),
                        "{at}: the TS failed: {}",
                        op["failure"]
                    );
                    assert_eq!(result, op["result"], "{at}: result");
                }
                Err(failure) => {
                    assert_eq!(
                        json!({ "rejected": failure.rejected, "message": failure.message }),
                        op["failure"],
                        "{at}: failure"
                    );
                    if failure.rejected {
                        rejected += 1
                    } else {
                        failed += 1
                    }
                }
            }
            assert_eq!(
                before,
                op["pending"].as_u64().unwrap() as usize,
                "{at}: pending wakes"
            );
            for entry in op["timerLog"].as_array().unwrap() {
                if entry["k"] == "setTimeout" {
                    assert_eq!(
                        entry["ms"].as_u64().unwrap(),
                        QUEUE_EDIT_HOLD_MS + 1_000,
                        "{at}: the wake delay"
                    );
                    timers += 1;
                }
            }
            *seen.entry(kind.to_string()).or_default() += 1;
        }
    }
    for kind in ["cancel", "edit", "update", "reorder", "advance", "dispose"] {
        assert!(
            seen.get(kind).copied().unwrap_or(0) > 5,
            "{kind} covered: {seen:?}"
        );
    }
    assert!(
        failed > 10 && rejected > 5 && timers > 5,
        "failures {failed} rejected {rejected} timers {timers}"
    );
}
