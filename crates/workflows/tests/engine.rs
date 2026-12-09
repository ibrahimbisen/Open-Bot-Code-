//! The driver loop (src/engine.rs) on the in-memory run store: branches, skips, waiting steps, approvals, stopping.
use std::collections::HashMap;

use codebot_workflows::engine::{StepEnd, StepRunner, advance};
use codebot_workflows::graph::{Node, Step, input_text};
use codebot_workflows::runstore::{MemoryRunStore, RunStore};
use serde_json::{Value, json};

const NOW: i64 = 1_800_000_000_000;

fn graph() -> Value {
    json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "fields": {} },
            { "id": "c", "kind": "condition", "fields": {} },
            { "id": "y", "kind": "llm", "fields": {} },
            { "id": "n", "kind": "llm", "fields": {} },
            { "id": "o", "kind": "output", "fields": {} },
        ],
        "edges": [
            { "id": "e1", "from": "t", "to": "c", "type": "text" },
            { "id": "e2", "from": "c", "to": "y", "type": "text", "branch": "yes" },
            { "id": "e3", "from": "c", "to": "n", "type": "text", "branch": "no" },
            { "id": "e4", "from": "y", "to": "o", "type": "text" },
            { "id": "e5", "from": "n", "to": "o", "type": "text" },
        ],
    })
}

fn start(store: &mut MemoryRunStore) -> String {
    store.create_workflow("w");
    let started = store
        .start_run(
            &json!({ "workflowId": "w", "idempotencyKey": "k1", "source": "manual", "triggerNodeId": "t", "graph": graph() }),
            NOW,
        )
        .unwrap();
    started["run"]["id"].as_str().unwrap().to_string()
}

/// Answers every step; `plan` changes the end of a node.
#[derive(Default)]
struct Runner {
    plan: HashMap<String, StepEnd>,
    ran: Vec<String>,
    inputs: HashMap<String, String>,
}

impl StepRunner for Runner {
    fn step_input(&mut self, _run: &Value, node: &Node, inputs: &[String], _latest: &HashMap<String, Step>) -> String {
        let text = input_text(inputs);
        self.inputs.insert(node.id.clone(), text.clone());
        text
    }

    fn agent_id(&self, _node: &Node) -> Option<String> {
        None
    }

    fn execute(&mut self, _step: &Value, node: &Node, _run: &Value, _latest: &HashMap<String, Step>) -> StepEnd {
        self.ran.push(node.id.clone());
        if let Some(end) = self.plan.get(&node.id) {
            return end.clone();
        }
        match node.id.as_str() {
            "c" => StepEnd::Done { output: Some("yes".into()), branch: Some(json!("yes")) },
            id => StepEnd::Done { output: Some(format!("out-{id}")), branch: None },
        }
    }
}

fn statuses(store: &MemoryRunStore, run: &str) -> Vec<(String, String)> {
    store
        .steps(run)
        .iter()
        .map(|step| (step["nodeId"].as_str().unwrap().to_string(), step["status"].as_str().unwrap().to_string()))
        .collect()
}

fn pair(node: &str, status: &str) -> (String, String) {
    (node.to_string(), status.to_string())
}

#[test]
fn a_run_walks_the_chosen_branch_and_skips_the_other() {
    let mut store = MemoryRunStore::new();
    let run = start(&mut store);
    let mut runner = Runner::default();
    let done = advance(&mut store, &mut runner, &run, NOW + 1_000).unwrap();
    assert_eq!(done.status.as_deref(), Some("done"));
    assert!(done.changed);
    assert_eq!(runner.ran, vec!["t", "c", "y", "o"]);
    assert_eq!(
        statuses(&store, &run),
        vec![pair("t", "done"), pair("c", "done"), pair("y", "done"), pair("n", "skipped"), pair("o", "done")]
    );
    assert_eq!(runner.inputs["o"], "out-y", "the output step reads the answer of the branch that ran");
    assert_eq!(runner.inputs["y"], "yes");
    let end = done.ended.unwrap();
    assert_eq!((end.status.as_str(), end.source.as_str(), end.ended_at_ms), ("done", "manual", NOW + 1_000));
    assert_eq!(end.step_kinds, vec!["trigger", "condition", "llm", "output"], "skipped steps are not listed");
    assert_eq!(store.run(&run)["status"], "done");
    // Going on after the end changes nothing and reports no second end.
    let again = advance(&mut store, &mut runner, &run, NOW + 2_000).unwrap();
    assert_eq!((again.status.as_deref(), again.changed, again.ended), (Some("done"), false, None));
    assert_eq!(runner.ran.len(), 4);
}

