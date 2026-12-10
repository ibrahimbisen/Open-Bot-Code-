//! Replays `tests/fixtures/history-import.json`, recorded from the TypeScript `importProviderHistory`,
//! `messagesFromThreadItems` and `mergeProviderHistoryMessages` by `tools/record-history-import.ts`, through
//! `engine_routes::history_import` and `engine_routes::history_messages`: every dependency call (name and arguments),
//! in order, with the recorded answers, and the same result or error.
use codebot_agent_host::engine_routes::history_import::{Import, ImportInput, ImportPorts};
use codebot_agent_host::engine_routes::history_messages::{merge_provider_history_messages, messages_from_thread_items};
use codebot_runtime::redaction::Redactor;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::VecDeque;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/history-import.json")).expect("fixture")
}

/// The recorded calls of one case, checked one by one.
struct Replay {
    case: String,
    calls: VecDeque<Value>,
    done: usize,
}

impl Replay {
    fn new(case: &str, calls: &Value) -> Self {
        Self { case: case.to_string(), calls: calls.as_array().cloned().unwrap_or_default().into(), done: 0 }
    }

    fn next(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        let expected = self.calls.pop_front().unwrap_or_else(|| panic!("{}: call {} is {name} {args:?}, none recorded", self.case, self.done));
        assert_eq!(expected["k"], name, "{}: call {}", self.case, self.done);
        assert_eq!(expected["a"], Value::Array(args.to_vec()), "{}: arguments of call {} ({name})", self.case, self.done);
        self.done += 1;
        match expected.get("e").and_then(Value::as_str) {
            Some(error) => Err(error.to_string()),
            None => Ok(expected.get("r").cloned().unwrap_or(Value::Null)),
        }
    }

    fn finish(&self) {
        assert!(self.calls.is_empty(), "{}: {} recorded calls not made, next: {}", self.case, self.calls.len(), self.calls[0]);
    }
}

impl ImportPorts for Replay {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        self.next(name, args)
    }
}

#[test]
fn the_imports_match_the_typescript_function() {
    let fixture = fixture();
    let redactor = Redactor::new();
    let imports = fixture["imports"].as_array().expect("imports");
    assert_eq!(imports.len(), 14);
    for case in imports {
        let name = case["name"].as_str().unwrap_or_default();
        let mut ports = Replay::new(name, &case["calls"]);
        let outcome = (|| {
            let (import, request) = Import::begin(&mut ports, ImportInput::from_json(&case["input"]))?;
            ports.next("readHistory", &[request])?;
            let fragments = case["fragments"].as_array().cloned().unwrap_or_default();
            let failure = case["readError"].as_str().map(str::to_string);
            import.consume_read(&mut ports, &redactor, &fragments, failure)
        })();
        match outcome {
            Ok(result) => assert_eq!(result, case["result"], "{name}: result"),
            Err(error) => assert_eq!(Some(error.as_str()), case["error"].as_str(), "{name}: error"),
        }
        ports.finish();
    }
}

#[test]
fn the_thread_item_messages_match_the_typescript_function() {
    let fixture = fixture();
    let redactor = Redactor::new();
    for (index, case) in fixture["messages"].as_array().expect("messages").iter().enumerate() {
        let replay = RefCell::new(Replay::new(&format!("messages case {index}"), &case["calls"]));
        let lookup = |name: &'static str| {
            let replay = &replay;
            move |id: &str| replay.borrow_mut().next(name, &[Value::String(id.to_string())]).ok().filter(Value::is_object)
        };
        let (mut find_delivery, mut find_message_delivery) = (lookup("findDelivery"), lookup("findMessageDelivery"));
        let messages = messages_from_thread_items(
            &redactor,
            case["agentId"].as_str().unwrap_or_default(),
            &case["turn"],
            case["items"].as_array().map_or(&[], Vec::as_slice),
            case["itemOffset"].as_i64().unwrap_or(0),
            &mut find_delivery,
            &mut find_message_delivery,
            case["nowMs"].as_f64().unwrap_or(0.0),
        );
        assert_eq!(Value::Array(messages), case["result"], "messages case {index}");
        replay.borrow().finish();
    }
}

#[test]
fn the_history_merges_match_the_typescript_function() {
    let fixture = fixture();
    for (index, case) in fixture["merges"].as_array().expect("merges").iter().enumerate() {
        let list = |key: &str| case[key].as_array().cloned().unwrap_or_default();
        let merged = merge_provider_history_messages(&list("stored"), &list("imported"), case["provider"].as_str());
        assert_eq!(Value::Array(merged), case["result"], "merge case {index}");
    }
}
