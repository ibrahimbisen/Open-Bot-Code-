//! Workflow run store state machine from `workflow-run-store.ts`, in memory. `RunStore` is the seam the SQL store
//! (db crate) will fill; `MemoryRunStore` is the fake and is replayed against operation sequences recorded from the
//! real TS store on a real SQLite database (`tests/ts/record-runstore.ts`). Foreign keys are not modelled.
use crate::receipts::receipt_cutoff;
use crate::schedule::to_iso;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const OPEN_STEP: [&str; 2] = ["running", "approval"];
const OPEN_RUN: [&str; 3] = ["running", "approval", "stopping"];
const UNIQUE_DELIVERY: &str = "UNIQUE constraint failed: workflow_steps.delivery_id";

#[derive(Debug, Clone)]
struct Run {
    id: String,
    workflow_id: String,
    number: i64,
    trigger_node_id: Option<String>,
    from_node_id: Option<String>,
    source: String,
    scheduled_for: Option<String>,
    idempotency_key: String,
    graph: Value,
    payload: Option<String>,
    status: String,
    error: Option<String>,
    started_at: String,
    ended_at: Option<String>,
}

#[derive(Debug, Clone)]
struct StepRow {
    id: String,
    workflow_id: String,
    run_id: Option<String>,
    node_id: String,
    attempt: i64,
    request_id: String,
    kind: String,
    agent_id: Option<String>,
    status: String,
    delivery_id: Option<String>,
    turn_id: Option<String>,
    input: String,
    settings: Option<Value>,
    sources: Option<Value>,
    output: Option<String>,
    branch: Option<String>,
    error: Option<String>,
    started_at: Option<String>,
    ended_at: Option<String>,
    created_at: String,
    sequence: i64,
}

#[derive(Debug, Clone)]
struct OutputRow {
    step_id: String,
    connection_id: String,
    place_id: String,
    text: String,
    status: String,
    reason: Option<String>,
    attempts: i64,
}

/// Status, reason and run id are stored for the SQL twin and not read back by any store method.
#[allow(dead_code)]
#[derive(Debug, Clone)]
struct ReceiptRow {
    workflow_id: String,
    node_id: String,
    delivery_id: String,
    status: String,
    reason: Option<String>,
    run_id: Option<String>,
    received_at: String,
}

/// The operations the engine needs from a run store. Results are the JSON the TS store returns.
pub trait RunStore {
    fn start_run(&mut self, input: &Value, now: i64) -> Result<Value, String>;
    fn add_step(&mut self, input: &Value, now: i64) -> Result<Value, String>;
    fn set_run_status(&mut self, run_id: &str, status: &str, error: Option<&str>, now: i64) -> bool;
    fn reopen_run(&mut self, run_id: &str, now: i64) -> bool;
    fn settle_step(&mut self, step_id: &str, end: &Value, now: i64) -> bool;
    fn await_approval(&mut self, step_id: &str, now: i64) -> bool;
}

#[derive(Default)]
pub struct MemoryRunStore {
    workflows: BTreeMap<String, i64>,
    runs: Vec<Run>,
    steps: Vec<StepRow>,
    outputs: Vec<OutputRow>,
    receipts: Vec<ReceiptRow>,
    counter: u64,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_owned()
}
fn os(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}
fn open_step(status: &str) -> bool {
    OPEN_STEP.contains(&status)
}

