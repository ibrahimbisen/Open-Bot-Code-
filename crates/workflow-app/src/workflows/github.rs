//! `WorkflowGitHubStore` (src/backend/workflows/workflow-github-store.ts) on the Rust statement catalogue
//! (`db:workflows.q`): the history of a workflow's GitHub triggers (`history`) and the reads and writes of the run
//! engine (run items, open runs, bot runs, actions, waiting deliveries).
use super::store::{checked, rows};
use crate::db::{optional_number, optional_string, required_number, required_string};
use crate::fail::{Failure, Outcome};
use codebot_db::store::CodeBotDb;
use codebot_workflows::answers::js_number_value;
use serde_json::{Value, json};

pub const EVENTS: &[&str] = &[
    "issue.opened",
    "issue.closed",
    "issue.labeled",
    "pr.opened",
    "pr.updated",
    "pr.reviewRequested",
    "pr.reviewSubmitted",
    "pr.checksFailed",
    "pr.merged",
    "comment",
    "mention",
    "assigned",
];
pub const DELIVERY_OUTCOMES: &[&str] = &["started", "waiting", "skipped"];
pub const SKIP_REASONS: &[&str] = &["filter", "self", "chain", "offline", "refused"];

fn all(db: &CodeBotDb, op: &str, args: Value) -> Outcome<Vec<Value>> {
    rows(codebot_db::workflow_runs::call(db, "q", &json!({ "op": op, "args": args })).map_err(Failure::from)?)
}

/// `toItem`.
fn to_item(row: &Value) -> Outcome<Value> {
    Ok(json!({
        "repository": required_string(row, "repository")?,
        "number": js_number_value(required_number(row, "number")?),
        "pullRequest": required_number(row, "pull_request")? == 1.0,
        "title": required_string(row, "title")?,
    }))
}

/// `toDelivery`.
fn to_delivery(row: &Value) -> Outcome<Value> {
    let number = optional_number(row, "number")?;
    let reason = if row.get("reason").is_none_or(Value::is_null) {
        Value::Null
    } else {
        Value::String(checked(row, "reason", SKIP_REASONS)?)
    };
    Ok(json!({
        "id": required_string(row, "delivery_id")?,
        "nodeId": required_string(row, "node_id")?,
        "event": checked(row, "event", EVENTS)?,
        "item": if number.is_none() { Value::Null } else { to_item(row)? },
        "receivedAt": required_string(row, "received_at")?,
        "outcome": checked(row, "outcome", DELIVERY_OUTCOMES)?,
        "reason": reason,
        "runId": optional_string(row, "run_id")?,
    }))
}

/// `history(workflowId)`: `{ deliveries, runs }`.
pub fn history(db: &CodeBotDb, workflow_id: &str) -> Outcome<Value> {
    let deliveries: Vec<Value> =
        all(db, "ghHistoryDeliveries", json!([workflow_id]))?.iter().map(to_delivery).collect::<Outcome<_>>()?;
    let runs: Vec<Value> = all(db, "ghHistoryRuns", json!([workflow_id, workflow_id]))?
        .iter()
        .map(|row| Ok(json!({ "runId": required_string(row, "run_id")?, "item": to_item(row)? })))
        .collect::<Outcome<_>>()?;
    Ok(json!({ "deliveries": deliveries, "runs": runs }))
}

// ------------------------------------------------------------------------------------------- run engine

/// `WORKFLOW_GITHUB_DELIVERY_LIMIT`.
const DELIVERY_LIMIT: i64 = 50;
/// `GITHUB_ACTION_STATUSES`.
const ACTION_STATUSES: &[&str] = &["sending", "done"];

fn get(db: &CodeBotDb, op: &str, args: Value) -> Outcome<Option<Value>> {
    Ok(super::store::row(codebot_db::workflow_runs::call(db, "q", &json!({ "op": op, "args": args })).map_err(Failure::from)?))
}

fn exec(db: &CodeBotDb, op: &str, args: Value) -> Outcome<()> {
    codebot_db::workflow_runs::call(db, "q", &json!({ "op": op, "args": args })).map_err(Failure::from)?;
    Ok(())
}

/// `runItem(runId)`: `WorkflowGitHubItem` of a run a GitHub event started.
pub fn run_item(db: &CodeBotDb, run_id: &str) -> Outcome<Option<Value>> {
    get(db, "ghRunItem", json!([run_id]))?.as_ref().map(to_item).transpose()
}

/// `runOpen(workflowId, item)`.
pub fn run_open(db: &CodeBotDb, workflow_id: &str, item: &Value) -> Outcome<bool> {
    Ok(get(db, "ghRunOpen", json!([workflow_id, item["repository"], item["number"]]))?.is_some())
}

/// `botRunsSince(item, since)`.
pub fn bot_runs_since(db: &CodeBotDb, item: &Value, since: &str) -> Outcome<f64> {
    let row = get(db, "ghBotRunsSince", json!([item["repository"], item["number"], since]))?.unwrap_or(Value::Null);
    required_number(&row, "count")
}

/// `runWrite(run)`: the Rust call of `addRun` (`{ runId, workflowId, nodeId, deliveryId, item, causedByBot, startedAt }`).
pub fn run_write(run: &Value) -> Value {
    let item = &run["item"];
    let args = json!([
        run["runId"],
        run["workflowId"],
        run["nodeId"],
        run["deliveryId"],
        item["repository"],
        item["number"],
        i64::from(item["pullRequest"] == Value::Bool(true)),
        item["title"],
        i64::from(run["causedByBot"] == Value::Bool(true)),
        run["startedAt"],
    ]);
    json!({ "op": "q", "input": { "op": "ghAddRun", "args": args } })
}

