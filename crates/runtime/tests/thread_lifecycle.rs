//! Replays the thread-lifecycle fixtures: `handoff-history.json` (the real `handoff-history.ts`: reads, renderers, digests) and
//! `thread-lifecycle.json` (the real `ThreadLifecycle` rotation and handoff methods with logging fakes, see
//! `tools/record-handoff-history.ts` and `tools/record-thread-lifecycle.ts`).
use codebot_runtime::redaction::Redactor;
use codebot_runtime::thread_lifecycle::ThreadLifecycle;
use codebot_runtime::thread_lifecycle::handoff_history::{
    HandoffHistory, HistoryDatabase, Names, Steps, append_routine_digest, handoff_has_history, has_earlier_chat, read_handoff_history, render_provider_handoff, render_routine_handoff,
    unsent_handoff,
};
use codebot_runtime::turn_lifecycle::{PortError, PortResult, TurnError, TurnPorts};
use serde_json::Value;
use std::collections::HashMap;

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// Serves the recorded `readAgentHistory` calls in order and checks the selections.
struct Reads<'a> {
    calls: &'a [Value],
    at: usize,
}

impl HistoryDatabase for Reads<'_> {
    fn read_agent_history(&mut self, agent_id: &str, thread_id: &str, selection: &Value) -> Result<Value, PortError> {
        let want = &self.calls[self.at];
        assert_eq!(want["a"][0], agent_id, "read #{} agent", self.at);
        assert_eq!(want["a"][1], thread_id, "read #{} thread", self.at);
        assert_eq!(&want["a"][2], selection, "read #{} selection", self.at);
        self.at += 1;
        Ok(want["r"].clone())
    }
}

fn map_of(value: &Value) -> HashMap<String, String> {
    value.as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default()
}

#[test]
fn handoff_history_matches_the_typescript_code() {
    let all = fixture("handoff-history.json");
    let redactor = Redactor::new();
    let step_sets: HashMap<&str, Steps> = HashMap::from([
        ("none", HashMap::new()),
        ("some", HashMap::from([("m0002".to_string(), "Ran tests; 3 passed.".to_string()), ("m0004".to_string(), "Edited auth.ts".to_string())])),
        (
            "many",
            (0..12).map(|i| (format!("m{:04}", i + 1), long_step(&format!("step{i}"), 700))).collect(),
        ),
        ("one", HashMap::from([("m0001".to_string(), long_step("single", 2500))])),
    ]);
    let mut renders = 0;
    for case in all["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let names: Names = map_of(&case["names"]);
        let mut reads = Reads { calls: case["reads"].as_array().unwrap(), at: 0 };
        let history = read_handoff_history(&redactor, &mut reads, "a1", "t1", &names).unwrap();
        assert_eq!(reads.at, reads.calls.len(), "{name}: fewer reads than the TS code");
        assert_eq!(history.to_json(), case["history"], "{name}: history");
        let runs = HandoffHistory::from_json(&case["runs"]);
        for render in case["renders"].as_array().unwrap() {
            renders += 1;
            if render["kind"] == "provider" {
                let options = &render["options"];
                let steps = &step_sets[render["steps"].as_str().unwrap()];
                let got = render_provider_handoff(&redactor, &history, &names, steps, options["branch"] == true, options["earlierChat"] == true);
                match (got, render.get("error")) {
                    (Err(message), Some(want)) => assert_eq!(&Value::String(message), want, "{name}: error"),
                    (Ok(text), None) => assert_eq!(text.map_or(Value::Null, Value::String), render["ok"], "{name}: provider {options} steps {}", render["steps"]),
                    (other, want) => panic!("{name}: got {other:?}, want {want:?}"),
                }
            } else {
                let got = render_routine_handoff(&redactor, &history, &names, (render["withRuns"] == true).then_some(&runs));
                assert_eq!(got.map_or(Value::Null, Value::String), render["ok"], "{name}: routine withRuns {}", render["withRuns"]);
            }
        }
    }
    assert!(renders > 100, "only {renders} renders");
    for check in all["earlierChecks"].as_array().unwrap() {
        let mut reads = Reads { calls: check["reads"].as_array().unwrap(), at: 0 };
        let got = has_earlier_chat(&mut reads, "a1", "t1", check["reset"].as_str()).unwrap();
        assert_eq!(Value::Bool(got), check["out"]);
        assert_eq!(reads.at, reads.calls.len());
    }
    for digest in all["digestCases"].as_array().unwrap() {
        let got = append_routine_digest(&redactor, digest["existing"].as_str(), digest["name"].as_str().unwrap(), digest["answer"].as_str().unwrap());
        assert_eq!(got, digest["out"].as_str().unwrap(), "digest of {}", digest["name"]);
    }
    for case in all["unsent"].as_array().unwrap() {
        let got = unsent_handoff(case["current"].as_str().unwrap(), case["sent"].as_str());
        assert_eq!(got.map_or(Value::Null, Value::String), case["out"], "unsent");
    }
    for case in all["hasHistory"].as_array().unwrap() {
        assert_eq!(Value::Bool(handoff_has_history(case["text"].as_str().unwrap())), case["out"], "has history of {}", case["text"]);
    }
}

