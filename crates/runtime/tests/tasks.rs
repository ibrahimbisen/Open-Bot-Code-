//! Replays `tests/fixtures/tasks.json` (recorded by `tools/record-tasks.ts` from the exported helpers of `agent-tasks.ts`).
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};

fn fixture() -> Value {
    let path = format!("{}/tests/fixtures/tasks.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).expect("json")
}

fn replay(section: &str, method: &str, min: usize) {
    let all = fixture();
    let service = RuntimeService::new();
    let cases = all[section].as_array().unwrap();
    assert!(cases.len() >= min, "{section}: {}", cases.len());
    for case in cases {
        let got = service.call(&format!("runtime:tasks.{method}"), &case["input"]).unwrap_or_else(|e| panic!("{method}: {e:?}"));
        assert_eq!(got, case["result"], "{method} {}", case["input"]);
    }
}

#[test]
fn branch_titles_match_ts() {
    replay("branchTitles", "branchTitle", 250);
}

#[test]
fn report_text_and_cut_match_ts() {
    replay("reports", "taskReportText", 60);
    replay("cuts", "cutAnswer", 8);
}

#[test]
fn task_titles_match_ts() {
    replay("titles", "taskTitle", 300);
}

#[test]
fn tool_results_match_ts() {
    let all = fixture();
    let service = RuntimeService::new();
    let cases = all["results"].as_array().unwrap();
    assert!(cases.len() >= 90);
    for case in cases {
        let method = if case["input"]["kind"] == "started" { "startedTaskResult" } else { "messagedTaskResult" };
        let got = service.call(&format!("runtime:tasks.{method}"), &case["input"]).unwrap();
        assert_eq!(got, case["result"], "{}", case["input"]);
    }
}

#[test]
fn started_hold_pages_files_match_ts() {
    replay("started", "isStartedTask", 50);
    replay("holds", "publicHold", 14);
    replay("pages", "runPages", 150);
    replay("files", "branchFiles", 150);
}

#[test]
fn unknown_method_is_not_found() {
    assert!(RuntimeService::new().call("runtime:tasks.nope", &json!({})).is_err());
}
