//! Replays tests/fixtures/browser-schema.json (recorded from the TypeScript by tools/record-browser-schema.ts):
//! `repairBrowserToolInput`, `parseBrowserToolCall` and `parseBrowserStep` on a corpus of valid and broken calls.
//! The repaired value and the parsed arguments must match as JSON text (key order included); the error messages
//! (zod's `prettifyError`) must match exactly.

use codebot_runtime::tools::net::browser::js::Js;
use codebot_runtime::tools::net::browser::repair::repair_browser_tool_input;
use codebot_runtime::tools::net::browser::schema::{parse_browser_step, parse_browser_tool_args};
use serde_json::{Value, json};

fn expand(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(expand).collect()),
        Value::Object(o) => match o.get("$repeat") {
            Some(r) => Value::String(r[0].as_str().unwrap().repeat(r[1].as_u64().unwrap() as usize)),
            None => Value::Object(o.iter().map(|(k, x)| (k.clone(), expand(x))).collect()),
        },
        other => other.clone(),
    }
}

fn fixture() -> Value {
    let path = format!("{}/tests/fixtures/browser-schema.json", env!("CARGO_MANIFEST_DIR"));
    expand(&serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
}

fn outcome(result: Result<Option<Value>, String>) -> Value {
    match result {
        Ok(Some(value)) => json!({ "ok": value }),
        Ok(None) => json!({}),
        Err(message) => json!({ "throw": message }),
    }
}

fn short(value: &Value) -> String {
    let text = value.to_string();
    if text.chars().count() > 600 { format!("{}…", text.chars().take(600).collect::<String>()) } else { text }
}

#[test]
fn tool_arguments_match_the_typescript() {
    let fixture = fixture();
    let calls = fixture["calls"].as_array().unwrap();
    assert!(calls.len() > 4000);
    let mut failures = Vec::new();
    for (index, call) in calls.iter().enumerate() {
        let tool = call["tool"].as_str().unwrap();
        let input = if call["undefinedArgs"] == json!(true) { Js::Undefined } else { Js::from_json(&call["args"]) };
        let repaired = outcome(Ok(repair_browser_tool_input(tool, &input).to_json()));
        let parsed = outcome(
            parse_browser_tool_args(tool, &input)
                .map(|args| Some(json!({ "tool": tool, "args": args.to_json().unwrap_or(Value::Null) }))),
        );
        for (what, got, want) in [("repair", &repaired, &call["repair"]), ("parse", &parsed, &call["parse"])] {
            // As JSON text: key order counts (`Value` equality ignores it).
            let (got_text, want_text) = (got.to_string(), want.to_string());
            if got_text != want_text {
                failures.push(format!(
                    "#{index} {tool} {what}\n  args: {}\n  want: {}\n  got:  {}",
                    short(&call["args"]),
                    short(want),
                    short(got)
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{} mismatches:\n{}", failures.len(), failures.iter().take(25).cloned().collect::<Vec<_>>().join("\n"));
}

#[test]
fn script_steps_match_the_typescript() {
    let fixture = fixture();
    let steps = fixture["steps"].as_array().unwrap();
    assert!(steps.len() > 1000);
    let mut failures = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        let got = outcome(parse_browser_step(&Js::from_json(&step["step"])).map(|value| value.to_json()));
        // As JSON text: key order counts (`Value` equality ignores it).
        let (got_text, want_text) = (got.to_string(), step["parse"].to_string());
        if got_text != want_text {
            failures.push(format!(
                "#{index}\n  step: {}\n  want: {}\n  got:  {}",
                short(&step["step"]),
                short(&step["parse"]),
                short(&got)
            ));
        }
    }
    assert!(failures.is_empty(), "{} mismatches:\n{}", failures.len(), failures.iter().take(25).cloned().collect::<Vec<_>>().join("\n"));
}
