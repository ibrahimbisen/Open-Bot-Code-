//! Replays `tests/fixtures/prompts.json` and `usage_collection.json` (recorded by `tools/record-prompts.ts`).
use codebot_runtime::prompts::*;
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).expect("json")
}

/// Numbers compare by value (JS has no int/float split).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w))),
        _ => a == b,
    }
}

fn cases<'a>(all: &'a Value, kind: &str) -> &'a Vec<Value> {
    all[kind].as_array().unwrap_or_else(|| panic!("no fixture kind {kind}"))
}

/// Every text case also goes through the JSON entry (`runtime:text.<kind>`), the way the adapter calls it.
fn through_service(kind: &str, args: &Value) -> Value {
    RuntimeService::new().call(&format!("runtime:text.{kind}"), args).unwrap_or_else(|e| panic!("{kind}: {e:?} for {args}"))
}

fn check_all(all: &Value, kind: &str, min: usize) {
    let list = cases(all, kind);
    assert!(list.len() >= min, "{kind}: {} cases", list.len());
    for case in list {
        let got = through_service(kind, &case["args"]);
        assert!(same(&got, &case["result"]), "{kind}\nargs: {}\ngot:  {got}\nwant: {}", case["args"], case["result"]);
    }
}

#[test]
fn text_builders_match_ts() {
    let all = fixture("prompts.json");
    for (kind, min) in [
        ("finishCheckPrompt", 60),
        ("finishCheckGap", 30),
        ("steerNote", 2),
        ("sectionTeammatesUpdate", 15),
        ("savedLoginsUpdate", 6),
        ("isTurnContextBlock", 20),
        ("withoutTurnContext", 20),
        ("restartedResultInput", 10),
        ("teammatePrompts", 20),
        ("combinedPromptInput", 15),
        ("messageIds", 3),
        ("visualReplyFileName", 10),
        ("toolGuidance", 150),
        ("deferredNote", 4),
    ] {
        check_all(&all, kind, min);
    }
}

#[test]
fn task_report_framing_matches_ts() {
    let all = fixture("prompts.json");
    let list = cases(&all, "taskReportFraming");
    assert!(list.len() >= 100);
    for case in list {
        let a = &case["args"];
        let waiting: Vec<String> = a["waiting"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
        let mut lines = task_report_framing(a["taskId"].as_str().unwrap(), &a["report"], &waiting);
        lines.push("--- collaborator message ---".to_string());
        lines.push("hello".to_string());
        assert_eq!(Value::String(lines.join("\n")), case["result"], "{a}");
    }
}

#[test]
fn skipped_routine_note_is_in_ts_prompt() {
    let all = fixture("prompts.json");
    for case in cases(&all, "skippedRoutineRunsNote") {
        let a = &case["args"];
        let note = skipped_routine_runs_note(&a["skipped"], a["limit"].as_i64().unwrap());
        assert!(case["result"].as_str().unwrap().contains(&note), "{note}\nnot in {}", case["result"]);
    }
}

#[test]
fn usage_collection_matches_ts() {
    let list = fixture("usage_collection.json");
    let list = list.as_array().unwrap();
    assert!(list.len() > 1000);
    let service = RuntimeService::new();
    let mut records = 0;
    for case in list {
        let got = service.call("runtime:usage.collect", &case["args"]).expect("collect");
        records += case["actions"].as_array().unwrap().len();
        assert!(same(&got["actions"], &case["actions"]), "args: {}\ngot:  {}\nwant: {}", case["args"], got["actions"], case["actions"]);
    }
    assert!(records > 800, "{records}");
}

#[test]
fn unknown_methods_are_rejected() {
    let service = RuntimeService::new();
    assert_eq!(service.call("runtime:nope.x", &json!({})).unwrap_err().code, -32601);
    assert_eq!(service.call("runtime:text.nope", &json!({})).unwrap_err().code, -32601);
    assert_eq!(service.call("runtime:text.isTurnContextBlock", &json!({})).unwrap_err().code, -32602);
}
