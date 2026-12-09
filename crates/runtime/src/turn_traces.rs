//! Port of `src/backend/agent/turn-traces.ts`: the running trace of a turn (steps, tool outcomes, step inputs) and
//! `traceMessage`. The clock is a parameter: callers pass `new Date().toISOString()`. Steps are JSON values in TS key order.
use crate::js_text::{js_trim, utf16_head, utf16_len};
use crate::redaction::Redactor;
use crate::thread_items::merge_trace_targets;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

const STEP_LIMIT: usize = 500;
const TEXT_LIMIT: usize = 500;
const IDENTIFIER_LIMIT: usize = 128;

/// `event` argument of `observe`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TraceEvent {
    pub completed: bool,
    pub failed: bool,
    pub text: Option<String>,
    pub command: Option<String>,
    pub recipient_agent_ids: Option<Vec<String>>,
    pub error: Option<String>,
    pub tool: Option<String>,
    pub result: Option<String>,
    pub activity: Option<String>,
    pub targets: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutcome {
    pub tool: Option<String>,
    pub result: Option<String>,
}

struct RunningTrace {
    started_at: String,
    steps: Map<String, Value>,
    /// insertion-ordered tool outcomes
    outcomes: Vec<(String, ToolOutcome)>,
    step_inputs: HashMap<String, Value>,
    detail_bytes: usize,
}

#[derive(Default)]
pub struct TurnTraces {
    turns: HashMap<String, RunningTrace>,
}

fn nonempty(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|v| !v.is_empty())
}

impl TurnTraces {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin(&mut self, turn_id: &str, started_at: &str) {
        self.turns.insert(
            turn_id.to_string(),
            RunningTrace { started_at: started_at.to_string(), steps: Map::new(), outcomes: vec![], step_inputs: HashMap::new(), detail_bytes: 0 },
        );
    }

    pub fn observe(&mut self, turn_id: &str, item_id: &str, kind: &str, event: &TraceEvent, now: &str, redactor: &Redactor) {
        let Some(trace) = self.turns.get_mut(turn_id) else { return };
        if item_id.is_empty() || utf16_len(item_id) > IDENTIFIER_LIMIT {
            return;
        }
        if !trace.steps.contains_key(item_id) {
            if trace.steps.len() >= STEP_LIMIT {
                return;
            }
            trace.steps.insert(item_id.to_string(), json!({ "id": item_id, "kind": kind, "startedAt": now, "endedAt": null }));
        }
        let step = trace.steps.get_mut(item_id).and_then(Value::as_object_mut).unwrap();
        if step.get("kind").and_then(Value::as_str) != Some("tool") {
            step.insert("kind".into(), json!(kind));
        }
        let tool = kind == "tool";
        if tool && !step.contains_key("text") {
            if let Some(t) = nonempty(&event.text) {
                step.insert("text".into(), json!(utf16_head(t, TEXT_LIMIT)));
            }
        }
        let command = event.command.as_deref().map(js_trim).filter(|c| !c.is_empty());
        if tool && !step.contains_key("command") {
            if let Some(c) = command {
                step.insert("command".into(), json!(utf16_head(&redactor.redact_text(c), TEXT_LIMIT)));
            }
        }
        if tool && !step.contains_key("recipientAgentIds") {
            if let Some(ids) = event.recipient_agent_ids.as_ref().filter(|v| !v.is_empty()) {
                step.insert("recipientAgentIds".into(), json!(ids));
            }
        }
        if tool && !step.contains_key("error") {
            if let Some(e) = nonempty(&event.error) {
                step.insert("error".into(), json!(e));
            }
        }
        if tool && !step.contains_key("activity") {
            if let Some(a) = nonempty(&event.activity) {
                step.insert("activity".into(), json!(a));
            }
        }
        if tool {
            if let Some(added) = event.targets.as_ref().filter(|v| !v.is_empty()) {
                let known: Vec<String> = step
                    .get("targets")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                step.insert("targets".into(), json!(merge_trace_targets(&known, added, redactor)));
            }
        }
        if event.completed && step.get("endedAt").is_some_and(Value::is_null) {
            step.insert("endedAt".into(), json!(now));
        }
        if event.completed && event.failed {
            step.insert("failed".into(), json!(true));
        }
        if step.get("kind").and_then(Value::as_str) == Some("tool") && (nonempty(&event.tool).is_some() || nonempty(&event.result).is_some()) {
            let prev = trace.outcomes.iter().position(|(id, _)| id == item_id);
            let (ptool, presult) = match prev {
                Some(i) => (trace.outcomes[i].1.tool.clone(), trace.outcomes[i].1.result.clone()),
                None => (None, None),
            };
            let outcome = ToolOutcome { tool: ptool.or(event.tool.clone()), result: event.result.clone().or(presult) };
            match prev {
                Some(i) => trace.outcomes[i].1 = outcome,
                None => trace.outcomes.push((item_id.to_string(), outcome)),
            }
        }
    }