impl MemoryRunStore {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn create_workflow(&mut self, id: &str) {
        self.workflows.entry(id.to_owned()).or_insert(1);
    }
    /// Load one run and its steps as the real store returned them (`runs.run(id)`, `runs.steps(id)`), so the engine
    /// can plan on a copy. A step without `requestId` gets the one `advance` would have written.
    pub fn seed(&mut self, run: &Value, steps: &[Value]) {
        let workflow_id = s(run, "workflowId");
        self.workflows.entry(workflow_id.clone()).or_insert(1);
        self.runs.push(Run {
            id: s(run, "id"),
            workflow_id,
            number: run["number"].as_i64().unwrap_or(0),
            trigger_node_id: os(run, "triggerNodeId"),
            from_node_id: os(run, "fromNodeId"),
            source: s(run, "source"),
            scheduled_for: os(run, "scheduledFor"),
            idempotency_key: s(run, "idempotencyKey"),
            graph: run["graph"].clone(),
            payload: os(run, "payload"),
            status: s(run, "status"),
            error: os(run, "error"),
            started_at: s(run, "startedAt"),
            ended_at: os(run, "endedAt"),
        });
        for (index, step) in steps.iter().enumerate() {
            let attempt = step["attempt"].as_i64().unwrap_or(1);
            let request = os(step, "requestId")
                .unwrap_or_else(|| format!("{}:{}:{attempt}", s(run, "id"), s(step, "nodeId")));
            let truthy = |k: &str| step.get(k).filter(|v| !v.is_null()).cloned();
            self.steps.push(StepRow {
                id: s(step, "id"),
                workflow_id: s(step, "workflowId"),
                run_id: os(step, "runId"),
                node_id: s(step, "nodeId"),
                attempt,
                request_id: request,
                kind: s(step, "kind"),
                agent_id: os(step, "agentId"),
                status: s(step, "status"),
                delivery_id: os(step, "deliveryId"),
                turn_id: os(step, "turnId"),
                input: s(step, "input"),
                settings: truthy("settings"),
                sources: truthy("sources"),
                output: os(step, "output"),
                branch: os(step, "branch"),
                error: os(step, "error"),
                started_at: os(step, "startedAt"),
                ended_at: os(step, "endedAt"),
                created_at: s(step, "createdAt"),
                sequence: step["sequence"].as_i64().unwrap_or(index as i64 + 1),
            });
        }
        self.counter = self.counter.max(1_000_000_000);
    }

    /// The request id a step row carries (`runId:nodeId:attempt` for the ones `advance` writes).
    pub fn request_id_of(&self, step_id: &str) -> Option<String> {
        self.steps.iter().find(|t| t.id == step_id).map(|t| t.request_id.clone())
    }

    fn create_id(&mut self) -> String {
        self.counter += 1;
        format!("id-{}", self.counter)
    }
    fn run_json(r: &Run) -> Value {
        json!({
            "id": r.id, "workflowId": r.workflow_id, "number": r.number, "triggerNodeId": r.trigger_node_id,
            "fromNodeId": r.from_node_id, "source": r.source, "status": r.status, "error": r.error,
            "startedAt": r.started_at, "endedAt": r.ended_at, "scheduledFor": r.scheduled_for, "payload": r.payload,
            "graph": r.graph,
        })
    }
    fn public_run(r: &Run) -> Value {
        json!({
            "id": r.id, "workflowId": r.workflow_id, "number": r.number, "triggerNodeId": r.trigger_node_id,
            "source": r.source, "status": r.status, "error": r.error, "startedAt": r.started_at, "endedAt": r.ended_at,
        })
    }
    fn step_json(t: &StepRow) -> Value {
        json!({
            "id": t.id, "workflowId": t.workflow_id, "runId": t.run_id, "nodeId": t.node_id, "attempt": t.attempt,
            "kind": t.kind, "agentId": t.agent_id, "status": t.status, "deliveryId": t.delivery_id,
            "turnId": t.turn_id, "input": t.input, "settings": t.settings, "sources": t.sources, "output": t.output,
            "branch": t.branch, "error": t.error, "startedAt": t.started_at, "endedAt": t.ended_at,
            "createdAt": t.created_at, "sequence": t.sequence,
        })
    }
    fn public_step(t: &StepRow) -> Value {
        json!({
            "id": t.id, "workflowId": t.workflow_id, "runId": t.run_id, "nodeId": t.node_id, "attempt": t.attempt,
            "agentId": t.agent_id, "status": t.status, "output": t.output, "branch": t.branch, "error": t.error,
            "startedAt": t.started_at, "endedAt": t.ended_at,
        })
    }
    fn step_mut(&mut self, id: &str) -> Option<&mut StepRow> {
        self.steps.iter_mut().find(|t| t.id == id)
    }
    fn sorted_steps(mut list: Vec<&StepRow>) -> Vec<&StepRow> {
        list.sort_by(|a, b| (&a.created_at, a.attempt, &a.id).cmp(&(&b.created_at, b.attempt, &b.id)));
        list
    }

