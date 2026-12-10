//! `WorkflowGitHubStore` (src/backend/workflows/workflow-github-store.ts) on the Rust statement catalogue
//! (`db:workflows.q`): the history of a workflow's GitHub triggers (`history`).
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
