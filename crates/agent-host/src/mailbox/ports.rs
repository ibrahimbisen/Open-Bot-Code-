//! The `mailbox.*` engine ports: `MailboxStore` as the turn engine (and the drain and boot routes) reach it through
//! `HostPortServer` (`src/backend/agent/rust-host-ports.ts`, with the `adapt` rules of `rust-turn-route.ts`).
//!
//! The arguments arrive as JSON: an argument the engine left out is `undefined` in TypeScript and `None` here; a
//! `null` argument at a place with a default value takes the default (`withDefaults`). An array where TypeScript wants
//! a set becomes one (`withSetAt`). The answers are JSON (`encode`: `undefined` is `null`). An error answers its text,
//! as `failureText` gives it.
use super::{EnqueueInput, Io, MailboxStore};
use crate::error::AgentError;
use crate::host::AgentHost;
use crate::ports::{Answer, PortRequest, PortResult};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{Arc, Weak};

/// A port that runs at once with the store.
type Query = fn(&mut MailboxStore, &PortRequest<'_>) -> PortResult;

pub(super) fn not_ready() -> String {
    AgentError::text("error.app.notReady").message
}

fn alive(host: &Weak<AgentHost>) -> Result<Arc<AgentHost>, String> {
    host.upgrade().ok_or_else(not_ready)
}

/// A text argument (`""` when it is not a text: TypeScript then finds nothing for it).
fn text<'a>(request: &'a PortRequest<'_>, index: usize) -> &'a str {
    request.arg(index).as_str().unwrap_or("")
}

/// A `string | null` argument.
fn nullable<'a>(request: &'a PortRequest<'_>, index: usize) -> Option<&'a str> {
    request.arg(index).as_str()
}

/// A `string | null` argument that may be left out (`taskId?: string | null`): `None` when it is `undefined`.
fn optional<'a>(request: &'a PortRequest<'_>, index: usize) -> Option<Option<&'a str>> {
    request.args.get(index).map(Value::as_str)
}

/// A boolean argument with the default `false`.
fn flag(request: &PortRequest<'_>, index: usize) -> bool {
    request.arg(index).as_bool().unwrap_or(false)
}

/// `withSetAt`: an array argument as a set (anything else: empty).
fn set_of(request: &PortRequest<'_>, index: usize) -> Option<HashSet<String>> {
    request
        .arg(index)
        .as_array()
        .map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect())
}