    pub fn run(&self, run_id: &str) -> Value {
        self.runs.iter().find(|r| r.id == run_id).map_or(Value::Null, Self::run_json)
    }
    pub fn steps(&self, run_id: &str) -> Vec<Value> {
        let list = self.steps.iter().filter(|t| t.run_id.as_deref() == Some(run_id)).collect();
        Self::sorted_steps(list).into_iter().map(Self::step_json).collect()
    }
    pub fn step(&self, step_id: &str) -> Value {
        self.steps.iter().find(|t| t.id == step_id).map_or(Value::Null, Self::step_json)
    }
    pub fn earlier_attempts(&self, step_id: &str, limit: usize) -> Vec<Value> {
        let Some(step) = self.steps.iter().find(|t| t.id == step_id) else { return vec![] };
        let mut list: Vec<&StepRow> = match &step.run_id {
            None => self
                .steps
                .iter()
                .filter(|t| {
                    t.run_id.is_none() && t.workflow_id == step.workflow_id && t.node_id == step.node_id && t.sequence < step.sequence
                })
                .collect(),
            Some(run) => self
                .steps
                .iter()
                .filter(|t| t.run_id.as_ref() == Some(run) && t.node_id == step.node_id && t.attempt < step.attempt)
                .collect(),
        };
        if step.run_id.is_none() {
            list.sort_by_key(|t| std::cmp::Reverse(t.sequence));
        } else {
            list.sort_by_key(|t| std::cmp::Reverse(t.attempt));
        }
        list.into_iter().take(limit).map(Self::step_json).collect()
    }
    pub fn running_agent_step(&self, delivery_id: &str) -> Value {
        self.steps
            .iter()
            .find(|t| t.delivery_id.as_deref() == Some(delivery_id) && t.status == "running" && t.kind == "agent")
            .map_or(Value::Null, Self::step_json)
    }
    pub fn open_steps(&self) -> Vec<Value> {
        let mut list: Vec<&StepRow> = self.steps.iter().filter(|t| open_step(&t.status)).collect();
        list.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
        list.into_iter().map(Self::step_json).collect()
    }
    fn latest(&self, workflow_id: &str, statuses: &[&str]) -> Vec<Value> {
        let list = self
            .steps
            .iter()
            .filter(|t| {
                t.workflow_id == workflow_id
                    && statuses.contains(&t.status.as_str())
                    && t.run_id.as_ref().is_none_or(|run| t.request_id != format!("{run}:{}:reused", t.node_id))
            })
            .collect();
        // A JS Map keeps the first position of a key and the last value.
        let mut order: Vec<String> = Vec::new();
        let mut by_node: BTreeMap<String, &StepRow> = BTreeMap::new();
        for t in Self::sorted_steps(list) {
            if !by_node.contains_key(&t.node_id) {
                order.push(t.node_id.clone());
            }
            by_node.insert(t.node_id.clone(), t);
        }
        order.iter().map(|n| Self::step_json(by_node[n])).collect()
    }
    pub fn latest_done(&self, workflow_id: &str) -> Vec<Value> {
        self.latest(workflow_id, &["done"])
    }
    pub fn latest_settled(&self, workflow_id: &str) -> Vec<Value> {
        self.latest(workflow_id, &["done", "failed", "stopped"])
    }
    pub fn media_outputs(&self) -> Vec<Value> {
        let mut list: Vec<&StepRow> =
            self.steps.iter().filter(|t| t.kind == "image" && t.status == "done" && t.output.is_some()).collect();
        list.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
        list.into_iter()
            .map(|t| json!({"attachmentId": t.output, "workflowId": t.workflow_id, "endedAt": t.ended_at}))
            .collect()
    }
    pub fn handoff_source(&self, run_id: &str) -> Value {
        if let Some(run) = self.runs.iter().find(|r| r.id == run_id) {
            return if matches!(run.source.as_str(), "manual" | "schedule" | "webhook" | "github" | "discord" | "telegram" | "slack") {
                json!(run.source)
            } else {
                Value::Null
            };
        }
        if self.steps.iter().any(|t| t.id == run_id && t.run_id.is_none()) { json!("manual") } else { Value::Null }
    }
    pub fn output(&self, step_id: &str) -> Value {
        self.outputs.iter().find(|o| o.step_id == step_id).map_or(Value::Null, |o| {
            json!({"stepId": o.step_id, "connectionId": o.connection_id, "placeId": o.place_id, "text": o.text,
                   "status": o.status, "reason": o.reason})
        })
    }
    pub fn page(&self, workflow_id: &str, before: Option<&str>, limit: usize) -> Value {
        let cursor = before.map(|b| match b.rfind('|') {
            None => (b.to_owned(), String::new()),
            Some(i) => (b[..i].to_owned(), b[i + 1..].to_owned()),
        });
        let mut rows: Vec<&Run> = self
            .runs
            .iter()
            .filter(|r| r.workflow_id == workflow_id)
            .filter(|r| match &cursor {
                None => true,
                Some((at, id)) => r.started_at < *at || (r.started_at == *at && r.id < *id),
            })
            .collect();
        rows.sort_by(|a, b| (&b.started_at, &b.id).cmp(&(&a.started_at, &a.id)));
        rows.truncate(limit + 1);
        let runs: Vec<&Run> = rows.iter().copied().take(limit).collect();
        let solo: Vec<Value> = if before.is_none() {
            let mut list: Vec<&StepRow> =
                self.steps.iter().filter(|t| t.workflow_id == workflow_id && t.run_id.is_none()).collect();
            list.sort_by(|a, b| (&b.created_at, &b.id).cmp(&(&a.created_at, &a.id)));
            list.into_iter().take(limit).map(Self::public_step).collect()
        } else {
            vec![]
        };
        let shown: Vec<Value> = runs
            .iter()
            .map(|run| {
                let list = self.steps.iter().filter(|t| t.run_id.as_deref() == Some(run.id.as_str())).collect();
                let steps: Vec<Value> = Self::sorted_steps(list).into_iter().map(Self::public_step).collect();
                json!({"run": Self::public_run(run), "steps": steps})
            })
            .collect();
        let next_before = match runs.last() {
            Some(last) if rows.len() > limit => json!(format!("{}|{}", last.started_at, last.id)),
            _ => Value::Null,
        };
        json!({"runs": shown, "soloSteps": solo, "nextBefore": next_before})
    }

