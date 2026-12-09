//! Replays `tests/fixtures/turn-context.json` (recorded by `tools/record-turn-context.ts` from the real TS):
//! `routineLocalTime` over many dates and time zones, `memoryContext` (redaction and the byte budget), and sessions of
//! `TurnContext` calls on several threads, where every `take` must hand out the same blocks, byte for byte.
use codebot_runtime::delivery::local_time::routine_local_time;
use codebot_runtime::prompts::turn_context::{TurnContext, js_number_string, memory_context};
use codebot_runtime::redaction::Redactor;
use serde_json::Value;

fn fixture() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/turn-context.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn routine_local_time_matches_ts() {
    let fixture = fixture();
    let cases = fixture["localTimes"].as_array().unwrap();
    let mut with_line = 0;
    for case in cases {
        let at = case["scheduledFor"].as_str().unwrap();
        let zone = case["timeZone"].as_str();
        let want: Vec<String> = serde_json::from_value(case["lines"].clone()).unwrap();
        assert_eq!(routine_local_time(at, zone), want, "{at} in {zone:?}");
        with_line += usize::from(!want.is_empty());
    }
    assert!(cases.len() > 1500 && with_line > 1200);
}

#[test]
fn memory_context_matches_ts() {
    let fixture = fixture();
    let redactor = Redactor::new();
    let cases = fixture["memoryCases"].as_array().unwrap();
    let mut trimmed = 0;
    for (index, case) in cases.iter().enumerate() {
        let memories = case["memories"].as_array().unwrap();
        let options = &case["options"];
        let got = memory_context(
            memories,
            options.get("storedMemoryCount").and_then(Value::as_f64),
            options.get("memoryLimit").and_then(Value::as_f64),
            &redactor,
        );
        assert_eq!(
            got.to_string(),
            case["result"].to_string(),
            "memory case {index}"
        );
        trimmed +=
            usize::from(case["result"]["memories"].as_array().unwrap().len() < memories.len());
    }
    assert!(trimmed > 20, "the byte budget is exercised: {trimmed}");
}

#[test]
fn turn_context_matches_ts() {
    let fixture = fixture();
    let redactor = Redactor::new();
    let mut takes = 0;
    for (index, session) in fixture["sessions"].as_array().unwrap().iter().enumerate() {
        let mut context = TurnContext::new();
        for (step, op) in session["ops"].as_array().unwrap().iter().enumerate() {
            let thread = op["threadId"].as_str().unwrap();
            match op["kind"].as_str().unwrap() {
                "set" => context.set(thread, &op["params"], op["resume"].as_bool().unwrap()),
                "take" => {
                    let got = context.take(thread, op["command"].as_bool().unwrap(), &redactor);
                    let want: Vec<String> = serde_json::from_value(op["blocks"].clone()).unwrap();
                    assert_eq!(got, want, "session {index} step {step}");
                    takes += 1;
                }
                "resend" => context.resend(thread),
                "forget" => context.forget(thread),
                other => panic!("unknown op {other}"),
            }
        }
    }
    assert!(takes > 800);
}

#[test]
fn numbers_are_written_like_js() {
    for (x, text) in [
        (0.0, "0"),
        (-0.0, "0"),
        (12.5, "12.5"),
        (400.0, "400"),
        (-3.0, "-3"),
        (1e21, "1e+21"),
        (1.5e21, "1.5e+21"),
        (123456789012345680000.0, "123456789012345680000"),
        (0.000001, "0.000001"),
        (1e-7, "1e-7"),
        (1.25e-9, "1.25e-9"),
        (0.1 + 0.2, "0.30000000000000004"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "Infinity"),
    ] {
        assert_eq!(js_number_string(x), text);
    }
}
