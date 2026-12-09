//! The due-routine pass of `src/backend/agent/routine-scheduler.ts`: `processDue` and the `enqueueRun` it calls, plus
//! the small pure helpers of that file. All storage, mailbox, conversation and hook access goes through
//! [`RoutinePorts`], so the db/workflows owners fill the storage half later and the tests use a replay fake.
//! Replayed against the real TS class on a real SQLite database (`tests/routine_scheduler.rs`).
//!
//! Values (routines, runs) are the JSON the TS `Routine` / `RoutineRun` have (`trigger`, `limitPolicy`, `deliveryId`, ...).

use crate::routine_timer::{iso_ms, parse_iso};
use serde_json::{Value, json};

pub type Res<T> = Result<T, String>;

pub const SKIPPED_RUN_OPEN: &str = "Skipped: the last run had not finished";
pub const SKIPPED_USAGE_LIMIT: &str = "Skipped: usage limit reached";
const ROUTINE_GONE: &str = "This routine no longer exists.";
const DELIVERY_TIMEZONE_LIMIT: usize = 10_000;

#[derive(Debug, Clone, PartialEq)]
pub struct DueRoutine {
    pub routine: Value,
    pub trigger_id: String,
    pub next_run_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentRef {
    pub id: String,
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryInfo {
    pub status: String,
    pub turn_id: Option<String>,
    /// `delivery.sender.kind` and, for a routine sender, `sender.routineId`.
    pub sender_kind: Option<String>,
    pub sender_routine_id: Option<String>,
}

/// An open conversation transaction: the thread and the snapshot copy that the work changes.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversationTx {
    pub thread_id: String,
    pub snapshot: Value,
}

/// Everything the scheduler needs from the outside. The first group is `AgentRoutineStore` (db/workflows owners), the
/// second the `RoutineHooks` the app gives the scheduler, the third the mailbox, waits and conversation.
pub trait RoutinePorts {
    // ---- AgentRoutineStore ----
    /// `due(now, excluded)`: active routines whose trigger is due, ordered by `next_run_at` then trigger id.
    fn due(&mut self, now_iso: &str, excluded: &[String]) -> Res<Vec<DueRoutine>>;
    fn get(&mut self, agent_id: &str, routine_id: &str) -> Res<Option<Value>>;
    /// `getRecord`: the routine with `limitPolicy` and `runIn`.
    fn get_record(&mut self, agent_id: &str, routine_id: &str) -> Res<Option<Value>>;
    fn active_runs(&mut self, agent_id: &str, routine_id: &str) -> Res<Vec<Value>>;
    /// `listRuns(agentId, routineId)` with the default limit of 50.
    fn list_runs(&mut self, agent_id: &str, routine_id: &str) -> Res<Vec<Value>>;
    fn create_run(&mut self, routine: &Value, trigger_id: Option<&str>, start: &str, scheduled_for: &str) -> Res<Value>;
    fn complete_trigger(&mut self, routine_id: &str, trigger_id: &str, now_iso: &str) -> Res<()>;
    fn advance_trigger(&mut self, routine_id: &str, trigger_id: &str, next_run_at: &str) -> Res<()>;
    fn skip_occurrences(&mut self, routine: &Value, due: &str, scheduled_for: &str, next_run_at: &str, reason: &str) -> Res<()>;
    fn update_run_status(&mut self, run_id: &str, status: &str, error: Option<&str>) -> Res<Value>;
    fn attach_delivery(&mut self, run_id: &str, delivery_id: &str) -> Res<Value>;
    /// `collapseMissedOccurrences(schedule, timezone, from, now)` (team-client `routine-schedule`; the workflows crate
    /// has the schedule math). Returns the ISO `scheduledFor` and `nextRunAt`.
    fn collapse_missed(&mut self, schedule: &Value, timezone: &str, from: &str, now: &str) -> Res<(String, String)>;

    // ---- RoutineHooks ----
    fn excluded_agents(&self) -> Vec<String>;
    fn usage_limited(&mut self, agent_id: &str) -> bool;
    /// `mailbox.getDelivery(id)?.delivery.status` (provided from [`RoutinePorts::delivery`]).
    fn delivery_status(&mut self, delivery_id: &str) -> Option<String> {
        self.delivery(delivery_id).map(|d| d.status)
    }
    fn emit_error(&mut self, code: &str, error: &str, agent_id: Option<&str>);
    /// `stateChanged`: emits `routines-changed`.
    fn state_changed(&mut self, agent_id: &str);
    fn emit_queue(&mut self, agent_id: &str);
    fn record_restart_activity(&mut self);

