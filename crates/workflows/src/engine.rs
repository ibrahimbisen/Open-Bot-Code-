//! The workflow driver loop: `advance` of `src/backend/workflows/workflows.ts` (around line 1356). Given a run, it asks
//! the graph walk (`graph.rs`) which steps are due, writes each step row through the run store (`runstore.rs`), lets a
//! `StepRunner` do the work of a step, settles the step, and at the end sets the run status.
//!
//! What stays outside, behind `StepRunner`: the text of a step input (templates, answer fields, GitHub output), the
//! agent id of a node, and the work of a step (agent turn, model call, media, output). They need the agent service,
//! the model providers and the settings store, which live in other crates. A runner that cannot finish a step at once
//! returns `Waiting` (the step stays `running`) and settles it later through the run store; the next `advance` picks up
//! from there, like the TS sweep does.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::graph::{Graph, Node, OSet, RunStart, Step, WalkAction, is_open_step, next_actions, run_scope, step_record};
use crate::runstore::{MemoryRunStore, RunStore};

/// The read side of the run store: `runs.run(id)` and `runs.steps(runId)`.
pub trait RunView {
    /// The run as the store returns it (`Null` when it does not exist).
    fn run(&self, run_id: &str) -> Value;
    /// The steps of a run in store order.
    fn steps(&self, run_id: &str) -> Vec<Value>;
}

impl RunView for MemoryRunStore {
    fn run(&self, run_id: &str) -> Value {
        MemoryRunStore::run(self, run_id)
    }
    fn steps(&self, run_id: &str) -> Vec<Value> {
        MemoryRunStore::steps(self, run_id)
    }
}

/// What the runner did with a step it was given.
#[derive(Debug, Clone, PartialEq)]
pub enum StepEnd {
    Done {
        output: Option<String>,
        branch: Option<Value>,
    },
    Failed {
        error: String,
    },
    Stopped,
    /// The step waits for a person: the store moves it to `approval`.
    Approval,
    /// The runner started work that ends later, or it already settled the step through the store.
    Waiting,
}

pub trait StepRunner {
    /// `stepInput`: the text the step starts from.
    fn step_input(&mut self, run: &Value, node: &Node, inputs: &[String], latest: &HashMap<String, Step>) -> String;
    /// `nodeAgentId`.
    fn agent_id(&self, node: &Node) -> Option<String>;
    /// `execute`: do the step (it is `running` in the store). `latest` is `latestSteps(run.id)` read after the step
    /// row was written (the answer layer reads the outputs of the steps before it).
    fn execute(&mut self, step: &Value, node: &Node, run: &Value, latest: &HashMap<String, Step>) -> StepEnd;
    /// The secret redaction the walk applies to answers.
    fn redact(&self, text: &str) -> String {
        text.to_owned()
    }
}

/// `WorkflowRunEnd`: what the caller reports when a run reached a final status.
#[derive(Debug, Clone, PartialEq)]
pub struct RunEnd {
    pub run_id: String,
    pub status: String,
    pub source: String,
    pub started_at: String,
    pub ended_at_ms: i64,
    pub step_kinds: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Advanced {
    pub run_id: String,
    /// The status after this pass; `None` when the run is missing or a node of the graph is missing.
    pub status: Option<String>,
    /// Some step row was added or the status changed: the caller tells the screens.
    pub changed: bool,
    /// Set when the run reached `done`, `failed` or `stopped` in this pass: re-arm timers, report the end.
    pub ended: Option<RunEnd>,
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_owned()
}

fn optional(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).filter(|item| !item.is_empty()).map(str::to_owned)
}

/// `latestSteps`: the step with the highest attempt for each node, in the order the nodes first appear.
fn latest_steps(steps: &[Value]) -> (Vec<String>, HashMap<String, Value>) {
    let mut order = Vec::new();
    let mut latest: HashMap<String, Value> = HashMap::new();
    for step in steps {
        let node_id = text(step, "nodeId");
        let attempt = step["attempt"].as_i64().unwrap_or(0);
        match latest.get(&node_id) {
            None => order.push(node_id.clone()),
            Some(current) if current["attempt"].as_i64().unwrap_or(0) > attempt => continue,
            Some(_) => {}
        }
        latest.insert(node_id, step.clone());
    }
    (order, latest)
}

fn walk_steps(latest: &HashMap<String, Value>) -> HashMap<String, Step> {
    latest.iter().map(|(node, step)| (node.clone(), Step::from_value(step))).collect()
}

