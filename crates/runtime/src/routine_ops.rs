//! The rest of the routine scheduler that works on the [`RoutinePorts`] storage (not `saveRecord`, `skipMissed`,
//! `receiveWebhook`, `importRuns`, `delete`, `test`): `reconcileDelivery`, `resumePendingRuns`, `stopRun` (with the
//! `interruptRuns` it uses), `create` and `update` with the conversation event they record. Replayed against the real
//! `RoutineScheduler` on a real SQLite database (`tests/routine_ops.rs`).

use crate::js_text::js_trim;
use crate::routine_scheduler::{ConversationTx, Res, RoutinePorts, enqueue_run, event_item_type, in_conversation_tx, push_sorted, text, transition_run};
use serde_json::{Value, json};
use std::sync::OnceLock;

fn texts() -> &'static Value {
    static DATA: OnceLock<Value> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(include_str!("data/scheduler.json")).expect("scheduler data"))
}

pub(crate) fn data_text(key: &str) -> String {
    texts()["texts"][key].as_str().unwrap_or("").to_string()
}

/// `routineStatusForDelivery` (delivery-content.ts).
pub fn routine_status_for_delivery(status: &str, error: Option<&str>) -> Option<&'static str> {
    Some(match status {
        "queued" | "starting" => "queued",
        "running" => "running",
        "completed" => {
            if error.is_none() {
                "succeeded"
            } else {
                "failed"
            }
        }
        "failed" => "failed",
        "interrupted" => "interrupted",
        "cancelled" => "cancelled",
        _ => return None,
    })
}

/// `failedRunReason(error, current)`.
pub fn failed_run_reason(error: Option<&str>, current: &Value) -> Option<String> {
    if let Some(e) = error
        && !js_trim(e).is_empty()
    {
        return Some(e.to_string());
    }
    if text(current, "status") == "failed" {
        return current.get("error").and_then(Value::as_str).map(str::to_string);
    }
    Some(data_text("error.backend.routineRunFailedNoReason"))
}

/// `reconcileDelivery(delivery)`: true when the run row changed.
pub fn reconcile_delivery<P: RoutinePorts>(ports: &mut P, delivery: &Value) -> Res<bool> {
    if delivery.get("sender").and_then(|s| s.get("kind")).and_then(Value::as_str) != Some("routine") {
        return Ok(false);
    }
    let Some(run) = ports.run_for_delivery(text(delivery, "id"))? else { return Ok(false) };
    if text(&run, "status") == "cancelled" {
        return Ok(false);
    }
    let delivery_status = text(delivery, "status");
    let delivery_error = delivery.get("error").and_then(Value::as_str);
    let Some(status) = routine_status_for_delivery(delivery_status, delivery_error) else { return Ok(false) };
    if text(&run, "status") == "needs-attention" && matches!(delivery_status, "starting" | "running") {
        return Ok(false);
    }
    let error: Option<String> = if status == "failed" { failed_run_reason(delivery_error, &run) } else { delivery_error.map(str::to_string) };
    let run_error = run.get("error").and_then(Value::as_str);
    if text(&run, "status") == status && run_error == error.as_deref() {
        return Ok(false);
    }
    if status == "queued" {
        ports.update_run_status(text(&run, "id"), status, error.as_deref())?;
    } else {
        transition_run(ports, &run, status, error.as_deref())?;
    }
    Ok(true)
}

/// `resumePendingRuns`: queue every run that has no delivery yet; a failure is reported per run.
pub fn resume_pending_runs<P: RoutinePorts>(ports: &mut P) -> Res<()> {
    for run in ports.pending_runs()? {
        if let Err(cause) = enqueue_run(ports, &run, None) {
            ports.emit_error("routine_delivery_recovery_failed", &cause, Some(text(&run, "agentId")));
        }
    }
    Ok(())
}

/// `#interruptRunsEffect`: the runs to cancel; fails when a run is still starting or no session can stop the turn.
pub(crate) fn interrupt_runs<P: RoutinePorts>(ports: &mut P, agent_id: &str, runs: &[Value]) -> Res<Vec<Value>> {
    let mut starting = false;
    for run in runs {
        let Some(delivery_id) = run.get("deliveryId").and_then(Value::as_str).filter(|d| !d.is_empty()) else { continue };
        if let Some(d) = ports.delivery(delivery_id)
            && d.status == "starting"
            && d.turn_id.as_deref().is_none_or(str::is_empty)
        {
            starting = true;
            break;
        }
    }
    if starting && let Some(drain) = ports.await_drain(agent_id) {
        drain?;
    }
    let mut cancellable: Vec<Value> = vec![];
    let mut turns: Vec<String> = vec![];
    for run in runs {
        let Some(delivery_id) = run.get("deliveryId").and_then(Value::as_str).filter(|d| !d.is_empty()) else {
            cancellable.push(run.clone());
            continue;
        };
        let Some(delivery) = ports.delivery(delivery_id) else { continue };
        if delivery.status == "queued" {
            cancellable.push(run.clone());
            continue;
        }
        if delivery.status != "starting" && delivery.status != "running" {
            continue;
        }
        let Some(turn) = delivery.turn_id.filter(|t| !t.is_empty()) else {
            return Err(data_text("error.backend.routineRunStarting"));
        };
        cancellable.push(run.clone());
        if !turns.contains(&turn) {
            turns.push(turn);
        }
    }
    if turns.is_empty() {
        return Ok(cancellable);
    }
    if !ports.has_active_provider_session(agent_id) && !ports.has_routine_session(agent_id) {
        return Err(data_text("error.backend.routineRunNoSession"));
    }
    for turn in &turns {
        ports.interrupt(agent_id, turn)?;
    }
    Ok(cancellable)
}

