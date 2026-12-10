//! The calls of the task, wait and channel parts into the parts of other owners, in one place.
//!
//! Each function keeps the TS name and says its owner. A function whose owner has not landed its Rust part yet answers
//! as that part answers with no stored data (a read of an empty mailbox: no deliveries) or fails with
//! `error.app.notReady` (a write). When the owner lands it, only this file changes.
//!
//! Not landed (2026-12-10): the mailbox store (AGENT-MAILBOX: `MailboxStore`, `QueueControls`, `MailboxSync`), the drain
//! route (AGENT-ENGINES: `scheduleDrain`, `taskHold`), the delivery and turn parts (RT-WIRE3:
//! `#sendMessage`, `#interruptTurn`, `#steerAfterFailedStop`, `#forgetExecutionThread`, compaction),
//! the reader (AGENT-STORE: `ConversationReader`), attention (`expireDetached`), the memory review and the browser
//! (`threadClosed`, `forgetThread`, `unshareThread`).
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::Arc;

fn not_ready() -> AgentError {
    AgentError::text("error.app.notReady")
}

// ---- the mailbox (AGENT-MAILBOX) ----

/// `TaskWork` of `mailbox-store.ts`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TaskWork {
    /// `{ deliveryId, text, createdAt }`.
    pub queued_messages: Vec<Value>,
    /// `QueueDelivery[]`.
    pub queue: Vec<Value>,
    pub active: bool,
}

/// `mailbox.taskWork(agentId)`.
pub fn task_work(_host: &Arc<AgentHost>, _agent_id: &str) -> AgentResult<HashMap<String, TaskWork>> {
    Ok(HashMap::new())
}

/// `mailbox.awaitedThreadRequests()`: `[{ deliveryId, senderAgentId, taskId, messageId, recipientAgentId, status }]`.
pub fn awaited_thread_requests(_host: &Arc<AgentHost>) -> AgentResult<Vec<Value>> {
    Ok(Vec::new())
}

/// `mailbox.laneActive(agentId, taskId)`.
pub fn lane_active(_host: &Arc<AgentHost>, _agent_id: &str, _task_id: &str) -> AgentResult<bool> {
    Ok(false)
}

/// `mailbox.taskBusy(agentId, taskId)`.
pub fn task_busy(_host: &Arc<AgentHost>, _agent_id: &str, _task_id: &str) -> AgentResult<bool> {
    Ok(false)
}

/// `mailbox.taskIdForDelivery(deliveryId)`.
pub fn task_id_for_delivery(_host: &Arc<AgentHost>, _delivery_id: &str) -> AgentResult<Option<String>> {
    Ok(None)
}

/// `mailbox.deliveryForKey(key)`: the delivery context `{ message, delivery }`.
pub fn delivery_for_key(_host: &Arc<AgentHost>, _key: &str) -> AgentResult<Option<Value>> {
    Ok(None)
}

/// `mailbox.taskIdForKey(key)`.
pub fn task_id_for_key(_host: &Arc<AgentHost>, _key: &str) -> AgentResult<Option<String>> {
    Ok(None)
}

/// `mailbox.forgetIdempotencyKey(key)`.
pub fn forget_idempotency_key(_host: &Arc<AgentHost>, _key: &str) -> AgentResult<()> {
    Ok(())
}

/// `mailbox.getDelivery(deliveryId)`: the delivery context `{ message, delivery }`.
pub fn get_delivery(_host: &Arc<AgentHost>, _delivery_id: &str) -> AgentResult<Option<Value>> {
    Ok(None)
}

/// `mailbox.findDeliveriesByTurn(agentId, turnId)`: delivery contexts.
pub fn find_deliveries_by_turn(_host: &Arc<AgentHost>, _agent_id: &str, _turn_id: &str) -> AgentResult<Vec<Value>> {
    Ok(Vec::new())
}

/// `mailbox.openTeammateRequestIds(agentId, turnId)`.
pub fn open_teammate_request_ids(_host: &Arc<AgentHost>, _agent_id: &str, _turn_id: &str) -> AgentResult<Vec<String>> {
    Ok(Vec::new())
}