fn strings(request: &PortRequest<'_>, index: usize) -> Vec<String> {
    request
        .arg(index)
        .as_array()
        .map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn opt(value: Option<String>) -> Value {
    value.map_or(Value::Null, Value::String)
}

fn list(values: Vec<String>) -> Value {
    Value::Array(values.into_iter().map(Value::String).collect())
}

fn failed(error: AgentError) -> String {
    error.message
}

fn done(result: Result<(), AgentError>) -> PortResult {
    result.map(|()| Value::Null).map_err(failed)
}

/// The ports that answer at once, by name.
const QUERIES: &[(&str, Query)] = &[
    ("mailbox.answersHandledRequest", |m, r| Ok(json!(m.answers_handled_request(text(r, 0))))),
    ("mailbox.answersRequestOf", |m, r| Ok(json!(m.answers_request_of(text(r, 0), text(r, 1))))),
    ("mailbox.answerTaskId", |m, r| Ok(opt(m.answer_task_id(text(r, 0), text(r, 1), &strings(r, 2))))),
    ("mailbox.awaitsTeammate", |m, r| {
        Ok(json!(m.awaits_teammate(text(r, 0), nullable(r, 1), set_of(r, 2).as_ref())))
    }),
    ("mailbox.chainOriginAgentId", |m, r| Ok(opt(m.chain_origin_agent_id(text(r, 0))))),
    ("mailbox.channelLanes", |m, r| Ok(list(m.channel_lanes(text(r, 0), flag(r, 1))))),
    ("mailbox.completedDeliveriesOfTurn", |m, r| {
        m.completed_deliveries_of_turn(text(r, 0), text(r, 1)).map(Value::Array).map_err(failed)
    }),
    ("mailbox.expectsReply", |m, r| Ok(json!(m.expects_reply(text(r, 0))))),
    ("mailbox.findDeliveriesByTurn", |m, r| {
        m.find_deliveries_by_turn(text(r, 0), text(r, 1)).map(Value::Array).map_err(failed)
    }),
    ("mailbox.followsUpOwnAnswer", |m, r| Ok(json!(m.follows_up_own_answer(r.arg(0))))),
    ("mailbox.getDelivery", |m, r| m.get_delivery(text(r, 0)).map(Option::unwrap_or_default).map_err(failed)),
    ("mailbox.hasAgentMessageFromTurnTo", |m, r| {
        let requests = set_of(r, 3).unwrap_or_default();
        Ok(json!(m.has_agent_message_from_turn_to(text(r, 0), text(r, 1), text(r, 2), &requests)))
    }),
    ("mailbox.hasAgentReplyOrRequestFromTurnTo", |m, r| {
        let requests = set_of(r, 3).unwrap_or_default();
        Ok(json!(m.has_agent_reply_or_request_from_turn_to(text(r, 0), text(r, 1), text(r, 2), &requests)))
    }),
    ("mailbox.hasOwnReplyFrom", |m, r| Ok(json!(m.has_own_reply_from(text(r, 0))))),
    ("mailbox.hasReplyFrom", |m, r| Ok(json!(m.has_reply_from(text(r, 0), text(r, 1))))),
    ("mailbox.hasRequestFromTurn", |m, r| Ok(json!(m.has_request_from_turn(text(r, 0), text(r, 1))))),
    ("mailbox.heldByTask", |m, r| {
        let except = set_of(r, 2).unwrap_or_default();
        Ok(json!(m.held_by_task(text(r, 0), text(r, 1), &except, None)))
    }),
    ("mailbox.heldRequestIdsOf", |m, r| Ok(list(m.held_request_ids_of(text(r, 0))))),
    ("mailbox.isAgentSetupDelivery", |m, r| Ok(json!(m.is_agent_setup_delivery(text(r, 0))))),
    ("mailbox.isWelcomeDelivery", |m, r| Ok(json!(m.is_welcome_delivery(text(r, 0))))),
    ("mailbox.laneActive", |m, r| Ok(json!(m.lane_active(text(r, 0), nullable(r, 1))))),
    ("mailbox.laneIdForDelivery", |m, r| Ok(opt(m.lane_id_for_delivery(text(r, 0))))),
    ("mailbox.laneQueuedIds", |m, r| Ok(list(m.lane_queued_ids(text(r, 0), nullable(r, 1))))),
    ("mailbox.markRunning", |m, r| done(m.mark_running(text(r, 0), text(r, 1)))),
    ("mailbox.markStarting", |m, r| done(m.mark_starting(text(r, 0)))),
    ("mailbox.markTerminal", |m, r| done(m.mark_terminal(text(r, 0), text(r, 1), nullable(r, 2)))),
    ("mailbox.moveSteerToTurn", |m, r| m.move_steer_to_turn(text(r, 0), text(r, 1)).map(Value::Bool).map_err(failed)),
    ("mailbox.nextQueued", |m, r| m.next_queued(text(r, 0), nullable(r, 1)).map(Option::unwrap_or_default).map_err(failed)),
    ("mailbox.planContinuationsToStartWith", |m, r| {
        m.plan_continuations_to_start_with(text(r, 0)).map(Value::Array).map_err(failed)
    }),
    ("mailbox.queuedTaskIds", |m, r| Ok(list(m.queued_task_ids(text(r, 0))))),
    ("mailbox.reactionFor", |m, r| {
        let actor = Some(r.arg(2)).filter(|actor| !actor.is_null());
        Ok(opt(m.reaction_for(text(r, 0), text(r, 1), actor)))
    }),
    ("mailbox.repliesToStartWith", |m, r| m.replies_to_start_with(text(r, 0)).map(Value::Array).map_err(failed)),
    ("mailbox.requesterIds", |m, r| Ok(list(m.requester_ids(text(r, 0))))),
    ("mailbox.requestSenderAgentId", |m, r| Ok(opt(m.request_sender_agent_id(text(r, 0))))),
    ("mailbox.requestsHeldByTask", |m, r| Ok(list(m.requests_held_by_task(text(r, 0), text(r, 1))))),
    ("mailbox.requeueAfterRestart", |m, r| {
        m.requeue_after_restart(text(r, 0), flag(r, 1)).map(Value::Bool).map_err(failed)
    }),
    ("mailbox.requeueForPlan", |m, r| done(m.requeue_for_plan(text(r, 0), text(r, 1)))),
    ("mailbox.requeueRefused", |m, r| {
        let resume = Some(r.arg(1).clone()).filter(|resume| super::state::js_truthy(Some(resume)));
        done(m.requeue_refused(text(r, 0), resume, flag(r, 2)))
    }),
    ("mailbox.restoreQueued", |m, r| done(m.restore_queued(text(r, 0)))),
    ("mailbox.restoreUnsteered", |m, r| done(m.restore_unsteered(text(r, 0), text(r, 1)))),
    ("mailbox.routineDeliveryOfRequest", |m, r| {
        m.routine_delivery_of_request(text(r, 0), text(r, 1)).map(Option::unwrap_or_default).map_err(failed)
    }),
    ("mailbox.settlePlanContinuations", |m, r| {
        m.settle_plan_continuations(text(r, 0), optional(r, 1)).map(list).map_err(failed)
    }),
    ("mailbox.sideLanes", |m, r| Ok(list(m.side_lanes(text(r, 0), flag(r, 1))))),
    ("mailbox.startingDeliveriesForAgent", |m, r| {
        m.starting_deliveries_for_agent(text(r, 0), optional(r, 1)).map(Value::Array).map_err(failed)
    }),
    ("mailbox.startingDeliveryForAgent", |m, r| {
        m.starting_delivery_for_agent(text(r, 0), optional(r, 1)).map(Option::unwrap_or_default).map_err(failed)
    }),
    ("mailbox.steeredIntoOtherWork", |m, r| Ok(json!(m.steered_into_other_work(text(r, 0))))),
    ("mailbox.stillWorkingRecipients", |m, r| Ok(list(m.still_working_recipients(text(r, 0), text(r, 1))))),
    ("mailbox.taskAwaitsTeammate", |m, r| Ok(json!(m.task_awaits_teammate(text(r, 0), text(r, 1))))),
    ("mailbox.taskBusy", |m, r| Ok(json!(m.task_busy(text(r, 0), text(r, 1))))),
    ("mailbox.taskIdForDelivery", |m, r| Ok(opt(m.task_id_for_delivery(text(r, 0))))),
    ("mailbox.taskRunsInProvider", |m, r| Ok(json!(m.task_runs_in_provider(text(r, 0), text(r, 1))))),
    ("mailbox.taskStillWorks", |m, r| Ok(json!(m.task_still_works(text(r, 0), text(r, 1))))),
    ("mailbox.teammateStillWorks", |m, r| Ok(json!(m.teammate_still_works(text(r, 0), nullable(r, 1))))),
    ("mailbox.unansweredRecipients", |m, r| Ok(list(m.unanswered_recipients(text(r, 0))))),
    ("mailbox.unresolvedDeliveries", |m, _| m.unresolved_deliveries().map(Value::Array).map_err(failed)),
    ("mailbox.userMessagesToStartWith", |m, r| {
        m.user_messages_to_start_with(text(r, 0)).map(Value::Array).map_err(failed)
    }),
];

/// The names of the `mailbox.*` ports (the queries, `answerFailedRequest`, `enqueue`, `verifyDeliveryAttachments`).
pub fn port_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = QUERIES.iter().map(|(name, _)| *name).collect();
    names.extend(["mailbox.answerFailedRequest", "mailbox.enqueue", "mailbox.verifyDeliveryAttachments"]);
    names
}