/// `advance(runId)`. `now_ms` stamps new rows and the end of the run.
pub fn advance<S: RunStore + RunView, R: StepRunner>(
    store: &mut S,
    runner: &mut R,
    run_id: &str,
    now_ms: i64,
) -> Result<Advanced, String> {
    let run = store.run(run_id);
    let mut report = Advanced { run_id: run_id.to_owned(), status: None, changed: false, ended: None };
    if run.is_null() {
        return Ok(report);
    }
    let graph = Graph::from_value(&run["graph"]);
    let start =
        RunStart { trigger_node_id: optional(&run, "triggerNodeId"), from_node_id: optional(&run, "fromNodeId") };
    let run_status = text(&run, "status");
    let (mut order, mut latest) = latest_steps(&store.steps(run_id));
    if run_status != "stopping" {
        loop {
            let walked = walk_steps(&latest);
            let answered =
                walked.values().filter(|step| step.status == "done").map(|step| step.node_id.clone()).collect();
            let scope = OSet::from_items(run_scope(&graph, &start, &answered).0);
            let actions = next_actions(&graph, &scope, &walked, &|text| runner.redact(text));
            if actions.is_empty() {
                break;
            }
            for action in actions {
                let (node_id, inputs, running) = match &action {
                    WalkAction::Run { node_id, inputs } => (node_id.as_str(), inputs.as_slice(), true),
                    WalkAction::Skip { node_id } => (node_id.as_str(), &[][..], false),
                };
                let Some(node) = graph.nodes.iter().find(|node| node.id == node_id) else { return Ok(report) };
                let attempt = latest.get(&node.id).and_then(|step| step["attempt"].as_i64()).unwrap_or(0) + 1;
                let mut input = json!({
                    "workflowId": text(&run, "workflowId"),
                    "runId": run_id,
                    "nodeId": node.id,
                    "kind": node.kind,
                    "requestId": format!("{run_id}:{}:{attempt}", node.id),
                    "agentId": runner.agent_id(node),
                    "status": if running { "running" } else { "skipped" },
                    "input": if running { runner.step_input(&run, node, inputs, &walked) } else { String::new() },
                });
                if running
                    && let (Some(target), Value::Object(record)) =
                        (input.as_object_mut(), step_record(&graph, node, &walked))
                {
                    target.extend(record);
                }
                let step = store.add_step(&input, now_ms)?;
                report.changed = true;
                if running && text(&step, "status") == "running" {
                    let current = walk_steps(&latest_steps(&store.steps(run_id)).1);
                    match runner.execute(&step, node, &run, &current) {
                        StepEnd::Done { output, branch } => {
                            store.settle_step(
                                &text(&step, "id"),
                                &json!({"status": "done", "output": output, "branch": branch}),
                                now_ms,
                            );
                        }
                        StepEnd::Failed { error } => {
                            store.settle_step(&text(&step, "id"), &json!({"status": "failed", "error": error}), now_ms);
                        }
                        StepEnd::Stopped => {
                            store.settle_step(&text(&step, "id"), &json!({"status": "stopped"}), now_ms);
                        }
                        StepEnd::Approval => {
                            store.await_approval(&text(&step, "id"), now_ms);
                        }
                        StepEnd::Waiting => {}
                    }
                }
            }
            (order, latest) = latest_steps(&store.steps(run_id));
        }
    }
    let ends: Vec<&Value> = order.iter().filter_map(|node| latest.get(node)).collect();
    let is_open = |step: &&Value| is_open_step(&Step::from_value(step));
    let open: Vec<&&Value> = ends.iter().filter(|step| is_open(step)).collect();
    let any = |status: &str| ends.iter().any(|step| text(step, "status") == status);
    let status = if !open.is_empty() {
        if run_status == "stopping" {
            "stopping"
        } else if open.iter().all(|step| text(step, "status") == "approval") {
            "approval"
        } else {
            "running"
        }
    } else if run_status == "stopping" {
        "stopped"
    } else if any("failed") {
        "failed"
    } else if any("stopped") {
        "stopped"
    } else {
        "done"
    };
    report.status = Some(status.to_owned());
    if !store.set_run_status(run_id, status, None, now_ms) {
        return Ok(report);
    }
    report.changed = true;
    if matches!(status, "running" | "approval" | "stopping") {
        return Ok(report);
    }
    report.ended = Some(RunEnd {
        run_id: run_id.to_owned(),
        status: status.to_owned(),
        source: text(&run, "source"),
        started_at: text(&run, "startedAt"),
        ended_at_ms: now_ms,
        step_kinds: ends
            .iter()
            .filter(|step| text(step, "status") != "skipped")
            .map(|step| text(step, "kind"))
            .collect(),
    });
    Ok(report)
}