#[test]
fn the_step_rows_carry_ids_inputs_and_sources() {
    let mut store = MemoryRunStore::new();
    let run = start(&mut store);
    advance(&mut store, &mut Runner::default(), &run, NOW).unwrap();
    let steps = store.steps(&run);
    let output = steps.iter().find(|step| step["nodeId"] == "o").unwrap();
    assert_eq!(output["requestId"], Value::Null, "the public row has no request id");
    assert_eq!(output["input"], "out-y");
    assert_eq!(output["attempt"], 1);
    assert_eq!(output["kind"], "output");
    let sources = output["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 1, "only the answer that was used is a source");
    assert_eq!(sources[0]["from"], "y");
    let skipped = steps.iter().find(|step| step["nodeId"] == "n").unwrap();
    assert_eq!(skipped["input"], "");
}

#[test]
fn a_failed_step_fails_the_run() {
    let mut store = MemoryRunStore::new();
    let run = start(&mut store);
    let mut runner = Runner::default();
    runner.plan.insert("y".into(), StepEnd::Failed { error: "The model refused.".into() });
    let done = advance(&mut store, &mut runner, &run, NOW).unwrap();
    assert_eq!(done.status.as_deref(), Some("failed"));
    assert_eq!(done.ended.unwrap().status, "failed");
    let steps = store.steps(&run);
    let failed = steps.iter().find(|step| step["nodeId"] == "y").unwrap();
    assert_eq!((failed["status"].as_str(), failed["error"].as_str()), (Some("failed"), Some("The model refused.")));
    assert!(!runner.ran.contains(&"o".to_string()), "nothing after a failed step runs");
}

#[test]
fn a_waiting_step_keeps_the_run_open_until_it_is_settled() {
    let mut store = MemoryRunStore::new();
    let run = start(&mut store);
    let mut runner = Runner::default();
    runner.plan.insert("y".into(), StepEnd::Waiting);
    let first = advance(&mut store, &mut runner, &run, NOW).unwrap();
    assert_eq!((first.status.as_deref(), first.ended.is_some()), (Some("running"), false));
    assert_eq!(runner.ran, vec!["t", "c", "y"]);
    // Going on while the step is open does not start it again.
    let idle = advance(&mut store, &mut runner, &run, NOW + 1).unwrap();
    assert_eq!((idle.status.as_deref(), idle.changed), (Some("running"), false));
    assert_eq!(runner.ran.len(), 3);
    // The agent answered: settle the step and go on.
    let step = store.steps(&run).into_iter().find(|step| step["nodeId"] == "y").unwrap();
    assert!(store.settle_step(
        step["id"].as_str().unwrap(),
        &json!({ "status": "done", "output": "late answer" }),
        NOW + 2
    ));
    runner.plan.clear();
    let last = advance(&mut store, &mut runner, &run, NOW + 3).unwrap();
    assert_eq!(last.status.as_deref(), Some("done"));
    assert_eq!(runner.inputs["o"], "late answer");
}

#[test]
fn an_approval_step_puts_the_run_in_approval() {
    let mut store = MemoryRunStore::new();
    let run = start(&mut store);
    let mut runner = Runner::default();
    runner.plan.insert("o".into(), StepEnd::Approval);
    let paused = advance(&mut store, &mut runner, &run, NOW).unwrap();
    assert_eq!(paused.status.as_deref(), Some("approval"));
    assert_eq!(store.run(&run)["status"], "approval");
    assert!(paused.ended.is_none());
    // Mixed open steps count as running.
    let mut mixed = MemoryRunStore::new();
    let run = start(&mut mixed);
    let mut runner = Runner::default();
    runner.plan.insert("y".into(), StepEnd::Approval);
    runner.plan.insert("n".into(), StepEnd::Waiting);
    assert_eq!(advance(&mut mixed, &mut runner, &run, NOW).unwrap().status.as_deref(), Some("approval"));
}

#[test]
fn a_stopping_run_starts_nothing_and_ends_stopped() {
    let mut store = MemoryRunStore::new();
    let run = start(&mut store);
    let mut runner = Runner::default();
    runner.plan.insert("y".into(), StepEnd::Waiting);
    advance(&mut store, &mut runner, &run, NOW).unwrap();
    assert!(store.set_run_status(&run, "stopping", None, NOW + 1));
    let ran = runner.ran.len();
    let stopping = advance(&mut store, &mut runner, &run, NOW + 2).unwrap();
    assert_eq!(stopping.status.as_deref(), Some("stopping"));
    assert_eq!(runner.ran.len(), ran, "no new step starts");
    let step = store.steps(&run).into_iter().find(|step| step["nodeId"] == "y").unwrap();
    assert!(store.settle_step(step["id"].as_str().unwrap(), &json!({ "status": "stopped" }), NOW + 3));
    let stopped = advance(&mut store, &mut runner, &run, NOW + 4).unwrap();
    assert_eq!(stopped.status.as_deref(), Some("stopped"));
    assert_eq!(stopped.ended.unwrap().status, "stopped");
    assert_eq!(runner.ran.len(), ran);
}

#[test]
fn a_missing_run_or_node_changes_nothing() {
    let mut store = MemoryRunStore::new();
    let missing = advance(&mut store, &mut Runner::default(), "nope", NOW).unwrap();
    assert_eq!((missing.status, missing.changed, missing.ended), (None, false, None));
}

#[test]
fn a_run_that_starts_in_the_middle_only_walks_the_part_after_it() {
    let mut store = MemoryRunStore::new();
    store.create_workflow("w");
    let started = store
        .start_run(
            &json!({ "workflowId": "w", "idempotencyKey": "k2", "source": "manual", "fromNodeId": "y", "graph": graph() }),
            NOW,
        )
        .unwrap();
    let run = started["run"]["id"].as_str().unwrap().to_string();
    // `startRun` of the workflow service copies the answers of the earlier steps as done rows (`reused`).
    for (node, kind, output, branch) in [("t", "trigger", "hello", None), ("c", "condition", "yes", Some("yes"))] {
        store
            .add_step(
                &json!({
                    "workflowId": "w", "runId": run, "nodeId": node, "kind": kind, "requestId": format!("{run}:{node}:reused"),
                    "status": "done", "input": "", "output": output, "branch": branch,
                }),
                NOW,
            )
            .unwrap();
    }
    let mut runner = Runner::default();
    let done = advance(&mut store, &mut runner, &run, NOW).unwrap();
    assert_eq!(done.status.as_deref(), Some("done"));
    assert_eq!(runner.ran, vec!["y", "o"]);
    assert_eq!(runner.inputs["y"], "yes");
}
