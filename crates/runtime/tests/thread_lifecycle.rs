//! Replays `handoff-history.json` (the real `handoff-history.ts`: reads, renderers, digests; see
//! `tools/record-handoff-history.ts`). The `ThreadLifecycle` methods themselves (rotation, handoff, start, resume) are
//! replayed by `tests/thread_start.rs` from `tools/record-thread-start.ts`.
use codebot_runtime::redaction::Redactor;
use codebot_runtime::thread_lifecycle::handoff_history::{
    HandoffHistory, HistoryDatabase, Names, Steps, append_routine_digest, handoff_has_history, has_earlier_chat, read_handoff_history, render_provider_handoff, render_routine_handoff,
    unsent_handoff,
};
use codebot_runtime::turn_lifecycle::PortError;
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