/// `mailbox.openRequestsHeldByTask(agentId, taskId)`.
pub fn open_requests_held_by_task(_host: &Arc<AgentHost>, _agent_id: &str, _task_id: &str) -> AgentResult<Vec<String>> {
    Ok(Vec::new())
}

/// `mailbox.requestSenderAgentId(requestId)`.
pub fn request_sender_agent_id(_host: &Arc<AgentHost>, _request_id: &str) -> AgentResult<Option<String>> {
    Ok(None)
}

/// `mailbox.taskRequesterIds(taskId)`.
pub fn task_requester_ids(_host: &Arc<AgentHost>, _task_id: &str) -> AgentResult<Vec<String>> {
    Ok(Vec::new())
}

/// `mailbox.requestsLeftByTask(agentId, taskId)`.
pub fn requests_left_by_task(_host: &Arc<AgentHost>, _agent_id: &str, _task_id: &str) -> AgentResult<Vec<String>> {
    Ok(Vec::new())
}

/// `mailbox.taskAwaitsTeammate(agentId, taskId)`.
pub fn task_awaits_teammate(_host: &Arc<AgentHost>, _agent_id: &str, _task_id: &str) -> AgentResult<bool> {
    Ok(false)
}

/// `mailbox.taskAwaitsAgent(agentId, taskId)`.
pub fn task_awaits_agent(_host: &Arc<AgentHost>, _agent_id: &str, _task_id: &str) -> AgentResult<bool> {
    Ok(false)
}

/// `mailbox.unfinishedTaskDeliveries()`: `[{ agentId, deliveryId, taskId, queued }]`.
pub fn unfinished_task_deliveries(_host: &Arc<AgentHost>) -> AgentResult<Vec<Value>> {
    Ok(Vec::new())
}

/// `mailbox.queuedTaskMessages(agentId, taskId, { teammateAnswers })`: `[{ deliveryId, ... }]`.
pub fn queued_task_messages(
    _host: &Arc<AgentHost>,
    _agent_id: &str,
    _task_id: &str,
    _teammate_answers: bool,
) -> AgentResult<Vec<Value>> {
    Ok(Vec::new())
}

/// `mailbox.draftName(draftId)`.
pub fn draft_name(_host: &Arc<AgentHost>, _draft_id: &str) -> AgentResult<Option<String>> {
    Ok(None)
}

/// `mailbox.enqueue(input)` (an Effect that fails with `MailboxOperationFailed`): the enqueued delivery contexts.
pub async fn enqueue(_host: &Arc<AgentHost>, _input: Value) -> AgentResult<Value> {
    Err(not_ready())
}

/// `mailbox.cancelNow(agentId, deliveryId)` (`storedSync`).
pub fn cancel_now(_host: &Arc<AgentHost>, _agent_id: &str, _delivery_id: &str) -> AgentResult<()> {
    Err(not_ready())
}

/// `mailbox.markTerminal(deliveryId, status, error)`.
pub async fn mark_terminal(_host: &Arc<AgentHost>, _delivery_id: &str, _status: &str, _error: &str) -> AgentResult<()> {
    Err(not_ready())
}

/// `mailbox.moveToTask(agentId, deliveryId, taskId)`.
pub async fn move_to_task(_host: &Arc<AgentHost>, _agent_id: &str, _delivery_id: &str, _task_id: &str) -> AgentResult<()> {
    Err(not_ready())
}

/// `mailbox.returnTaskAnswers(agentId, taskId)`: how many answers moved back to the main chat.
pub async fn return_task_answers(_host: &Arc<AgentHost>, _agent_id: &str, _task_id: &str) -> AgentResult<usize> {
    Ok(0)
}

/// `mailbox.deleteTaskMessages(agentId, taskId)`.
pub async fn delete_task_messages(_host: &Arc<AgentHost>, _agent_id: &str, _task_id: &str) -> AgentResult<()> {
    Ok(())
}