/// The recorder's `filler(n, seed)`.
fn long_step(seed: &str, n: usize) -> String {
    let mut text = String::new();
    while text.chars().count() < n {
        text.push_str(&format!("{seed} line {}. ", text.chars().count()));
    }
    text.chars().take(n).collect()
}

struct Replay<'a> {
    expected: &'a [Value],
    at: usize,
    label: String,
}

impl TurnPorts for Replay<'_> {
    fn call(&mut self, name: &str, args: &[Value]) -> PortResult {
        let Some(want) = self.expected.get(self.at) else { panic!("{}: extra call #{}: {name} {}", self.label, self.at, Value::Array(args.to_vec())) };
        let want_args = &want["a"];
        let got_args = Value::Array(args.to_vec());
        if want["k"] != name || *want_args != got_args {
            panic!("{}: call #{} differs\n  want {} {want_args}\n  got  {name} {got_args}", self.label, self.at, want["k"]);
        }
        self.at += 1;
        Ok(want.get("r").cloned().unwrap_or(Value::Null))
    }

    fn put_snapshot(&mut self, _agent_id: &str, _thread_id: &str, _snapshot: &Value) {}
}

#[test]
fn thread_lifecycle_matches_the_typescript_code() {
    let all = fixture("thread-lifecycle.json");
    let redactor = Redactor::new();
    let mut checked = 0;
    for scenario in all["scenarios"].as_array().unwrap() {
        let name = scenario["name"].as_str().unwrap();
        let agents = scenario["cfg"]["agents"].as_array().unwrap();
        let mut lifecycle = ThreadLifecycle::new();
        for (index, op) in scenario["ops"].as_array().unwrap().iter().enumerate() {
            assert!(op["error"].is_null(), "{name}: the recorder failed");
            let kind = op["op"]["op"].as_str().unwrap();
            let mut replay = Replay { expected: op["calls"].as_array().unwrap(), at: 0, label: format!("{name} op {index} {kind}") };
            let agent_id = op["op"]["agent"].as_str().unwrap();
            let thread = op["op"]["thread"].as_str().unwrap_or("");
            let ext = op["op"]["ext"].as_str().unwrap_or("");
            let outcome: Result<Value, TurnError> = match kind {
                "handoff" => lifecycle.build_provider_handoff(&mut replay, &redactor, agent_id, thread).map(|t| t.map_or(Value::Null, Value::String)),
                "rotates" => lifecycle.rotates_session(&mut replay, agent_id, ext).map(Value::Bool),
                "retire" => {
                    let agent = agents.iter().find(|a| a["id"] == agent_id).unwrap_or(&agents[0]).clone();
                    lifecycle.retire_provider_session(&mut replay, &agent, ext).map(|()| Value::Null)
                }
                "rotate" => lifecycle.rotate_provider_session(&mut replay, agent_id, "codex", ext).map(|t| t.map_or(Value::Null, Value::String)),
                "drop" => lifecycle.drop_refused_provider_session(&mut replay, agent_id, ext).map(|()| Value::Null),
                other => panic!("unknown op {other}"),
            };
            match outcome {
                Ok(result) => assert_eq!(result, op["result"], "{}: result", replay.label),
                Err(error) => panic!("{}: {error:?}", replay.label),
            }
            assert_eq!(replay.at, replay.expected.len(), "{}: fewer calls than the TS code made", replay.label);
            checked += replay.at;
        }
    }
    assert!(checked > 100, "only {checked} calls replayed");
}