    // ---- mailbox, waits, conversation ----
    fn prepare_delivery(&mut self, agent_id: &str) -> Res<()>;
    /// The function that `prepareDelivery` returns.
    fn validate_recipient(&mut self) -> Res<()>;
    fn get_or_create_agent(&mut self, agent_id: &str) -> Res<AgentRef>;
    /// `hooks.waitThread(agentId, taskId)`: the task id when that side thread exists.
    fn wait_thread(&mut self, agent_id: &str, task_id: &str) -> Option<String>;
    /// `waits.sideThreadOfWait(agentId, waitId)`: the task id of the side thread a wait belongs to.
    fn side_thread_of_wait(&mut self, agent_id: &str, wait_id: &str) -> Option<String>;
    /// `hooks.routineThread`: the task id of the routine's own thread.
    fn routine_thread(&mut self, agent_id: &str, routine_id: &str, routine_name: &str) -> Option<String>;
    /// `mailbox.enqueue(payload)`: the id of the first delivery.
    fn enqueue(&mut self, payload: &Value) -> Res<Option<String>>;
    fn cancel_now(&mut self, agent_id: &str, delivery_id: &str);
    // ---- the routine tools (routine_tools.rs) ----
    /// `AgentRoutineStore.list(agentId)`.
    fn list_routines(&mut self, agent_id: &str) -> Res<Vec<Value>>;
    /// `AgentRoutineStore.listRecords(agentId)`.
    fn list_records(&mut self, agent_id: &str) -> Res<Vec<Value>>;
    /// `AgentRoutineStore.listRuns(agentId, routineId, 1, true)`: the newest run (skipped ones included) or none.
    fn latest_run(&mut self, agent_id: &str, routine_id: &str) -> Res<Vec<Value>>;
    /// `hooks.queueHold(agentId, mailbox.taskIdForDelivery(deliveryId))`.
    fn queue_hold(&mut self, agent_id: &str, delivery_id: &str) -> Option<String>;
    /// `redactText(text)`.
    fn redact_text(&mut self, text: &str) -> String;
    /// `turnSenderTimezone(agentId, turnId)`.
    fn turn_sender_timezone(&mut self, agent_id: &str, turn_id: &str) -> Option<String>;
    /// The scheduler's default time zone.
    fn default_timezone(&mut self) -> String;
    /// Whether a webhook routine writer is set up (`#webhookRoutines`).
    fn has_webhook_writer(&mut self) -> bool;
    /// `webhooks.save(input)`: the saved event routine.
    fn webhook_save(&mut self, input: &Value) -> Res<Value>;
    /// `webhooks.delete({agentId, routineId})`.
    fn webhook_delete(&mut self, agent_id: &str, routine_id: &str) -> Res<()>;
    /// `routineToolSchedule(value)`: the checked schedule, or the user-facing problem (marked as an input error).
    fn tool_schedule(&mut self, value: Option<&Value>) -> Res<Value>;
    /// `conversation.publicThreadId(agentId, threadId)`.
    fn public_thread_id(&mut self, agent_id: &str, thread_id: &str) -> String;
    /// `conversation.isTaskThread(threadId)`.
    fn is_task_thread(&mut self, thread_id: &str) -> bool;
    // ---- the small extras (routine_extras.rs) ----
    /// `routineScheduler.#deletionAgents.has(agentId)`: a routine delete is running for the agent.
    fn deletion_in_progress(&mut self, agent_id: &str) -> bool;
    /// Adds or removes the agent in `#deletionAgents`.
    fn deletion_set(&mut self, agent_id: &str, deleting: bool);
    /// `mailbox.queuedDeliveryIds(agentId)`.
    fn queued_delivery_ids(&mut self, agent_id: &str) -> Vec<String>;
    /// `mailbox.restorePersistedState()` (a failed delete puts the cancelled deliveries back).
    fn restore_mailbox_state(&mut self);
    /// `hooks.routineDeleted(agentId, routineId)`.
    fn routine_deleted(&mut self, agent_id: &str, routine_id: &str) -> Res<()>;
    /// `AgentRoutineStore.delete(agentId, routineId)`.
    fn routine_delete(&mut self, agent_id: &str, routine_id: &str) -> Res<()>;
    /// `withDatabaseTransaction(database, ...)` around the routine delete of a webhook routine.
    fn begin_db_tx(&mut self) -> Res<()>;
    fn end_db_tx(&mut self, ok: bool);
    /// `mailbox.findDeliveryByTurn(turnId)`: the delivery id and the sender kind.
    fn delivery_for_turn(&mut self, turn_id: &str) -> Option<(String, String)>;
    /// `AgentRoutineStore.duplicate(source, target, now)`: the copied routines as `[oldId, routine]` pairs.
    fn duplicate(&mut self, source_agent_id: &str, target_agent_id: &str, now_iso: &str) -> Res<Value>;
    /// `AgentRoutineStore.pauseForAgentsHiddenBeforeWork(agentIds)`: the ids of the routines it paused.
    fn pause_hidden(&mut self, agent_ids: &[String]) -> Res<Vec<String>>;
    /// `hooks.listAgents()` filtered to hidden agents.
    fn hidden_agent_ids(&mut self) -> Vec<String>;
    /// `hooks.listAgents().find(agent.id === agentId)`.
    fn find_agent(&mut self, agent_id: &str) -> Option<AgentRef>;
    /// `hooks.emit({type: "agents-changed", agents: hooks.listAgents()})`.
    fn emit_agents_changed(&mut self);
    // ---- more storage and mailbox ----
    fn run_for_delivery(&mut self, delivery_id: &str) -> Res<Option<Value>>;
    fn pending_runs(&mut self) -> Res<Vec<Value>>;
    /// `AgentRoutineStore.create` / `update` (the final validated input, as TS gives it).
    fn routine_create(&mut self, input: &Value) -> Res<Value>;
    fn routine_update(&mut self, input: &Value) -> Res<Value>;
    /// `AgentRoutineStore.saveRecord(agentId, routineId, input)`: the saved record (`db:routines.save`).
    fn save_record(&mut self, agent_id: &str, routine_id: Option<&str>, input: &Value) -> Res<Value>;
    /// `AgentRoutineStore.receiveWebhook(agentId, routineId, event)`: `{kind: started | ignored | duplicate | gone | too-large, ...}`.
    fn receive_webhook(&mut self, agent_id: &str, routine_id: &str, event: &Value) -> Res<Value>;
    /// `AgentRoutineStore.importRuns(agentId, routineId, runs)`: the ids of the imported runs.
    fn import_runs(&mut self, agent_id: &str, routine_id: &str, runs: &[Value]) -> Res<Vec<String>>;
    /// `AgentRoutineStore.skipMissed(now, held)`; `held` is `(since, until)` as ISO strings.
    fn skip_missed(&mut self, now_iso: &str, held: Option<(&str, &str)>) -> Res<()>;
    /// `mailbox.getDelivery(id)?.delivery`.
    fn delivery(&mut self, delivery_id: &str) -> Option<DeliveryInfo>;
    /// `mailbox.nextQueued(agentId)` is set.
    fn has_next_queued(&mut self, agent_id: &str) -> bool;