/// `stopRun({ agentId, routineId, runId })`.
pub fn stop_run<P: RoutinePorts>(ports: &mut P, agent_id: &str, routine_id: &str, run_id: &str) -> Res<()> {
    let live: Vec<Value> = ports.active_runs(agent_id, routine_id)?.into_iter().filter(|r| text(r, "id") == run_id).collect();
    for run in &live {
        transition_run(ports, run, "cancelled", None)?;
        if let Some(delivery_id) = run.get("deliveryId").and_then(Value::as_str).filter(|d| !d.is_empty())
            && ports.delivery_status(delivery_id).as_deref() == Some("queued")
        {
            ports.cancel_now(agent_id, delivery_id);
        }
    }
    if live.is_empty() {
        return Ok(());
    }
    // a turn that did not stop is only logged
    let _ = interrupt_runs(ports, agent_id, &live);
    ports.emit_queue(agent_id);
    ports.state_changed(agent_id);
    if ports.has_next_queued(agent_id) {
        ports.schedule_drain(agent_id);
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct MutationOptions {
    /// `recordConversationEvent === false` skips the chat message.
    pub no_conversation_event: bool,
    pub turn_id: Option<String>,
    pub side_thread_id: Option<String>,
}

/// `#mutateWithConversation` for create and update: the routine write and the chat event share one transaction.
pub(crate) fn mutate_with_conversation<P: RoutinePorts>(
    ports: &mut P,
    agent_id: &str,
    action: &str,
    options: &MutationOptions,
    mutate: impl FnOnce(&mut P) -> Res<Value>,
) -> Res<Value> {
    in_conversation_tx(ports, agent_id, options.side_thread_id.as_deref(), |ports: &mut P, tx: &mut ConversationTx| {
        let routine = mutate(ports)?;
        let created_at = ports.now_iso();
        let mut message = serde_json::Map::new();
        message.insert("id".into(), json!(ports.new_id()));
        if let Some(turn) = options.turn_id.as_deref().filter(|t| !t.is_empty()) {
            message.insert("turnId".into(), json!(turn));
        }
        message.insert("author".into(), json!("system"));
        message.insert("source".into(), json!("system"));
        message.insert("text".into(), routine.get("name").cloned().unwrap_or(Value::Null));
        message.insert("createdAt".into(), json!(created_at));
        message.insert("status".into(), json!("completed"));
        message.insert("itemType".into(), json!(event_item_type(action, text(&routine, "id"))?));
        let message = Value::Object(message);
        push_sorted(&mut tx.snapshot, message.clone());
        let revision = ports.persist_conversation_changes(&json!({
            "agentId": agent_id,
            "threadId": tx.thread_id,
            "activeTurnId": tx.snapshot.get("activeTurnId").cloned().unwrap_or(Value::Null),
            "changedMessages": [message.clone()],
            "eventType": format!("routine.{action}"),
            "detail": { "action": action, "routineId": text(&routine, "id"), "routineName": text(&routine, "name"), "messageId": text(&message, "id") },
        }))?;
        tx.snapshot["revision"] = json!(revision);
        Ok(routine)
    })
}

pub(crate) fn require_known_agent<P: RoutinePorts>(ports: &mut P, agent_id: &str) -> Res<()> {
    if ports.agent_known(agent_id) { Ok(()) } else { Err(data_text("error.agent.unknown").replace("{id}", agent_id)) }
}

fn mutate_routine<P: RoutinePorts>(ports: &mut P, input: &Value, action: &str, options: &MutationOptions) -> Res<Value> {
    let agent_id = text(input, "agentId").to_string();
    require_known_agent(ports, &agent_id)?;
    let run = |p: &mut P| if action == "created" { p.routine_create(input) } else { p.routine_update(input) };
    let routine = if options.no_conversation_event { run(ports)? } else { mutate_with_conversation(ports, &agent_id, action, options, run)? };
    ports.state_changed(&agent_id);
    ports.arm();
    Ok(routine)
}

/// `create(input, options)`.
pub fn create<P: RoutinePorts>(ports: &mut P, input: &Value, options: &MutationOptions) -> Res<Value> {
    mutate_routine(ports, input, "created", options)
}

/// `update(input, options)`.
pub fn update<P: RoutinePorts>(ports: &mut P, input: &Value, options: &MutationOptions) -> Res<Value> {
    mutate_routine(ports, input, "updated", options)
}

/// `saveRecord(agentId, routineId, input)`: a schedule routine records a chat event, a webhook routine does not.
pub fn save_record<P: RoutinePorts>(ports: &mut P, agent_id: &str, routine_id: Option<&str>, input: &Value) -> Res<Value> {
    require_known_agent(ports, agent_id)?;
    let schedule = input.get("trigger").and_then(|t| t.get("kind")).and_then(Value::as_str) == Some("schedule");
    let routine = if schedule {
        let action = if routine_id.is_none() { "created" } else { "updated" };
        mutate_with_conversation(ports, agent_id, action, &MutationOptions::default(), |p: &mut P| p.save_record(agent_id, routine_id, input))?
    } else {
        ports.save_record(agent_id, routine_id, input)?
    };
    ports.state_changed(agent_id);
    ports.arm();
    Ok(routine)
}

/// `receiveWebhook(agentId, routineId, event)`; `deleting` is the scheduler's `#deletionAgents.has(agentId)`.
pub fn receive_webhook<P: RoutinePorts>(ports: &mut P, agent_id: &str, routine_id: &str, event: &Value, deleting: bool) -> Res<Value> {
    if deleting || ports.excluded_agents().iter().any(|a| a == agent_id) {
        return Ok(json!({ "kind": "unavailable" }));
    }
    let result = ports.receive_webhook(agent_id, routine_id, event)?;
    if text(&result, "kind") == "started"
        && let Some(run) = result.get("run")
        && let Err(cause) = enqueue_run(ports, run, None)
    {
        ports.emit_error("routine_delivery_failed", &cause, Some(agent_id));
    }
    ports.state_changed(agent_id);
    Ok(result)
}

/// `importRuns(agentId, routineId, runs)`.
pub fn import_runs<P: RoutinePorts>(ports: &mut P, agent_id: &str, routine_id: &str, runs: &[Value]) -> Res<Vec<String>> {
    require_known_agent(ports, agent_id)?;
    if ports.get_record(agent_id, routine_id)?.is_none() {
        return Err(data_text("error.backend.routineGone"));
    }
    ports.import_runs(agent_id, routine_id, runs)
}

/// `skipMissed(now, held)`.
pub fn skip_missed<P: RoutinePorts>(ports: &mut P, now_iso: &str, held: Option<(&str, &str)>) -> Res<()> {
    ports.skip_missed(now_iso, held)
}

/// `runtime:scheduler.*` pure helpers of this file.
pub fn call(name: &str, p: &Value) -> Option<Result<Value, crate::service::ServiceError>> {
    let null = Value::Null;
    Some(Ok(match name {
        "routineStatusForDelivery" => json!(routine_status_for_delivery(text(p, "status"), p.get("error").and_then(Value::as_str))),
        "failedRunReason" => failed_run_reason(p.get("error").and_then(Value::as_str), p.get("current").unwrap_or(&null)).map_or(Value::Null, Value::String),
        "runEventItemType" => match crate::routine_scheduler::run_event_item_type(text(p, "status"), text(p, "routineId"), text(p, "runId")) {
            Ok(v) => json!({ "ok": v }),
            Err(e) => json!({ "error": e }),
        },
        "eventItemType" => match event_item_type(text(p, "action"), text(p, "routineId")) {
            Ok(v) => json!({ "ok": v }),
            Err(e) => json!({ "error": e }),
        },
        _ => return None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected values are read off delivery-content.ts and ipc-conversation-events.ts.
    #[test]
    fn helpers() {
        assert_eq!(routine_status_for_delivery("starting", None), Some("queued"));
        assert_eq!(routine_status_for_delivery("completed", None), Some("succeeded"));
        assert_eq!(routine_status_for_delivery("completed", Some("x")), Some("failed"));
        assert_eq!(routine_status_for_delivery("weird", None), None);
        let current = json!({ "status": "failed", "error": "old" });
        assert_eq!(failed_run_reason(Some(" "), &current).as_deref(), Some("old"));
        assert_eq!(failed_run_reason(Some("boom"), &current).as_deref(), Some("boom"));
        assert!(failed_run_reason(None, &json!({ "status": "running" })).unwrap().starts_with("The run stopped with an error"));
        assert_eq!(crate::routine_scheduler::run_event_item_type("cancelled", "r", "x").unwrap(), "routine-run-event:cancelled:r:x");
        assert_eq!(event_item_type("created", "").unwrap_err(), "A valid routine id is required.");
        assert_eq!(event_item_type("created", &"a".repeat(125)).unwrap_err(), "The routine event item type is too long.");
    }
}
