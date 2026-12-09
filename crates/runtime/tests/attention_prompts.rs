//! Replays `tests/fixtures/attention-prompts.json` (recorded by `tools/record-attention-prompts.ts` from the real
//! `prompts.ts`, `plan-approval.ts` and `runtime-snapshot.ts`).
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};

fn replay(section: &str, min: usize) {
    let path = format!(
        "{}/tests/fixtures/attention-prompts.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let service = RuntimeService::new();
    let cases = all[section].as_array().unwrap();
    assert!(cases.len() >= min, "{section}: {}", cases.len());
    for case in cases {
        let mut input = case["input"].clone();
        let kind = match input.as_object_mut().and_then(|o| o.remove("kind")) {
            Some(Value::String(kind)) => kind,
            _ => "planApprovalQuestion".to_string(),
        };
        let got = service
            .call(&format!("runtime:attention.{kind}"), &input)
            .unwrap_or_else(|e| panic!("{kind}: {e:?} for {input}"));
        assert_eq!(got, case["result"], "{kind} {input}");
    }
}

#[test]
fn plan_approval_question_matches_ts() {
    replay("plans", 15);
}

fn load() -> Value {
    let path = format!(
        "{}/tests/fixtures/attention-prompts.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn call(service: &RuntimeService, method: &str, input: Value) -> Value {
    service
        .call(&format!("runtime:attention.{method}"), &input)
        .unwrap_or_else(|e| panic!("{method}: {e:?} for {input}"))
}

#[test]
fn question_builders_match_ts() {
    replay("questions", 2);
    let all = load();
    let service = RuntimeService::new();
    let bundles = all["bundles"].as_array().unwrap();
    assert!(bundles.len() >= 90);
    let ids = |built: &Value| {
        Value::Array(
            built
                .as_array()
                .unwrap()
                .iter()
                .filter(|q| q["id"].as_str().is_some_and(|id| id.starts_with("<uuid")))
                .map(|q| q["id"].clone())
                .collect(),
        )
    };
    for b in bundles {
        let built = &b["built"];
        assert_eq!(
            call(
                &service,
                "promptQuestions",
                json!({ "params": b["params"], "ids": ids(built) })
            ),
            *built,
            "promptQuestions {}",
            b["params"]
        );
        assert_eq!(
            call(
                &service,
                "promptQuestionsProblem",
                json!({ "questions": built })
            ),
            b["problem"],
            "problem {built}"
        );
        assert_eq!(
            call(
                &service,
                "validPromptQuestions",
                json!({ "questions": built })
            ),
            b["valid"]
        );
        assert_eq!(
            call(
                &service,
                "promptResolution",
                json!({ "questions": built, "answers": b["answers"] })
            ),
            b["resolution"]
        );
        assert_eq!(
            call(
                &service,
                "questionPromptText",
                json!({ "questions": built, "resolution": null })
            ),
            b["textBlank"]
        );
        assert_eq!(
            call(
                &service,
                "questionPromptText",
                json!({ "questions": built, "resolution": b["resolution"] })
            ),
            b["textAnswered"],
            "{built}"
        );
        assert_eq!(
            call(
                &service,
                "lateAnswerText",
                json!({ "questions": built, "answers": b["answers"] })
            ),
            b["late"]
        );
    }
}

#[test]
fn elicitation_matches_ts() {
    replay("elicit", 150);
    let all = load();
    let service = RuntimeService::new();
    let bundles = all["elicitBundles"].as_array().unwrap();
    assert!(bundles.len() >= 150);
    for b in bundles {
        let params = &b["params"];
        assert_eq!(
            call(
                &service,
                "mcpElicitationQuestions",
                json!({ "params": params })
            ),
            b["questions"],
            "questions {params}"
        );
        assert_eq!(
            call(
                &service,
                "declinedMcpElicitationText",
                json!({ "params": params })
            ),
            b["declined"],
            "declined {params}"
        );
        assert_eq!(
            call(&service, "mcpToolCallConsent", json!({ "params": params })),
            b["consent"],
            "consent {params}"
        );
        assert_eq!(
            call(
                &service,
                "mcpElicitationResult",
                json!({ "params": params, "answers": b["answers"] })
            ),
            b["result"],
            "result {params} {}",
            b["answers"]
        );
        assert_eq!(
            call(
                &service,
                "elicitationFieldQuestions",
                json!({ "params": params, "subject": "Subject" })
            ),
            b["fieldQuestions"],
            "fields {params}"
        );
    }
}

#[test]
fn results_and_locations_match_ts() {
    replay("results", 100);
}

#[test]
fn takeover_results_match_ts() {
    replay("takeovers", 180);
}

#[test]
fn runtime_snapshot_compaction_matches_ts() {
    replay("snapshots", 200);
}