/// `mailbox.resolveAttachment(attachmentId)`: `{ path, name, mimeType }` of a stored file.
pub async fn resolve_attachment(_host: &Arc<AgentHost>, _attachment_id: &str) -> AgentResult<Option<Value>> {
    Ok(None)
}

/// `mailbox.stageGeneratedCopy({ sourcePath, name, mimeType, ownerAgentId, ownerThreadId })`: the staged attachment
/// summary.
pub async fn stage_generated_copy(_host: &Arc<AgentHost>, _input: Value) -> AgentResult<Value> {
    Err(not_ready())
}

/// `mailbox.persistGeneratedAttachmentsWith(staged, eventType, write)`: runs `write` in the transaction that stores the
/// staged files.
pub fn persist_generated_attachments_with<T>(
    _host: &Arc<AgentHost>,
    staged: &[String],
    _event_type: &str,
    write: impl FnOnce() -> AgentResult<T>,
) -> AgentResult<T> {
    if staged.is_empty() {
        return write();
    }
    Err(not_ready())
}

/// `mailbox.persistGeneratedAttachmentsWithConversation(chat, eventType, detail, staged)`: the stored conversation.
pub fn persist_generated_attachments_with_conversation(
    _host: &Arc<AgentHost>,
    _chat: &Value,
    _event_type: &str,
    _detail: &Value,
    _staged: &[String],
) -> AgentResult<Value> {
    Err(not_ready())
}

/// `mailbox.discardStagedGeneratedAttachments(staged)` (its failure is ignored by the callers).
pub async fn discard_staged_generated_attachments(_host: &Arc<AgentHost>, _staged: &[String]) -> AgentResult<()> {
    Ok(())
}

/// `QueueControls.cancelQueuedMessage(agentId, deliveryId)` (`AgentService.cancelQueuedMessage`).
pub async fn cancel_queued_message(_host: &Arc<AgentHost>, _agent_id: &str, _delivery_id: &str) -> AgentResult<()> {
    Err(not_ready())
}

/// `MailboxSync.emitQueue(agentId)`.
pub fn emit_queue(_host: &Arc<AgentHost>, _agent_id: &str) {}

// ---- the drain (AGENT-ENGINES) ----

/// `#drain.scheduleDrain(agentId)` (fire and forget).
pub fn schedule_drain(host: &Arc<AgentHost>, agent_id: &str) {
    host.schedule_drain(agent_id);
}

/// `#drain.endPlanContinuation(agentId, taskId)`. TypeScript runs it at once (nothing in it waits), so it runs at once
/// here too, on the agent thread, and not as a request of the drain queue (which would let the calls sent meanwhile run
/// first: the "races" replay of `tests/agent_tasks.rs`, a rename and a reopen beside a close). It is the drain
/// scheduler's own `endPlanContinuation` on the state of [`Engines::drain_read`] (it changes no scheduler state, only
/// calls ports): the plan ports are answered by the runtime service, as in a drain request, the others by the host's
/// port table.
///
/// [`Engines::drain_read`]: codebot_runtime::host_ports::engines::Engines::drain_read
pub fn end_plan_continuation(host: &Arc<AgentHost>, agent_id: &str, task_id: Option<&str>) -> AgentResult<()> {
    let engines = host.engines()?;
    let mut ports = PlanPorts {
        plan: codebot_runtime::host_ports::native::NativePorts::new(Arc::clone(engines.service())),
        host: crate::engine_routes::InlinePorts { host, scope: "drain" },
    };
    engines
        .drain_read(None, &mut ports, |drain, ports| drain.end_plan_continuation(ports, agent_id, task_id))
        .map_err(|error| match error {
            codebot_runtime::turn_lifecycle::TurnError::Port(message) => AgentError::new(message),
            codebot_runtime::turn_lifecycle::TurnError::Unsupported(why) => AgentError::new(why),
        })
}

/// The ports of [`end_plan_continuation`]: `planContinuation.*` from the runtime service, the rest from the host.
struct PlanPorts<'a> {
    plan: codebot_runtime::host_ports::native::NativePorts,
    host: crate::engine_routes::InlinePorts<'a>,
}