    pub fn record_used_settings(&mut self, step_id: &str, used: &Value) {
        let Some(step) = self.step_mut(step_id) else { return };
        let Some(Value::Object(current)) = step.settings.clone() else { return };
        let mut merged: Map<String, Value> = current;
        if let Some(used) = used.as_object() {
            for (k, v) in used {
                merged.insert(k.clone(), v.clone());
            }
        }
        step.settings = Some(Value::Object(merged));
    }
    fn delivery_taken(&self, step_id: &str, delivery: &str) -> bool {
        self.steps.iter().any(|t| t.id != step_id && t.delivery_id.as_deref() == Some(delivery))
    }
    pub fn attach_delivery(&mut self, step_id: &str, delivery: &str) -> Result<(), String> {
        let applies = self.steps.iter().any(|t| t.id == step_id && t.delivery_id.is_none());
        if applies && self.delivery_taken(step_id, delivery) {
            return Err(UNIQUE_DELIVERY.into());
        }
        if applies && let Some(t) = self.step_mut(step_id) {
            t.delivery_id = Some(delivery.to_owned());
        }
        Ok(())
    }
    pub fn replace_delivery(&mut self, step_id: &str, delivery: &str, next: &str) -> Result<bool, String> {
        let applies =
            self.steps.iter().any(|t| t.id == step_id && t.delivery_id.as_deref() == Some(delivery) && t.status == "running");
        if !applies {
            return Ok(false);
        }
        if self.delivery_taken(step_id, next) {
            return Err(UNIQUE_DELIVERY.into());
        }
        if let Some(t) = self.step_mut(step_id) {
            t.delivery_id = Some(next.to_owned());
            t.turn_id = None;
        }
        Ok(true)
    }
    pub fn attach_turn(&mut self, step_id: &str, turn: &str) {
        if let Some(t) = self.step_mut(step_id)
            && t.turn_id.as_deref() != Some(turn)
        {
            t.turn_id = Some(turn.to_owned());
        }
    }
    pub fn keep_agent_answer(&mut self, step_id: &str, delivery: &str, output: &str) -> bool {
        match self.step_mut(step_id) {
            Some(t) if t.delivery_id.as_deref() == Some(delivery) && t.status == "running" => {
                t.output = Some(output.to_owned());
                true
            }
            _ => false,
        }
    }
    pub fn add_output(&mut self, o: &Value) {
        let id = s(o, "stepId");
        if self.outputs.iter().any(|x| x.step_id == id) {
            return;
        }
        self.outputs.push(OutputRow {
            step_id: id,
            connection_id: s(o, "connectionId"),
            place_id: s(o, "placeId"),
            text: s(o, "text"),
            status: "pending".into(),
            reason: None,
            attempts: 0,
        });
    }
    pub fn claim_output(&mut self, step_id: &str) -> bool {
        match self.outputs.iter_mut().find(|o| o.step_id == step_id && o.status == "pending") {
            Some(o) => {
                o.status = "sending".into();
                o.attempts += 1;
                true
            }
            None => false,
        }
    }
    pub fn end_output(&mut self, step_id: &str, status: &str, reason: Option<&str>) {
        if let Some(o) = self.outputs.iter_mut().find(|o| o.step_id == step_id && matches!(o.status.as_str(), "pending" | "sending")) {
            o.status = status.to_owned();
            o.reason = reason.map(str::to_owned);
        }
    }
    pub fn has_webhook_receipt(&self, r: &Value) -> Result<bool, String> {
        let cutoff = receipt_cutoff(&s(r, "receivedAt"))?;
        let (w, n, d) = (s(r, "workflowId"), s(r, "nodeId"), s(r, "deliveryId"));
        Ok(self
            .receipts
            .iter()
            .any(|x| x.workflow_id == w && x.node_id == n && x.delivery_id == d && x.received_at.as_str() >= cutoff.as_str()))
    }
    pub fn add_webhook_receipt(&mut self, r: &Value) -> Result<(), String> {
        let cutoff = receipt_cutoff(&s(r, "receivedAt"))?;
        self.receipts.retain(|x| x.received_at.as_str() >= cutoff.as_str());
        let _id = self.create_id();
        let row = ReceiptRow {
            workflow_id: s(r, "workflowId"),
            node_id: s(r, "nodeId"),
            delivery_id: s(r, "deliveryId"),
            status: s(r, "status"),
            reason: os(r, "reason"),
            run_id: os(r, "runId"),
            received_at: s(r, "receivedAt"),
        };
        match self
            .receipts
            .iter_mut()
            .find(|x| x.workflow_id == row.workflow_id && x.node_id == row.node_id && x.delivery_id == row.delivery_id)
        {
            Some(existing) => *existing = row,
            None => self.receipts.push(row),
        }
        Ok(())
    }
}