/// Registers the `mailbox.*` ports in `scope` (RT-WIRE3 calls it for "turns", AGENT-ENGINES for drain and boot).
pub fn register_ports(host: &Arc<AgentHost>, scope: &'static str) {
    let ports = host.ports();
    for (name, query) in QUERIES {
        let weak = Arc::downgrade(host);
        let query = *query;
        ports.answer(scope, name, move |request| {
            let host = alive(&weak)?;
            host.mailbox().with(|store| query(store, request))
        });
    }
    let weak = Arc::downgrade(host);
    // The `adapt` rule: `taskOpen` is `hooks.taskOpen`, `agentExists` is `store.has`; `recovered` and `temporary` are
    // true only when they are `true`.
    ports.answer(scope, "mailbox.answerFailedRequest", move |request| {
        let host = alive(&weak)?;
        let delivery_id = text(request, 0).to_string();
        let recovered = request.arg(3) == &Value::Bool(true);
        let temporary = request.arg(4) == &Value::Bool(true);
        let task_open = |task_id: &str| host.mailbox().task_open(task_id);
        let agent_exists = |agent_id: &str| host.store().is_ok_and(|store| store.has(agent_id));
        host.mailbox()
            .answer_failed_request(&delivery_id, task_open, agent_exists, recovered, temporary)
            .map(opt)
            .map_err(failed)
    });
    let weak = Arc::downgrade(host);
    ports.answer_async(scope, "mailbox.enqueue", move |request| {
        let input = EnqueueInput::from_value(request.arg(0));
        let weak = weak.clone();
        Answer::Later(Box::pin(async move {
            let host = alive(&weak)?;
            host.mailbox().enqueue(input, Io::Spawn).await.map_err(failed)
        }))
    });
    let weak = Arc::downgrade(host);
    ports.answer_async(scope, "mailbox.verifyDeliveryAttachments", move |request| {
        let delivery_id = text(request, 0).to_string();
        let weak = weak.clone();
        Answer::Later(Box::pin(async move {
            let host = alive(&weak)?;
            host.mailbox().verify_delivery_attachments(&delivery_id, Io::Spawn).await.map(|()| Value::Null).map_err(failed)
        }))
    });
}
