//! The decisions of `TurnLifecycle` that need no provider and no async: `isStreamingDelta`, `#planContinues`,
//! `#mayContinue` and `continuesAfterProviderExit`. Built against the [`TurnDecisionPorts`] trait; replayed against the
//! real `TurnLifecycle` class (`tests/turn_core.rs`, fixture `turn-core.json`). The rest of the turn lifecycle (the
//! notification loop, `completeTurn`, the compaction deadline) is not here: see "What is left of S6" in the status file.

use crate::plan_continuation::waits_for_user;
use serde_json::Value;

/// What `#planContinues` asks of the rest of the runtime. Every call is one TS call, in the same order.
pub trait TurnDecisionPorts {
    /// `plan continuation limit` (`#planContinuation.limit`).
    fn plan_limit(&mut self) -> i64;
    /// `mailbox.answersRequestOf(agentId, messageId)`.
    fn answers_request_of(&mut self, agent_id: &str, message_id: &str) -> bool;
    /// `hooks.turnStopped(agentId, taskId, turnId)`.
    fn turn_stopped(&mut self, agent_id: &str, task_id: Option<&str>, turn_id: &str) -> bool;
    /// `hooks.hasOpenWait(agentId, deliveryIds)`.
    fn has_open_wait(&mut self, agent_id: &str, delivery_ids: &[String]) -> bool;
    /// `attention.hasAttentionFor(agentId)`.
    fn has_attention_for(&mut self, agent_id: &str) -> bool;
    /// `mailbox.laneQueuedIds(agentId, taskId).length`.
    fn lane_queued_count(&mut self, agent_id: &str, task_id: Option<&str>) -> usize;
    /// `mailbox.getDelivery(deliveryId)`: the delivery context.
    fn delivery_context(&mut self, delivery_id: &str) -> Option<Value>;
}

/// The mode of the finish check (`FinishCheckMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishMode {
    No,
    Only,
    Allowed,
}

impl FinishMode {
    pub fn as_str(self) -> &'static str {
        match self {
            FinishMode::No => "no",
            FinishMode::Only => "only",
            FinishMode::Allowed => "allowed",
        }
    }
}

/// `isStreamingDelta(method)`.
pub fn is_streaming_delta(method: &str) -> bool {
    matches!(method, "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" | "item/reasoning/summaryPartAdded" | "item/agentMessage/delta")
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// `#mayContinue(agentId, taskId, turnId, deliveries)`; the checks stop at the first that fails.
pub fn may_continue<P: TurnDecisionPorts>(ports: &mut P, agent_id: &str, task_id: Option<&str>, turn_id: &str, deliveries: &[Value]) -> bool {
    if ports.turn_stopped(agent_id, task_id, turn_id) {
        return false;
    }
    let ids: Vec<String> = deliveries.iter().map(|d| text(&d["delivery"], "id").unwrap_or("").to_string()).collect();
    if ports.has_open_wait(agent_id, &ids) {
        return false;
    }
    if ports.has_attention_for(agent_id) {
        return false;
    }
    ports.lane_queued_count(agent_id, task_id) == 0
}

/// `#planContinues(agentId, taskId, turnId, deliveries, answer)`.
pub fn plan_continues<P: TurnDecisionPorts>(ports: &mut P, agent_id: &str, task_id: Option<&str>, turn_id: &str, deliveries: &[Value], answer: Option<&str>) -> FinishMode {
    if deliveries.is_empty() || ports.plan_limit() <= 0 {
        return FinishMode::No;
    }
    for context in deliveries {
        let delivery = &context["delivery"];
        let sender = &delivery["sender"];
        let kind = text(sender, "kind");
        let ok = context.get("channelId").is_none_or(Value::is_null)
            && (kind == Some("user")
                || (kind == Some("agent") && (text(sender, "agentId") == Some(agent_id) || ports.answers_request_of(agent_id, text(delivery, "messageId").unwrap_or("")))));
        if !ok {
            return FinishMode::No;
        }
    }
    if !may_continue(ports, agent_id, task_id, turn_id, deliveries) {
        return FinishMode::No;
    }
    if waits_for_user(answer) { FinishMode::Only } else { FinishMode::Allowed }
}

/// `continuesAfterProviderExit(agentId, turnId, deliveryIds)`.
pub fn continues_after_provider_exit<P: TurnDecisionPorts>(ports: &mut P, agent_id: &str, turn_id: &str, delivery_ids: &[String]) -> bool {
    let contexts: Vec<Value> = delivery_ids.iter().filter_map(|id| ports.delivery_context(id)).collect();
    contexts.len() == delivery_ids.len() && plan_continues(ports, agent_id, None, turn_id, &contexts, None) == FinishMode::Allowed
}