impl RunStore for MemoryRunStore {
    fn start_run(&mut self, input: &Value, now: i64) -> Result<Value, String> {
        let (workflow, key) = (s(input, "workflowId"), s(input, "idempotencyKey"));
        if let Some(run) = self.runs.iter().find(|r| r.workflow_id == workflow && r.idempotency_key == key) {
            return Ok(json!({"run": Self::run_json(run), "created": false}));
        }
        let number = self.workflows.get_mut(&workflow).ok_or("The workflow of a new run does not exist.")?;
        let n = *number;
        *number += 1;
        let id = self.create_id();
        let at = to_iso(now);
        let run = Run {
            id,
            workflow_id: workflow,
            number: n,
            trigger_node_id: os(input, "triggerNodeId"),
            from_node_id: os(input, "fromNodeId"),
            source: s(input, "source"),
            scheduled_for: os(input, "scheduledFor"),
            idempotency_key: key,
            graph: input["graph"].clone(),
            payload: os(input, "payload"),
            status: "running".into(),
            error: None,
            started_at: at,
            ended_at: None,
        };
        let out = json!({"run": Self::run_json(&run), "created": true});
        self.runs.push(run);
        Ok(out)
    }

    fn add_step(&mut self, input: &Value, now: i64) -> Result<Value, String> {
        let (workflow, request) = (s(input, "workflowId"), s(input, "requestId"));
        if let Some(t) = self.steps.iter().find(|t| t.workflow_id == workflow && t.request_id == request) {
            return Ok(Self::step_json(t));
        }
        let run_id = os(input, "runId");
        let node_id = s(input, "nodeId");
        let attempt = match &run_id {
            None => 1,
            Some(run) => {
                self.steps.iter().filter(|t| t.run_id.as_ref() == Some(run) && t.node_id == node_id).map(|t| t.attempt).max().unwrap_or(0) + 1
            }
        };
        let id = self.create_id();
        let at = to_iso(now);
        let status = s(input, "status");
        let ended = if open_step(&status) { None } else { Some(at.clone()) };
        let truthy = |k: &str| input.get(k).filter(|v| !v.is_null()).cloned();
        let row = StepRow {
            id,
            workflow_id: workflow,
            run_id,
            node_id,
            attempt,
            request_id: request,
            kind: s(input, "kind"),
            agent_id: os(input, "agentId"),
            status,
            delivery_id: None,
            turn_id: None,
            input: s(input, "input"),
            settings: truthy("settings"),
            sources: truthy("sources"),
            output: os(input, "output"),
            branch: os(input, "branch"),
            error: os(input, "error"),
            started_at: Some(at.clone()),
            ended_at: ended,
            created_at: at,
            // SQLite gives a new row `max(rowid) + 1`; seeded rows keep the rowids of the real store.
            sequence: self.steps.iter().map(|t| t.sequence).max().unwrap_or(0) + 1,
        };
        let out = Self::step_json(&row);
        self.steps.push(row);
        Ok(out)
    }