    // ---- waits, hooks, store ----
    /// `waits.wakeForRun(run, deliveryId, waitId, taskId)`: open waits to wake, by chat (`None`) or side thread.
    fn wake_for_run(&mut self, run: &Value, delivery_id: &str, wait_id: Option<&str>, task_id: Option<&str>) -> Res<Vec<(Option<String>, Vec<String>)>>;
    fn mark_woken(&mut self, agent_id: &str, wait_ids: &[String], woken_in: &str) -> Res<()>;
    fn schedule_drain(&mut self, agent_id: &str);
    /// `hooks.awaitDrain`: `None` when no drain is pending.
    fn await_drain(&mut self, agent_id: &str) -> Option<Res<()>>;
    fn interrupt(&mut self, agent_id: &str, turn_id: &str) -> Res<()>;
    /// `store.activeProviderSession(agentId)` is set.
    fn has_active_provider_session(&mut self, agent_id: &str) -> bool;
    fn arm(&mut self);

    // ---- conversation runtime ----
    fn agent_known(&mut self, agent_id: &str) -> bool;
    fn has_routine_session(&mut self, agent_id: &str) -> bool;
    fn ensure_snapshot(&mut self, agent_id: &str, thread_id: Option<&str>) -> Res<Value>;
    fn sync_mailbox_messages(&mut self, snapshot: &Value) -> Res<()>;
    fn emit_conversation(&mut self, snapshot: &Value, event: Option<(&str, Value)>) -> Res<()>;
    /// Opens `withConversationTransaction` (`side_thread` `None`) or `withThreadTransaction`: a copy of the snapshot to change.
    fn begin_conversation_tx(&mut self, agent_id: &str, side_thread: Option<&str>) -> Res<ConversationTx>;
    /// `database.appendConversationMessage(input)`: the new revision.
    fn append_conversation_message(&mut self, input: &Value) -> Res<i64>;
    /// `database.persistConversationChanges(input)`: the new revision.
    fn persist_conversation_changes(&mut self, input: &Value) -> Res<i64>;
    /// Commits (`ok`) or rolls back the transaction; the changed snapshot is published on commit.
    fn end_conversation_tx(&mut self, tx: ConversationTx, ok: bool) -> Res<()>;

