//! Replays `tests/fixtures/memory-review.json`: the review prompt, the accepted skill suggestion, the chat transcript
//! and the work steps must equal what the TypeScript produced (prompts compared by length and sha256, the first few in full).
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn call(name: &str, params: Value) -> Value {
    RuntimeService::new().call(&format!("runtime:memory.{name}"), &params).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn fixture() -> Value {
    let path = format!("{}/tests/fixtures/memory-review.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn prompts_match_ts() {
    let all = fixture();
    let prompts = all["prompts"].as_array().unwrap();
    assert!(prompts.len() > 50);
    let mut with_skill = 0;
    for (i, p) in prompts.iter().enumerate() {
        let got = call("memoryReviewPrompt", json!({ "agent": p["agent"], "base": p["base"], "messages": p["messages"], "skillInput": p["skillInput"], "browsing": p["browsing"] }));
        let got = got.as_str().unwrap();
        if let Some(full) = p.get("prompt") {
            assert_eq!(got, full.as_str().unwrap(), "prompt {i}");
        }
        let digest: String = Sha256::digest(got.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(got.encode_utf16().count(), p["len"].as_u64().unwrap() as usize, "prompt {i} length");
        assert_eq!(digest, p["sha"].as_str().unwrap(), "prompt {i}");
        with_skill += usize::from(!p["skillInput"].is_null());
    }
    assert!(with_skill > 15);
}

#[test]
fn accepted_suggestions_match_ts() {
    let all = fixture();
    let cases = all["accepted"].as_array().unwrap();
    for c in cases {
        let got = call("acceptedSuggestion", json!({ "suggestion": c["suggestion"], "skills": c["skills"], "canCreate": c["canCreate"] }));
        assert_eq!(got, c["result"], "{c}");
    }
}

#[test]
fn transcripts_and_steps_match_ts() {
    let all = fixture();
    let cases = all["transcripts"].as_array().unwrap();
    for (i, t) in cases.iter().enumerate() {
        let got = call("chatTranscript", json!({ "agentName": t["agentName"], "messages": t["messages"], "budget": t["budget"] }));
        assert_eq!(got, t["result"], "transcript {i}");
        let steps = call("workSteps", json!({ "messages": t["messages"] }));
        assert_eq!(steps, t["steps"], "steps {i}");
    }
}