    pub fn has_step_input(&self, turn_id: &str, item_id: &str) -> bool {
        self.turns.get(turn_id).is_some_and(|t| t.step_inputs.contains_key(item_id))
    }

    /// `parts` is a `StepInputParts` object (`input`, `inputTruncated`, `diffs`).
    pub fn keep_step_input(&mut self, turn_id: &str, item_id: &str, parts: &Value) {
        let Some(trace) = self.turns.get_mut(turn_id) else { return };
        if !trace.steps.contains_key(item_id) {
            return;
        }
        let has = |k: &str| parts.get(k).is_some_and(|v| !v.is_null());
        if !has("input") && !has("diffs") {
            return;
        }
        let mut merged = trace.step_inputs.get(item_id).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        for (k, v) in parts.as_object().into_iter().flatten() {
            merged.insert(k.clone(), v.clone());
        }
        trace.step_inputs.insert(item_id.to_string(), Value::Object(merged));
    }

    /// `takeStepInput`: `(started parts, used bytes)`, or `None` when the step is unknown.
    pub fn take_step_input(&mut self, turn_id: &str, item_id: &str) -> Option<(Option<Value>, usize)> {
        let trace = self.turns.get_mut(turn_id)?;
        if !trace.steps.contains_key(item_id) {
            return None;
        }
        let started = trace.step_inputs.remove(item_id);
        Some((started, trace.detail_bytes))
    }

    pub fn add_detail_bytes(&mut self, turn_id: &str, bytes: usize) {
        if let Some(t) = self.turns.get_mut(turn_id) {
            t.detail_bytes += bytes;
        }
    }

    pub fn tool_outcomes(&self, turn_id: &str) -> Vec<(String, ToolOutcome)> {
        self.turns.get(turn_id).map(|t| t.outcomes.clone()).unwrap_or_default()
    }

    /// `take`: removes the trace and returns `{startedAt, endedAt, steps}`.
    pub fn take(&mut self, turn_id: &str, ended_at: &str) -> Option<Value> {
        let t = self.turns.remove(turn_id)?;
        Some(json!({ "startedAt": t.started_at, "endedAt": ended_at, "steps": t.steps.into_iter().map(|(_, v)| v).collect::<Vec<_>>() }))
    }

    pub fn drop_turn(&mut self, turn_id: &str) {
        self.turns.remove(turn_id);
    }

    pub fn clear(&mut self) {
        self.turns.clear();
    }
}

/// `traceMessage`: index of the message that carries the trace of `turn_id`.
pub fn trace_message(messages: &[Value], turn_id: &str) -> Option<usize> {
    let mut thinking = None;
    for index in (0..messages.len()).rev() {
        let m = &messages[index];
        if m["author"].as_str() != Some("assistant") || m["turnId"].as_str() != Some(turn_id) {
            continue;
        }
        let item_type = m["itemType"].as_str();
        if item_type == Some("commentary") {
            thinking.get_or_insert(index);
            continue;
        }
        if matches!(item_type, Some("question_prompt" | "plan" | "subagents" | "memory-changes")) {
            continue;
        }
        if !js_trim(m["text"].as_str().unwrap_or("")).is_empty() {
            return Some(index);
        }
    }
    thinking
}