    // ---- clock and ids ----
    /// `randomUUID()`.
    fn new_id(&mut self) -> String;
    /// `new Date().toISOString()`.
    fn now_iso(&mut self) -> String;
}

pub(crate) fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `QUEUED_RUN_REASONS[hold] ?? ...`.
pub fn queued_run_reason(hold: &str) -> String {
    match hold {
        "active-turn" => "Waiting: another turn still runs in the same chat. This run starts when that turn ends.".into(),
        "provider-start" => "Waiting: the provider did not start a new chat in time. CodeBot tries again later.".into(),
        "usage-limit" => "Waiting: the provider usage limit is reached. This run starts when the limit resets.".into(),
        "sign-in" => "Waiting: the provider needs sign-in on the computer that runs CodeBot. This run starts after sign-in.".into(),
        other => format!("Waiting in the agent's queue ({other})."),
    }
}

pub fn wait_wake_key(run_delivery_id: &str, task_id: Option<&str>) -> String {
    format!("routine-wait:{run_delivery_id}:{}", task_id.unwrap_or("chat"))
}

/// `skippedRuns(scheduledFor, missed)`; `missed` has `count` and optional `until`.
pub fn skipped_runs(scheduled_for: &str, missed: &Value) -> Value {
    let mut o = serde_json::Map::new();
    o.insert("scheduledFor".into(), json!(scheduled_for));
    if let Some(until) = missed.get("until").filter(|u| !u.is_null() && u.as_str() != Some("")) {
        o.insert("until".into(), until.clone());
    }
    let count = missed.get("count").and_then(Value::as_i64).unwrap_or(0);
    if count > 999 {
        o.insert("moreThan".into(), json!(999));
    } else {
        o.insert("count".into(), json!(count));
    }
    Value::Object(o)
}

/// The bounded `noteDeliveryTimezone` map: a JS `Map` that drops its oldest key past 10,000 entries.
#[derive(Debug, Default)]
pub struct DeliveryTimezones {
    entries: Vec<(String, String)>,
}

impl DeliveryTimezones {
    pub fn note(&mut self, delivery_id: &str, timezone: &str) {
        // `Map.set` of an existing key keeps its place.
        match self.entries.iter_mut().find(|(k, _)| k == delivery_id) {
            Some(entry) => entry.1 = timezone.to_string(),
            None => self.entries.push((delivery_id.to_string(), timezone.to_string())),
        }
        if self.entries.len() > DELIVERY_TIMEZONE_LIMIT {
            self.entries.remove(0);
        }
    }
    pub fn get(&self, delivery_id: &str) -> Option<&str> {
        self.entries.iter().find(|(k, _)| k == delivery_id).map(|(_, v)| v.as_str())
    }
}

/// Idempotency key of a run's delivery.
pub fn idempotency_key(run: &Value) -> String {
    match run.get("triggerId").and_then(Value::as_str).filter(|t| !t.is_empty()) {
        Some(trigger) => format!("routine:{trigger}:{}", text(run, "scheduledFor")),
        None => format!("routine:manual:{}", text(run, "id")),
    }
}

fn normalize_iso(s: &str) -> String {
    iso_ms(parse_iso(s))
}

/// `processDue(now, active)`.
pub fn process_due<P: RoutinePorts>(ports: &mut P, now_ms: f64, active: &mut dyn FnMut() -> bool) {
    let mut changed: Vec<String> = Vec::new();
    if let Err(cause) = run_due(ports, now_ms, active, &mut changed) {
        ports.emit_error("routine_scheduler_failed", &cause, None);
    }
    for agent in changed {
        ports.state_changed(&agent);
    }
}

fn note_changed(changed: &mut Vec<String>, agent: &str) {
    if !changed.iter().any(|a| a == agent) {
        changed.push(agent.to_string());
    }
}

fn run_due<P: RoutinePorts>(ports: &mut P, now_ms: f64, active: &mut dyn FnMut() -> bool, changed: &mut Vec<String>) -> Res<()> {
    let now_iso = iso_ms(now_ms);
    let mut excluded = ports.excluded_agents();
    excluded.sort();
    let due_routines = ports.due(&now_iso, &excluded)?;
    for due in due_routines {
        if !active() {
            break;
        }
        let agent_id = text(&due.routine, "agentId").to_string();
        if ports.excluded_agents().contains(&agent_id) {
            continue;
        }
        let run = decide(ports, &due, &now_iso, changed)?;
        if let Some(run) = run
            && run.get("deliveryId").is_none_or(|d| d.is_null() || d.as_str() == Some(""))
            && let Err(cause) = enqueue_run(ports, &run, None)
        {
            ports.emit_error("routine_delivery_failed", &cause, Some(&agent_id));
        }
    }
    Ok(())
}

fn decide<P: RoutinePorts>(ports: &mut P, due: &DueRoutine, now_iso: &str, changed: &mut Vec<String>) -> Res<Option<Value>> {
    let agent_id = text(&due.routine, "agentId").to_string();
    let routine_id = text(&due.routine, "id").to_string();
    let Some(current) = ports.get(&agent_id, &routine_id)? else { return Ok(None) };
    let trigger = current.get("trigger").cloned().unwrap_or(Value::Null);
    if current.get("active").and_then(Value::as_bool) != Some(true)
        || text(&trigger, "id") != due.trigger_id
        || text(&trigger, "nextRunAt") != due.next_run_at
    {
        return Ok(None);
    }
    let trigger_id = due.trigger_id.clone();
    let next_run_at = text(&trigger, "nextRunAt").to_string();
    let schedule = trigger.get("schedule").cloned().unwrap_or(Value::Null);
    let current_agent = text(&current, "agentId").to_string();
    if text(&schedule, "kind") == "once" {
        let queued = ports.create_run(&current, Some(&trigger_id), "scheduled", &next_run_at)?;
        ports.complete_trigger(text(&current, "id"), &trigger_id, now_iso)?;
        note_changed(changed, &current_agent);
        return Ok(Some(queued));
    }
    let (scheduled_for, next) = ports.collapse_missed(&schedule, text(&current, "timezone"), &next_run_at, now_iso)?;
    let skip_reason = if has_live_run(ports, &current_agent, text(&current, "id"))? {
        Some(SKIPPED_RUN_OPEN)
    } else if text(&current, "limitPolicy") == "skip" && ports.usage_limited(&current_agent) {
        Some(SKIPPED_USAGE_LIMIT)
    } else {
        None
    };
    note_changed(changed, &current_agent);
    if let Some(reason) = skip_reason {
        ports.skip_occurrences(&current, &normalize_iso(&next_run_at), &scheduled_for, &next, reason)?;
        return Ok(None);
    }
    let queued = ports.create_run(&current, Some(&trigger_id), "scheduled", &scheduled_for)?;
    ports.advance_trigger(text(&current, "id"), &trigger_id, &next)?;
    Ok(Some(queued))
}

fn has_live_run<P: RoutinePorts>(ports: &mut P, agent_id: &str, routine_id: &str) -> Res<bool> {
    for run in ports.active_runs(agent_id, routine_id)? {
        let Some(delivery) = run.get("deliveryId").and_then(Value::as_str).filter(|d| !d.is_empty()) else { continue };
        if matches!(ports.delivery_status(delivery).as_deref(), Some("queued" | "starting" | "running")) {
            return Ok(true);
        }
    }
    Ok(false)
}

const ROUTINE_RUN_EVENT_PREFIX: &str = "routine-run-event:";
const ROUTINE_EVENT_PREFIX: &str = "routine-event:";
const IDENTIFIER_LIMIT: usize = 128;

fn is_identifier(s: &str) -> bool {
    !s.is_empty() && crate::js_text::utf16_len(s) <= IDENTIFIER_LIMIT
}

/// `routineRunConversationEventItemType(status, routineId, runId)`.
pub fn run_event_item_type(status: &str, routine_id: &str, run_id: &str) -> Res<String> {
    if !is_identifier(routine_id) {
        return Err("A valid routine id is required.".into());
    }
    if !is_identifier(run_id) {
        return Err("A valid routine run id is required.".into());
    }
    let item = format!("{ROUTINE_RUN_EVENT_PREFIX}{status}:{routine_id}:{run_id}");
    if crate::js_text::utf16_len(&item) > IDENTIFIER_LIMIT {
        return Err("The routine run event item type is too long.".into());
    }
    Ok(item)
}

/// `routineConversationEventItemType(action, routineId)`.
pub fn event_item_type(action: &str, routine_id: &str) -> Res<String> {
    if !is_identifier(routine_id) {
        return Err("A valid routine id is required.".into());
    }
    let item = format!("{ROUTINE_EVENT_PREFIX}{action}:{routine_id}");
    if crate::js_text::utf16_len(&item) > IDENTIFIER_LIMIT {
        return Err("The routine event item type is too long.".into());
    }
    Ok(item)
}

/// `withConversationTransaction` / `withThreadTransaction` around `body`; a failed body rolls back.
pub(crate) fn in_conversation_tx<P: RoutinePorts, T>(
    ports: &mut P,
    agent_id: &str,
    side_thread: Option<&str>,
    body: impl FnOnce(&mut P, &mut ConversationTx) -> Res<T>,
) -> Res<T> {
    let mut tx = ports.begin_conversation_tx(agent_id, side_thread)?;
    let result = body(ports, &mut tx);
    let ok = result.is_ok();
    let ended = ports.end_conversation_tx(tx, ok);
    let value = result?;
    ended.map(|_| value)
}

/// Pushes a message, sorts the snapshot messages (`sortConversationMessages`) and keeps the sorted list.
pub(crate) fn push_sorted(snapshot: &mut Value, message: Value) {
    let mut messages = snapshot.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
    messages.push(message);
    snapshot["messages"] = Value::Array(crate::conversation_order::sort_conversation_messages(&messages));
}

/// `#transitionRunWithConversation`: a no-op when the run already has that status and error.
pub(crate) fn transition_run<P: RoutinePorts>(ports: &mut P, run: &Value, status: &str, error: Option<&str>) -> Res<Value> {
    let same_error = match (run.get("error").and_then(Value::as_str), error) {
        (None, None) => run.get("error").is_none_or(Value::is_null),
        (Some(a), Some(b)) => a == b,
        _ => false,
    };
    if text(run, "status") == status && same_error {
        return Ok(run.clone());
    }
    let agent_id = text(run, "agentId").to_string();
    in_conversation_tx(ports, &agent_id, None, |ports, tx| {
        let updated = ports.update_run_status(text(run, "id"), status, error)?;
        let item_type = run_event_item_type(status, text(run, "routineId"), text(run, "id"))?;
        let message = json!({
            "id": ports.new_id(),
            "author": "system",
            "source": "system",
            "text": text(run, "routineName"),
            "createdAt": updated.get("updatedAt").cloned().unwrap_or(Value::Null),
            "status": "completed",
            "itemType": item_type,
        });
        push_sorted(&mut tx.snapshot, message.clone());
        let revision = ports.append_conversation_message(&json!({
            "agentId": agent_id,
            "threadId": tx.thread_id,
            "activeTurnId": tx.snapshot.get("activeTurnId").cloned().unwrap_or(Value::Null),
            "message": message,
            "eventType": format!("routine.run-{status}"),
            "detail": { "routineId": text(run, "routineId"), "runId": text(run, "id"), "status": status },
        }))?;
        tx.snapshot["revision"] = json!(revision);
        Ok(updated)
    })
}

/// `#wakeInRequestChat`: never fails (a failed wake keeps the waits in the run's own delivery).
fn wake_in_request_chat<P: RoutinePorts>(ports: &mut P, run: &Value, agent: &AgentRef, task_id: Option<&str>, wait_ids: &[String], run_delivery_id: &str) {
    let woken_in: String = (|| -> Res<String> {
        if let Some(task) = task_id
            && ports.wait_thread(&agent.id, task).is_none()
        {
            return Ok(run_delivery_id.to_string());
        }
        let mut payload = serde_json::Map::new();
        if let Some(task) = task_id {
            payload.insert("taskId".into(), json!(task));
        }
        payload.insert(
            "sender".into(),
            json!({ "kind": "routine", "routineId": text(run, "routineId"), "runId": text(run, "id"), "routineName": text(run, "routineName"), "scheduledFor": text(run, "scheduledFor") }),
        );
        payload.insert("recipientAgentIds".into(), json!([agent.id]));
        payload.insert("text".into(), json!(text(run, "instruction")));
        payload.insert("draftIds".into(), json!([]));
        payload.insert("replyToMessageId".into(), Value::Null);
        payload.insert("idempotencyKey".into(), json!(wait_wake_key(run_delivery_id, task_id)));
        Ok(ports.enqueue(&Value::Object(payload))?.unwrap_or_else(|| run_delivery_id.to_string()))
    })()
    .unwrap_or_else(|_| run_delivery_id.to_string());
    let _ = (|| -> Res<()> {
        ports.mark_woken(&agent.id, wait_ids, &woken_in)?;
        if woken_in == run_delivery_id {
            return Ok(());
        }
        if task_id.is_none() {
            let snapshot = ports.ensure_snapshot(&agent.id, agent.thread_id.as_deref())?;
            ports.sync_mailbox_messages(&snapshot)?;
            ports.emit_conversation(&snapshot, None)?;
        }
        ports.emit_queue(&agent.id);
        ports.schedule_drain(&agent.id);
        Ok(())
    })();
}

/// Everything after the delivery is attached to the run: waits woken for the run, the chat snapshot, events, queue, drain.
fn finish_queued<P: RoutinePorts>(ports: &mut P, run: &Value, agent: &AgentRef, thread_task: Option<&str>, delivery_id: &str, wait_id: Option<&str>) -> Res<()> {
    let in_request_chats = ports.wake_for_run(run, delivery_id, wait_id, thread_task)?;
    for (task_id, wait_ids) in &in_request_chats {
        wake_in_request_chat(ports, run, agent, task_id.as_deref(), wait_ids, delivery_id);
    }
    if thread_task.is_some() {
        ports.emit_queue(&agent.id);
        ports.schedule_drain(&agent.id);
        return Ok(());
    }
    let snapshot = ports.ensure_snapshot(&agent.id, agent.thread_id.as_deref())?;
    ports.sync_mailbox_messages(&snapshot)?;
    ports.emit_conversation(&snapshot, Some(("routine.run-queued", json!({ "routineId": text(run, "routineId"), "runId": text(run, "id") }))))?;
    ports.emit_queue(&agent.id);
    ports.schedule_drain(&agent.id);
    Ok(())
}

/// `enqueueRun(run, waitId)`: the queued run (or the cancelled one when the usage limit skips it).
pub fn enqueue_run<P: RoutinePorts>(ports: &mut P, run: &Value, wait_id: Option<&str>) -> Res<Value> {
    let agent_id = text(run, "agentId").to_string();
    let routine_id = text(run, "routineId").to_string();
    let record = ports.get_record(&agent_id, &routine_id)?;
    if record.as_ref().is_some_and(|r| text(r, "limitPolicy") == "skip") && ports.usage_limited(&agent_id) {
        let cancelled = transition_run(ports, run, "cancelled", None)?;
        ports.state_changed(&agent_id);
        return Ok(cancelled);
    }
    ports.record_restart_activity();
    ports.prepare_delivery(&agent_id)?;
    let agent = ports.get_or_create_agent(&agent_id)?;
    match deliver(ports, run, &agent, record.as_ref(), wait_id) {
        Ok(queued) => Ok(queued),
        Err(cause) => {
            if ports.get_record(&agent_id, &routine_id)?.is_some() {
                transition_run(ports, run, "failed", Some(&cause))?;
            }
            ports.state_changed(&agent_id);
            Err(cause)
        }
    }
}

fn deliver<P: RoutinePorts>(ports: &mut P, run: &Value, agent: &AgentRef, record: Option<&Value>, wait_id: Option<&str>) -> Res<Value> {
    ports.validate_recipient()?;
    let wait_task = wait_id.and_then(|w| ports.side_thread_of_wait(&agent.id, w)).and_then(|t| ports.wait_thread(&agent.id, &t));
    let thread = match wait_task {
        Some(t) => Some(t),
        None if record.is_some_and(|r| text(r, "runIn") == "thread") => ports.routine_thread(&agent.id, text(run, "routineId"), text(run, "routineName")),
        None => None,
    };
    let mut payload = serde_json::Map::new();
    if let Some(task) = &thread {
        payload.insert("taskId".into(), json!(task));
    }
    payload.insert(
        "sender".into(),
        json!({ "kind": "routine", "routineId": text(run, "routineId"), "runId": text(run, "id"), "routineName": text(run, "routineName"), "scheduledFor": text(run, "scheduledFor") }),
    );
    payload.insert("recipientAgentIds".into(), json!([agent.id]));
    payload.insert("text".into(), json!(text(run, "instruction")));
    payload.insert("draftIds".into(), json!([]));
    payload.insert("replyToMessageId".into(), Value::Null);
    payload.insert("idempotencyKey".into(), json!(idempotency_key(run)));
    let Some(delivery_id) = ports.enqueue(&Value::Object(payload))? else {
        return Err("Unable to create the routine delivery.".into());
    };
    let run_id = text(run, "id");
    let queued: Option<Value> = if !ports.active_runs(&agent.id, text(run, "routineId"))?.iter().any(|e| text(e, "id") == run_id) {
        if ports.delivery_status(&delivery_id).as_deref() == Some("queued") {
            ports.cancel_now(&agent.id, &delivery_id);
        }
        ports.list_runs(&agent.id, text(run, "routineId"))?.into_iter().find(|e| text(e, "id") == run_id)
    } else {
        match ports.attach_delivery(run_id, &delivery_id) {
            Ok(v) => Some(v),
            Err(error) => {
                if ports.delivery_status(&delivery_id).as_deref() == Some("queued") {
                    ports.cancel_now(&agent.id, &delivery_id);
                }
                if ports.get_record(&agent.id, text(run, "routineId"))?.is_none() {
                    return Err(ROUTINE_GONE.into());
                }
                return Err(error);
            }
        }
    };
    if queued.as_ref().and_then(|q| q.get("deliveryId")).and_then(Value::as_str) != Some(delivery_id.as_str()) {
        ports.emit_queue(&agent.id);
        return Ok(queued.unwrap_or_else(|| {
            let mut cancelled = run.clone();
            cancelled["status"] = json!("cancelled");
            cancelled
        }));
    }
    finish_queued(ports, run, agent, thread.as_deref(), &delivery_id, wait_id)?;
    Ok(queued.unwrap_or(Value::Null))
}

/// `runtime:scheduler.*`: the pure helpers.
pub fn call(name: &str, p: &Value) -> Option<Result<Value, crate::service::ServiceError>> {
    let null = Value::Null;
    let str_of = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("");
    Some(Ok(match name {
        "queuedRunReason" => json!(queued_run_reason(str_of("hold"))),
        "waitWakeKey" => json!(wait_wake_key(str_of("runDeliveryId"), p.get("taskId").and_then(Value::as_str))),
        "skippedRuns" => skipped_runs(str_of("scheduledFor"), p.get("missed").unwrap_or(&null)),
        "idempotencyKey" => json!(idempotency_key(p.get("run").unwrap_or(&null))),
        _ => return None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected values are copied from the TypeScript source of routine-scheduler.ts (the functions are not exported).
    #[test]
    fn helpers() {
        assert_eq!(queued_run_reason("usage-limit"), "Waiting: the provider usage limit is reached. This run starts when the limit resets.");
        assert_eq!(queued_run_reason("x"), "Waiting in the agent's queue (x).");
        assert_eq!(wait_wake_key("d1", None), "routine-wait:d1:chat");
        assert_eq!(wait_wake_key("d1", Some("t")), "routine-wait:d1:t");
        assert_eq!(skipped_runs("s", &json!({"count": 3, "until": "u"})), json!({"scheduledFor": "s", "until": "u", "count": 3}));
        assert_eq!(skipped_runs("s", &json!({"count": 1000})), json!({"scheduledFor": "s", "moreThan": 999}));
        let mut m = DeliveryTimezones::default();
        for i in 0..10_002 {
            m.note(&format!("d{i}"), "UTC");
        }
        assert!(m.get("d0").is_none() && m.get("d1").is_none() && m.get("d2").is_some());
    }
}
