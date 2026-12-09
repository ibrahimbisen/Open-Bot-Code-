//! Replays `tests/fixtures/schemas.json`: `compact` on the raw zod JSON schema of every tool of the app (and hand-made
//! ones) must give the schema `advertisedJsonSchema` gave, and the typed-argument helpers must match.
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};

fn call(name: &str, params: Value) -> Value {
    RuntimeService::new().call(&format!("runtime:schemas.{name}"), &params).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

#[test]
fn schemas_match_ts() {
    let path = format!("{}/tests/fixtures/schemas.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let schemas = all["schemas"].as_array().unwrap();
    assert!(schemas.len() > 60, "{}", schemas.len());
    for s in schemas {
        let got = call("compact", json!({ "schema": s["raw"] }));
        // key order matters to TS (it compares JSON text), so compare the text too
        assert_eq!(serde_json::to_string(&got).unwrap(), serde_json::to_string(&s["result"]).unwrap(), "{}", s["name"]);
    }
    let mut changed = 0;
    let typed = all["typed"].as_array().unwrap();
    assert!(typed.len() > 400, "{}", typed.len());
    for t in typed {
        let schema = schemas.iter().find(|s| s["name"] == t["schema"]).unwrap();
        let got = call("withSchemaTypes", json!({ "args": t["args"], "schema": schema["result"] }));
        assert_eq!(got, t["typed"], "{} {}", t["schema"], t["args"]);
        changed += usize::from(got != t["args"]);
        let paths = call("nullStructuredItemPaths", json!({ "args": t["args"], "schema": schema["result"] }));
        assert_eq!(paths, t["nullPaths"], "{} {}", t["schema"], t["args"]);
    }
    assert!(changed > 50, "{changed}");
}