impl codebot_runtime::turn_lifecycle::TurnPorts for PlanPorts<'_> {
    fn call(&mut self, name: &str, args: &[Value]) -> codebot_runtime::turn_lifecycle::PortResult {
        match self.plan.call(name, args) {
            Some(answer) => answer,
            None => self.host.call(name, args),
        }
    }

    fn put_snapshot(&mut self, agent_id: &str, thread_id: &str, snapshot: &Value) {
        self.host.put_snapshot(agent_id, thread_id, snapshot);
    }
}

/// `#drain.taskHold(agentId, taskId)`: the reason the queued work of a task waits.
pub fn task_hold(host: &Arc<AgentHost>, agent_id: &str, task_id: &str) -> AgentResult<Option<String>> {
    Ok(crate::engine_routes::drain::task_hold(host, agent_id, task_id)?.map(str::to_string))
}

// ---- delivery and turns (RT-WIRE3) ----

/// `#sendMessage(input, sender, timezone, fromChrome)`.
pub async fn send_message(
    _host: &Arc<AgentHost>,
    _input: Value,
    _sender: Value,
    _timezone: Option<String>,
    _from_chrome: bool,
) -> AgentResult<Value> {
    Err(not_ready())
}

/// `#interruptTurn(agentId, turnId, threadId)` under `#steerAfterFailedStop(agentId, taskId, turnId, ..)`.
pub async fn stop_task_turn(
    _host: &Arc<AgentHost>,
    _agent_id: &str,
    _task_id: &str,
    _turn_id: &str,
    _thread_id: &str,
) -> AgentResult<()> {
    Err(not_ready())
}

/// `#turnAnswer(agentId, turnId, threadId)`: the final answer of a turn.
pub fn turn_answer(host: &Arc<AgentHost>, agent_id: &str, thread_id: &str, turn_id: &str) -> AgentResult<Option<String>> {
    crate::conversation::turn_answer(host, agent_id, turn_id, Some(thread_id))
}

/// `compactTaskContext({ agentId, taskId })` (the compaction part: `#compaction.reserve`, `request`, `heldThreads`).
pub async fn compact_task_context(_host: &Arc<AgentHost>, _agent_id: &str, _task_id: &str) -> AgentResult<()> {
    Err(not_ready())
}

/// `this.channels.store.assignmentForDelivery(deliveryId)`.
pub fn channel_assignment_for_delivery(host: &Arc<AgentHost>, delivery_id: &str) -> AgentResult<Option<Value>> {
    crate::channels::store::store(host).assignment_for_delivery(delivery_id)
}

/// `#messagePins.messagesDeleted(agentId)`.
pub fn pins_messages_deleted(host: &Arc<AgentHost>, agent_id: &str) {
    crate::pins::messages_deleted(host, agent_id);
}

/// One statement of the messaging catalogue (`db:messaging.q`, the SQL of `MessagingStore`): the first row (null when
/// none) or all rows.
fn messaging_query(host: &Arc<AgentHost>, op: &str, args: Vec<Value>) -> AgentResult<Value> {
    let input = serde_json::json!({ "op": op, "args": args });
    host.store()?.database().with(|db| codebot_db::messaging::call(db, "q", &input))
}

/// `messaging.store.linkForThread(threadId)`: the link row of the thread.
fn link_for_thread(host: &Arc<AgentHost>, thread_id: &str) -> AgentResult<Option<Value>> {
    let row = messaging_query(host, "linkForThread", vec![Value::from(thread_id)])?;
    Ok((!row.is_null()).then_some(row))
}

/// The link of a delivery's messaging origin (`mailbox.messagingOrigin(deliveryId).linkId`).
fn origin_link_id(host: &Arc<AgentHost>, delivery_id: &str) -> Option<String> {
    let origin = host.mailbox().with(|store| store.messaging_origin(delivery_id))?;
    origin.get("linkId").and_then(Value::as_str).map(str::to_string)
}

