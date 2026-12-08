//! Replays requests recorded from the TS host (tests/golden/ts-host.golden.jsonl,
//! made by tests/golden/record.mjs) against the Rust host and compares every response.

use codebot_db::{Host, handle_line};
use serde_json::Value;

#[test]
fn rust_host_matches_ts_host_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap().replace('\\', "/");
    let text = include_str!("golden/ts-host.golden.jsonl");
    let mut host = Host::new();
    let mut mismatches = Vec::new();
    for line in text.lines() {
        let entry: Value = serde_json::from_str(line).unwrap();
        if let Some(setup) = entry.get("setup") {
            let path = format!("{root}/{}", setup["file"].as_str().unwrap());
            if let Some(content) = setup.get("text").and_then(Value::as_str) {
                std::fs::write(&path, content).unwrap();
            } else {
                let db = rusqlite::Connection::open(&path).unwrap();
                for sql in setup["sql"].as_array().unwrap() {
                    db.execute_batch(sql.as_str().unwrap()).unwrap();
                }
            }
            continue;
        }
        let Some(request) = entry.get("request") else {
            continue;
        };
        let mut request = request.clone();
        request["id"] = entry["id"].clone();
        let wire = request.to_string().replace("{{DIR}}", &root);
        let got = handle_line(&mut host, &wire).expect("a response");
        let got: Value = serde_json::from_str(&got.replace(&root, "{{DIR}}")).unwrap();
        if got != entry["response"] {
            mismatches.push(format!(
                "id {} sql {}\n  ts:   {}\n  rust: {}",
                entry["id"],
                request["sql"],
                trim(&entry["response"]),
                trim(&got)
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}

fn trim(v: &Value) -> String {
    let s = v.to_string();
    if s.len() > 300 {
        format!("{}...", s.chars().take(300).collect::<String>())
    } else {
        s
    }
}
