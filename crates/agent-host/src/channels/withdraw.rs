//! `ChannelService.withdrawRequests(channelId, requests)` (`src/backend/channel-service.ts`): the requests of a routine
//! that was deleted (or a request that has no routine any more) leave the channel when no work started on them.
use super::commands::publish;
use super::store::{active_assignment, store};
use super::writes::ChannelChange;
use crate::error::AgentResult;
use crate::host::AgentHost;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub fn withdraw_requests(host: &Arc<AgentHost>, channel_id: &str, requests: &HashSet<String>) -> AgentResult<()> {
    if requests.is_empty() {
        return Ok(());
    }
    let channels = store(host);
    let assignments = channels.assignments(channel_id)?;
    let all_tasks = channels.tasks(channel_id)?;
    let tasks: Vec<&Value> = all_tasks.iter().filter(|task| requests.contains(s(task, "requestMessageId"))).collect();
    let request_of: HashMap<&str, &str> = tasks.iter().map(|task| (s(task, "id"), s(task, "requestMessageId"))).collect();
    let delivery_status = |delivery_id: &str| -> Option<String> {
        let context = host.mailbox().with(|mailbox| mailbox.get_delivery(delivery_id)).ok().flatten()?;
        context.pointer("/delivery/status").and_then(Value::as_str).map(str::to_owned)
    };
    let ran = |item: &Value| -> bool {
        if !s(item, "turnId").is_empty() || matches!(s(item, "state"), "running" | "completed") {
            return true;
        }
        let delivery = s(item, "deliveryId");
        if delivery.is_empty() {
            return false;
        }
        delivery_status(delivery).is_some_and(|status| status != "queued" && status != "cancelled")
    };
    let started = |item: &Value| -> bool {
        let request = s(item, "requestMessageId");
        if !request.is_empty() && request_of.get(s(item, "taskId")) != Some(&request) {
            return false;
        }
        ran(item)
    };
    let held: HashSet<&str> = assignments.iter().filter(|item| started(item)).map(|item| s(item, "taskId")).collect();
    let parent_of: HashMap<&str, Option<&str>> = all_tasks.iter().map(|task| (s(task, "id"), task.get("parentTaskId").and_then(Value::as_str))).collect();
    let legacy_ran: HashSet<&str> = assignments.iter().filter(|item| s(item, "requestMessageId").is_empty() && ran(item)).map(|item| s(item, "taskId")).collect();
    let under_legacy_run = |task: &Value| -> bool {
        let mut seen = HashSet::new();
        let mut id = task.get("parentTaskId").and_then(Value::as_str);
        while let Some(current) = id {
            if !seen.insert(current) {
                break;
            }
            if legacy_ran.contains(current) {
                return true;
            }
            id = parent_of.get(current).copied().flatten();
        }
        false
    };
    let mut begun: HashSet<&str> = tasks
        .iter()
        .filter(|task| held.contains(s(task, "id")) || (s(task, "state") != "queued" && s(task, "state") != "cancelled") || under_legacy_run(task))
        .map(|task| s(task, "requestMessageId"))
        .collect();
    for item in &assignments {
        let request = s(item, "requestMessageId");
        if !request.is_empty() && requests.contains(request) && ran(item) {
            begun.insert(request);
        }
    }
    let pending: Vec<&Value> = tasks.iter().copied().filter(|task| s(task, "state") == "queued" && !begun.contains(s(task, "requestMessageId"))).collect();
    if pending.is_empty() {
        return Ok(());
    }
    let pending_ids: HashSet<&str> = pending.iter().map(|task| s(task, "id")).collect();
    let withdrawn: Vec<&Value> = assignments
        .iter()
        .filter(|item| {
            active_assignment(item)
                && pending_ids.contains(s(item, "taskId"))
                && !s(item, "deliveryId").is_empty()
                && (s(item, "requestMessageId").is_empty() || request_of.get(s(item, "taskId")) == Some(&s(item, "requestMessageId")))
        })
        .collect();
    for item in &withdrawn {
        let delivery = s(item, "deliveryId");
        if delivery_status(delivery).as_deref() != Some("cancelled") {
            host.mailbox().with(|mailbox| mailbox.cancel_now(s(item, "agentId"), delivery))?;
        }
    }
    let assignments_out: Vec<Value> = withdrawn.iter().map(|item| { let mut item = (*item).clone(); item["state"] = json!("interrupted"); item }).collect();
    let tasks_out: Vec<Value> = pending
        .iter()
        .map(|task| {
            let mut task = (*task).clone();
            task["state"] = json!("cancelled");
            task["revision"] = json!(task["revision"].as_i64().unwrap_or(0) + 1);
            task
        })
        .collect();
    let channel = channels.channel(channel_id)?;
    channels.update(&channel, ChannelChange { tasks: tasks_out, assignments: assignments_out, ..ChannelChange::default() }, None)?;
    for item in &withdrawn {
        host.channels().dispatch.resolve_assignment_terminal(s(item, "id"));
    }
    publish(host, channel_id)?;
    if !withdrawn.is_empty() {
        let hooks = super::hooks(host);
        for agent in hooks.agents() {
            if let Some(id) = agent["id"].as_str() {
                hooks.schedule(id);
            }
        }
    }
    Ok(())
}