/// `this.messaging.inMessagingLane(agentId, threadId)`: false until the lanes install the mailbox probe
/// (`mailbox.useMessagingLane`, `agent-service.ts` "restore channel links": not the agent's own chat link and a
/// provider with `concurrentTurns`). The mailbox's default probe says true for every link, so reading the link here
/// alone would put every linked thread in a lane.
pub fn in_messaging_lane(_host: &Arc<AgentHost>, _agent_id: &str, _thread_id: &str) -> AgentResult<bool> {
    Ok(false)
}

/// `this.messaging.threadForDelivery(deliveryId)`: the thread of the delivery's messaging link.
pub fn lane_thread_for_delivery(host: &Arc<AgentHost>, delivery_id: &str) -> AgentResult<Option<String>> {
    let Some(link_id) = origin_link_id(host, delivery_id) else { return Ok(None) };
    let row = messaging_query(host, "link", vec![Value::from(link_id)])?;
    Ok(row.get("thread_id").and_then(Value::as_str).map(str::to_string))
}

/// `this.messaging.ownsDelivery(deliveryId)`: the delivery came from a messaging app.
pub fn lane_owns_delivery(host: &Arc<AgentHost>, delivery_id: &str) -> AgentResult<bool> {
    Ok(host.mailbox().with(|store| store.messaging_origin(delivery_id)).is_some())
}

/// `this.messaging.store.executionThreads()`: `{ id: agentId, threadId }` of each messaging link.
pub fn lane_execution_threads(host: &Arc<AgentHost>) -> AgentResult<Vec<Value>> {
    let rows = messaging_query(host, "executionThreads", Vec::new())?;
    Ok(rows
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| serde_json::json!({ "id": row["agent_id"], "threadId": row["thread_id"] }))
        .collect())
}

/// `this.messaging.deliverySettled(deliveryId, status)`: not yet (the lanes' turn state and their posts to the
/// messaging app are not ported); nothing is settled.
pub fn lane_delivery_settled(_host: &Arc<AgentHost>, _delivery_id: &str, _status: &str) -> AgentResult<()> {
    Ok(())
}

/// `this.messaging.store.linkForThread(threadId) !== null`.
pub fn lane_link_for_thread(host: &Arc<AgentHost>, thread_id: &str) -> AgentResult<bool> {
    Ok(link_for_thread(host, thread_id)?.is_some())
}

/// `this.channels.store.channelForThread(threadId) !== null`.
pub fn channel_for_thread(host: &Arc<AgentHost>, thread_id: &str) -> AgentResult<bool> {
    Ok(crate::channels::store::store(host).channel_for_thread(thread_id)?.is_some())
}

/// `this.channels.keepForRetry(deliveryId)` (the channel part, not yet in the tree).
pub fn keep_channel_delivery(_host: &Arc<AgentHost>, _delivery_id: &str) -> AgentResult<bool> {
    Ok(false)
}

/// `this.channels.requeueForLimit(deliveryId, continueWork)` (the channel part, not yet in the tree).
pub async fn requeue_channel_delivery(_host: &Arc<AgentHost>, _delivery_id: &str, _continue_work: bool) -> AgentResult<bool> {
    Ok(false)
}

/// The `hasOpenWait` hook: a wait of the agent asked by one of the deliveries, or woken by one.
pub fn has_open_wait(host: &Arc<AgentHost>, agent_id: &str, delivery_ids: &[String]) -> AgentResult<bool> {
    crate::waits::has_open_wait(host, agent_id, delivery_ids)
}

// ---- the routines (REV-BD) ----

/// `this.#routines.getRecord(agentId, routineId) !== null`.
pub fn owns_routine(_host: &Arc<AgentHost>, _agent_id: &str, _routine_id: &str) -> bool {
    false
}

/// `this.#routines.listRecordsFor(agentId).length > 0`.
pub fn has_routine(_host: &Arc<AgentHost>, _agent_id: &str) -> bool {
    false
}

/// `#forgetExecutionThread(threadId)`.
pub async fn forget_execution_thread(host: &Arc<AgentHost>, thread_id: &str) -> AgentResult<()> {
    host.conversation().with(host, |runtime| runtime.forget_execution_thread(thread_id)).map_err(AgentError::new)
}