    fn set_run_status(&mut self, run_id: &str, status: &str, error: Option<&str>, now: i64) -> bool {
        let at = to_iso(now);
        let Some(run) = self.runs.iter_mut().find(|r| r.id == run_id) else { return false };
        if !OPEN_RUN.contains(&run.status.as_str()) || (run.status == status && run.error.as_deref() == error) {
            return false;
        }
        run.status = status.to_owned();
        run.error = error.map(str::to_owned);
        run.ended_at = if OPEN_RUN.contains(&status) { None } else { Some(at) };
        true
    }

    fn reopen_run(&mut self, run_id: &str, _now: i64) -> bool {
        match self.runs.iter_mut().find(|r| r.id == run_id && matches!(r.status.as_str(), "done" | "failed" | "stopped")) {
            Some(run) => {
                run.status = "running".into();
                run.error = None;
                run.ended_at = None;
                true
            }
            None => false,
        }
    }

    fn settle_step(&mut self, step_id: &str, end: &Value, now: i64) -> bool {
        let at = to_iso(now);
        match self.step_mut(step_id) {
            Some(t) if open_step(&t.status) => {
                t.status = s(end, "status");
                t.output = os(end, "output");
                t.branch = os(end, "branch");
                t.error = os(end, "error");
                t.ended_at = Some(at.clone());
                t.started_at.get_or_insert(at);
                true
            }
            _ => false,
        }
    }