/// `GitHubActionRecord`: `{ stepId, number, status, objectKeys }`.
pub struct ActionRecord {
    pub step_id: String,
    pub number: Option<f64>,
    pub status: String,
}

/// `action(actionKey)`.
pub fn action(db: &CodeBotDb, action_key: &str) -> Outcome<Option<ActionRecord>> {
    let Some(row) = get(db, "ghAction", json!([action_key]))? else { return Ok(None) };
    let record = ActionRecord {
        step_id: required_string(&row, "step_id")?,
        number: optional_number(&row, "number")?,
        status: checked(&row, "status", ACTION_STATUSES)?,
    };
    optional_string(&row, "object_id")?;
    Ok(Some(record))
}

/// `objectIdOf(keys)`.
fn object_id(keys: &[String]) -> Value {
    if keys.is_empty() { Value::Null } else { Value::String(keys.join("\n")) }
}

/// `startAction(action, at)`: `{ actionKey, workflowId, runId, stepId, repository, number, action }` and its keys.
pub fn start_action(db: &CodeBotDb, action: &Value, object_keys: &[String], at: &str) -> Outcome<()> {
    exec(
        db,
        "ghStartAction",
        json!([
            action["actionKey"],
            action["workflowId"],
            action["runId"],
            action["stepId"],
            action["repository"],
            action["number"],
            action["action"],
            object_id(object_keys),
            at,
            at,
        ]),
    )
}

/// `finishAction(actionKey, number, objectKeys, at)`.
pub fn finish_action(db: &CodeBotDb, action_key: &str, number: Option<f64>, object_keys: &[String], at: &str) -> Outcome<()> {
    exec(db, "ghFinishAction", json!([number.map(js_number_value), object_id(object_keys), at, action_key]))
}

/// `dropAction(actionKey)`.
pub fn drop_action(db: &CodeBotDb, action_key: &str) -> Outcome<()> {
    exec(db, "ghDropAction", json!([action_key]))
}

/// `WaitingGitHubDelivery`: `{ workflowId, nodeId, deliveryId, item, payload, causedByBot }`.
fn to_waiting(row: &Value) -> Outcome<Value> {
    Ok(json!({
        "workflowId": required_string(row, "workflow_id")?,
        "nodeId": required_string(row, "node_id")?,
        "deliveryId": required_string(row, "delivery_id")?,
        "item": to_item(row)?,
        "payload": required_string(row, "payload")?,
        "causedByBot": required_number(row, "caused_by_bot")? == 1.0,
    }))
}

/// `waiting(workflowId)`: the first waiting delivery of each item.
pub fn waiting(db: &CodeBotDb, workflow_id: &str) -> Outcome<Vec<Value>> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for row in all(db, "ghWaiting", json!([workflow_id]))? {
        let delivery = to_waiting(&row)?;
        let item = &delivery["item"];
        let key = format!("{}#{}", item["repository"].as_str().unwrap_or_default(), item["number"]);
        if seen.insert(key) {
            out.push(delivery);
        }
    }
    Ok(out)
}

/// `waitingWorkflows()`.
pub fn waiting_workflows(db: &CodeBotDb) -> Outcome<Vec<String>> {
    all(db, "ghWaitingWorkflows", json!([]))?.iter().map(|row| required_string(row, "workflow_id")).collect()
}

/// `endWaitingWrite(delivery, end)`: a start (`run_id`) or a skip (`reason`).
pub fn end_waiting_write(delivery: &Value, run_id: Option<&str>, reason: Option<&str>) -> Value {
    let started = run_id.is_some();
    let args = json!([
        if started { "started" } else { "skipped" },
        if started { None } else { reason },
        run_id,
        delivery["workflowId"],
        delivery["nodeId"],
        delivery["deliveryId"],
    ]);
    json!({
        "op": "ghEndWaiting",
        "input": { "args": args, "workflowId": delivery["workflowId"], "nodeId": delivery["nodeId"], "limit": DELIVERY_LIMIT },
    })
}

/// `endWaiting(delivery, end)`.
pub fn end_waiting(db: &CodeBotDb, delivery: &Value, run_id: Option<&str>, reason: Option<&str>) -> Outcome<()> {
    let write = end_waiting_write(delivery, run_id, reason);
    codebot_db::workflow_runs::call(db, "ghEndWaiting", &write["input"]).map_err(Failure::from)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deliveries_decode() {
        let row = json!({ "node_id": "n", "delivery_id": "d", "event": "pr.opened", "repository": "o/r", "number": 4,
            "pull_request": 1, "title": "T", "received_at": "at", "outcome": "skipped", "reason": "self", "run_id": null });
        assert_eq!(
            to_delivery(&row).unwrap(),
            json!({ "id": "d", "nodeId": "n", "event": "pr.opened",
                "item": { "repository": "o/r", "number": 4, "pullRequest": true, "title": "T" },
                "receivedAt": "at", "outcome": "skipped", "reason": "self", "runId": null })
        );
        let mut bare = row.clone();
        bare["number"] = Value::Null;
        bare["reason"] = Value::Null;
        assert_eq!(to_delivery(&bare).unwrap()["item"], Value::Null);
        bare["event"] = json!("push");
        assert_eq!(to_delivery(&bare).unwrap_err().message, "Invalid SQLite column event.");
    }
}