// ---- the agent store (AGENT-STORE) ----

/// The ids of `listAgents()` (`#duplication.visibleAgents(store.list())`: without the agents that a duplication is
/// still making).
pub fn visible_agent_ids(host: &Arc<AgentHost>) -> AgentResult<Vec<String>> {
    Ok(host
        .store()?
        .list()
        .iter()
        .filter_map(|agent| agent.get("id").and_then(Value::as_str).map(str::to_string))
        .collect())
}

// ---- reads (AGENT-STORE) ----

/// `#reader.readThread(memberId, threadId, options)`: `{ unreadCount, ... }` (`ConversationReadState`).
pub fn read_thread(_host: &Arc<AgentHost>, _member_id: &str, _thread_id: &str, _options: &Value) -> AgentResult<Map<String, Value>> {
    Err(not_ready())
}

/// `#reader.markThreadRead(memberId, threadId, throughMessageId, options)`.
pub fn mark_thread_read(
    _host: &Arc<AgentHost>,
    _member_id: &str,
    _thread_id: &str,
    _through_message_id: &str,
    _options: &Value,
) -> AgentResult<Map<String, Value>> {
    Err(not_ready())
}

/// `HostService.#currentAgentReaderId()`.
pub fn current_reader_id(_host: &Arc<AgentHost>) -> AgentResult<String> {
    Err(not_ready())
}

/// `HostService.conversationSender()`: the sender of a message from this app.
pub fn conversation_sender(_host: &Arc<AgentHost>) -> AgentResult<Value> {
    Ok(Value::Null)
}

// ---- attention, memory review, browser ----

/// `#attention.expireDetached(agentId, threadId)` (AGENT-ATTN).
pub fn expire_detached(_host: &Arc<AgentHost>, _agent_id: &str, _thread_id: &str) {}

/// `#memoryReview.threadClosed(agentId, threadId)`.
pub async fn memory_thread_closed(_host: &Arc<AgentHost>, _agent_id: &str, _thread_id: &str) -> AgentResult<()> {
    Ok(())
}

/// `#memoryReview.forgetThread(agentId, threadId)`.
pub async fn memory_forget_thread(_host: &Arc<AgentHost>, _agent_id: &str, _thread_id: &str) -> AgentResult<()> {
    Ok(())
}

/// `#browser.unshareThread(threadId)`.
pub fn unshare_browser_thread(_host: &Arc<AgentHost>, _thread_id: &str) {}

// ---- the host settings (HOSTADMIN) ----

/// `HOST_TURN_LIMITS_PREFERENCE_FILE`.
const HOST_TURN_LIMITS_FILE: &str = "codebot-host-turn-limits-v1.json";

/// `AGENT_TASK_LIMIT_DEFAULT`.
pub const AGENT_TASK_LIMIT_DEFAULT: u32 = 4;

/// `HOST_AGENT_TASK_LIMIT_MAX`.
const HOST_AGENT_TASK_LIMIT_MAX: f64 = 64.0;

/// `hostTurnLimits.agentTaskLimit()`: the saved limit of the host settings (`version: 1`, an integer 1 to 64), else
/// `AGENT_TASK_LIMIT_DEFAULT`. The preference store of the app keeps the file as it saved it, so the file is read.
pub fn default_task_limit(host: &Arc<AgentHost>) -> u32 {
    let path = host.user_data().join(HOST_TURN_LIMITS_FILE);
    let Ok(text) = std::fs::read_to_string(path) else {
        return AGENT_TASK_LIMIT_DEFAULT;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
        return AGENT_TASK_LIMIT_DEFAULT;
    };
    if parsed.get("version").and_then(Value::as_f64) != Some(1.0) {
        return AGENT_TASK_LIMIT_DEFAULT;
    }
    match parsed.get("agentTaskLimit").and_then(Value::as_f64) {
        Some(limit) if limit.fract() == 0.0 && (1.0..=HOST_AGENT_TASK_LIMIT_MAX).contains(&limit) => limit as u32,
        _ => AGENT_TASK_LIMIT_DEFAULT,
    }
}