    fn await_approval(&mut self, step_id: &str, _now: i64) -> bool {
        match self.step_mut(step_id) {
            Some(t) if t.status == "running" => {
                t.status = "approval".into();
                true
            }
            _ => false,
        }
    }
}

fn wrap<T: Into<Value>>(r: Result<T, String>) -> Value {
    match r {
        Ok(v) => v.into(),
        Err(message) => json!({"error": message}),
    }
}

/// Replays a recorded operation list (`workflows:runstore.scenario`).
pub fn run_scenario(params: &Value) -> Value {
    let mut store = MemoryRunStore::new();
    let mut results = Vec::new();
    for op in params["ops"].as_array().into_iter().flatten() {
        let now = op.get("nowMs").and_then(Value::as_i64).unwrap_or(0);
        let step = s(op, "stepId");
        let run = s(op, "runId");
        let result = match s(op, "op").as_str() {
            "createWorkflow" => {
                store.create_workflow(&s(op, "workflowId"));
                Value::Null
            }
            "startRun" => wrap(store.start_run(&op["input"], now)),
            "addStep" => wrap(store.add_step(&op["input"], now)),
            "settleStep" => json!(store.settle_step(&step, &op["end"], now)),
            "setRunStatus" => json!(store.set_run_status(&run, &s(op, "status"), op["error"].as_str(), now)),
            "reopenRun" => json!(store.reopen_run(&run, now)),
            "awaitApproval" => json!(store.await_approval(&step, now)),
            "attachDelivery" => wrap(store.attach_delivery(&step, &s(op, "deliveryId")).map(|()| Value::Null)),
            "replaceDelivery" => wrap(store.replace_delivery(&step, &s(op, "deliveryId"), &s(op, "nextDeliveryId"))),
            "attachTurn" => {
                store.attach_turn(&step, &s(op, "turnId"));
                Value::Null
            }
            "keepAgentAnswer" => json!(store.keep_agent_answer(&step, &s(op, "deliveryId"), &s(op, "output"))),
            "recordUsedSettings" => {
                store.record_used_settings(&step, &op["used"]);
                Value::Null
            }
            "addOutput" => {
                store.add_output(&op["output"]);
                Value::Null
            }
            "claimOutput" => json!(store.claim_output(&step)),
            "endOutput" => {
                store.end_output(&step, &s(op, "status"), op["reason"].as_str());
                Value::Null
            }
            "addWebhookReceipt" => wrap(store.add_webhook_receipt(&op["receipt"]).map(|()| Value::Null)),
            "hasWebhookReceipt" => wrap(store.has_webhook_receipt(&op["receipt"])),
            "run" => store.run(&run),
            "steps" => json!(store.steps(&run)),
            "step" => store.step(&step),
            "earlierAttempts" => json!(store.earlier_attempts(&step, op["limit"].as_u64().unwrap_or(0) as usize)),
            "runningAgentStep" => store.running_agent_step(&s(op, "deliveryId")),
            "openSteps" => json!(store.open_steps()),
            "latestDone" => json!(store.latest_done(&s(op, "workflowId"))),
            "latestSettled" => json!(store.latest_settled(&s(op, "workflowId"))),
            "mediaOutputs" => json!(store.media_outputs()),
            "handoffSource" => store.handoff_source(&run),
            "output" => store.output(&step),
            "page" => store.page(&s(op, "workflowId"), op["before"].as_str(), op["limit"].as_u64().unwrap_or(0) as usize),
            other => json!({"error": format!("unknown op {other}")}),
        };
        results.push(result);
    }
    Value::Array(results)
}
