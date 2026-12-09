//! Replays `tests/fixtures/agent-memories.json` (recorded by `tools/record-agent-memories.ts`): the real TypeScript
//! `AgentMemories` on a real `AgentMemoryStore`. Every step logs the calls of the TypeScript code to its store and its
//! conversation runtime, and the events it emitted. The replay drives the Rust `AgentMemories` with a scripted backend
//! and host that return the recorded results, and fails on the first call, argument, event or return value that differs.

use codebot_runtime::memory::agent_memories::{AgentMemories, MemoryHost, ReviewOperation};
use codebot_runtime::memory::backend::*;
use codebot_runtime::tools::ToolCall;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

#[derive(Default)]
struct Log {
    entries: VecDeque<Value>,
    context: String,
}

type Shared = Rc<RefCell<Log>>;

impl Log {
    fn next(&mut self, kind: &str, what: &str) -> Value {
        let Some(entry) = self.entries.pop_front() else {
            panic!(
                "{}: the Rust code made an extra {kind} call: {what}",
                self.context
            )
        };
        assert_eq!(
            entry["k"], kind,
            "{}: expected {} but the Rust code did {kind}: {what}",
            self.context, entry
        );
        entry
    }
}

fn decode<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("cannot decode {value}: {e}"))
}

fn error_of(entry: &Value) -> Option<MemoryError> {
    let threw = entry.get("threw").filter(|v| !v.is_null())?;
    Some(MemoryError {
        selection: threw["selection"].as_bool().unwrap(),
        message: threw["message"].as_str().unwrap().to_string(),
    })
}

struct Scripted(Shared);

impl Scripted {
    fn call(&self, method: &str, args: Value) -> MemResult<Value> {
        let entry = self
            .0
            .borrow_mut()
            .next("store", &format!("{method} {args}"));
        let log = self.0.borrow();
        assert_eq!(
            entry["m"], method,
            "{}: expected {} but got {method} {args}",
            log.context, entry
        );
        assert_eq!(
            entry["args"], args,
            "{}: arguments of {method}",
            log.context
        );
        match error_of(&entry) {
            Some(error) => Err(error),
            None => Ok(entry["ret"].clone()),
        }
    }
}

fn changes_json(changes: &[SelectionChange]) -> Value {
    json!(changes.iter().map(|c| json!({ "memoryId": c.memory_id, "inclusion": c.inclusion, "expectedRevision": c.expected_revision })).collect::<Vec<_>>())
}

impl MemoryBackend for Scripted {
    fn limit(&mut self) -> usize {
        self.call("limit", json!([]))
            .map(|v| v.as_u64().unwrap() as usize)
            .unwrap()
    }
    fn list(&mut self, agent_id: &str) -> MemResult<Vec<AgentMemory>> {
        self.call("list", json!([agent_id])).map(|v| decode(&v))
    }
    fn get(&mut self, agent_id: &str, memory_id: &str) -> MemResult<Option<AgentMemory>> {
        self.call("get", json!([agent_id, memory_id]))
            .map(|v| decode(&v))
    }
    fn create_manual(&mut self, agent_id: &str, text: &str) -> MemResult<AgentMemory> {
        self.call("createManual", json!([agent_id, text]))
            .map(|v| decode(&v))
    }
    fn update_manual(
        &mut self,
        agent_id: &str,
        memory_id: &str,
        text: &str,
    ) -> MemResult<AgentMemory> {
        self.call("updateManual", json!([agent_id, memory_id, text]))
            .map(|v| decode(&v))
    }
    fn save_automatic(&mut self, input: &SaveAutomatic) -> MemResult<Option<AgentMemory>> {
        let mut map = Map::new();
        map.insert("agentId".into(), json!(input.agent_id));
        if let Some(id) = &input.memory_id {
            map.insert("memoryId".into(), json!(id));
        }
        map.insert("text".into(), json!(input.text));
        map.insert("sourceTurnId".into(), json!(input.source_turn_id));
        if let Some(expected) = &input.expected_updated_at {
            map.insert("expectedUpdatedAt".into(), json!(expected));
        }
        if let Some(revision) = input.expected_selection_revision {
            map.insert("expectedSelectionRevision".into(), json!(revision));
        }
        if let Some(site) = &input.site {
            map.insert("site".into(), json!(site));
        }
        self.call("saveAutomatic", json!([Value::Object(map)]))
            .map(|v| decode(&v))
    }
    fn delete(
        &mut self,
        agent_id: &str,
        memory_id: &str,
        expected_updated_at: Option<Option<&str>>,
    ) -> MemResult<bool> {
        let mut args = vec![json!(agent_id), json!(memory_id)];
        if let Some(expected) = expected_updated_at {
            args.push(json!(expected));
        }
        self.call("delete", Value::Array(args))
            .map(|v| v.as_bool().unwrap())
    }
    fn clear(&mut self, agent_id: &str) -> MemResult<usize> {
        self.call("clear", json!([agent_id]))
            .map(|v| v.as_u64().unwrap() as usize)
    }
    fn duplicate(&mut self, source: &str, target: &str) -> MemResult<Vec<AgentMemory>> {
        self.call("duplicate", json!([source, target]))
            .map(|v| decode(&v))
    }
    fn list_selections(&mut self, agent_id: &str) -> MemResult<Vec<Selection>> {
        self.call("listSelections", json!([agent_id]))
            .map(|v| decode(&v))
    }
    fn get_selection(&mut self, agent_id: &str, memory_id: &str) -> MemResult<Option<Selection>> {
        self.call("getSelection", json!([agent_id, memory_id]))
            .map(|v| decode(&v))
    }
    fn selection_state(&mut self, agent_id: &str) -> MemResult<SelectionState> {
        self.call("selectionState", json!([agent_id]))
            .map(|v| decode(&v))
    }
    fn set_inclusions(
        &mut self,
        agent_id: &str,
        changes: &[SelectionChange],
        actor: Actor,
    ) -> MemResult<SelectionState> {
        self.call(
            "setInclusions",
            json!([agent_id, changes_json(changes), actor.as_str()]),
        )
        .map(|v| decode(&v))
    }
    fn initialize_selection(&mut self, agent_id: &str) -> MemResult<()> {
        self.call("initializeSelection", json!([agent_id]))
            .map(|_| ())
    }
    fn search(
        &mut self,
        agent_id: &str,
        query: &str,
        limit: Option<usize>,
    ) -> MemResult<MemoryPage> {
        self.call("search", json!([agent_id, query, limit]))
            .map(|v| decode(&v))
    }
    fn list_page(&mut self, agent_id: &str, after: Option<&str>) -> MemResult<MemoryPage> {
        self.call("listPage", json!([agent_id, after]))
            .map(|v| decode(&v))
    }
    fn transaction(
        &mut self,
        operation: &mut dyn FnMut(&mut dyn MemoryBackend) -> MemResult<()>,
    ) -> MemResult<()> {
        let entry = self.0.borrow_mut().next("tx", "withMemoryTransaction");
        let context = self.0.borrow().context.clone();
        let result = operation(self);
        match (&result, error_of(&entry)) {
            (Ok(()), None) => {}
            (Err(got), Some(want)) => {
                assert_eq!(got, &want, "{context}: the error of the transaction")
            }
            (got, want) => panic!(
                "{context}: the transaction ended with {got:?}, the TypeScript with {want:?}"
            ),
        }
        result
    }
}

struct ScriptedHost(Shared);

impl MemoryHost for ScriptedHost {
    fn require_known_agent(&mut self, agent_id: &str) -> Result<String, String> {
        let entry = self
            .0
            .borrow_mut()
            .next("conv", &format!("requireKnownAgent {agent_id}"));
        assert_eq!(entry["m"], "requireKnownAgent", "{entry}");
        assert_eq!(entry["args"], json!([agent_id]));
        match error_of(&entry) {
            Some(error) => Err(error.message),
            None => Ok(entry["ret"]["id"].as_str().unwrap().to_string()),
        }
    }
    fn unload_agent_threads(&mut self, agent_id: &str) {
        let entry = self
            .0
            .borrow_mut()
            .next("conv", &format!("unloadAgentThreads {agent_id}"));
        assert_eq!(entry["m"], "unloadAgentThreads", "{entry}");
        assert_eq!(entry["args"], json!([agent_id]));
    }
    fn public_thread_id(&mut self, agent_id: &str, thread_id: &str) -> String {
        let entry = self
            .0
            .borrow_mut()
            .next("conv", &format!("publicThreadId {agent_id} {thread_id}"));
        assert_eq!(entry["m"], "publicThreadId", "{entry}");
        assert_eq!(entry["args"], json!([agent_id, thread_id]));
        entry["ret"].as_str().unwrap().to_string()
    }
    fn emit(&mut self, event: Value) {
        let entry = self.0.borrow_mut().next("emit", &event.to_string());
        assert_eq!(entry["event"], event, "{}: event", self.0.borrow().context);
    }
    fn emit_error(&mut self, code: &str, error: &str, agent_id: Option<&str>) {
        let entry = self
            .0
            .borrow_mut()
            .next("error", &format!("{code} {error}"));
        let context = self.0.borrow().context.clone();
        assert_eq!(entry["code"], code, "{context}");
        assert_eq!(entry["message"], error, "{context}");
        assert_eq!(entry["agentId"], json!(agent_id), "{context}");
    }
}

/// `value.replace(/secret-\d+/g, "[redacted]")`.
fn redact(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("secret-") {
        let after = &rest[at + 7..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            out.push_str(&rest[..at + 7]);
            rest = after;
        } else {
            out.push_str(&rest[..at]);
            out.push_str("[redacted]");
            rest = &after[digits..];
        }
    }
    out.push_str(rest);
    out
}

fn fixture() -> Value {
    let path = format!(
        "{}/tests/fixtures/agent-memories.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}")))
        .expect("json")
}

fn to_json<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}

fn text<'a>(step: &'a Value, key: &str) -> &'a str {
    step[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} in {step}"))
}

/// Run one recorded step on the Rust code. `Ok` is the value the TypeScript step returned.
fn run_step(
    memories: &mut AgentMemories<Scripted, ScriptedHost>,
    step: &Value,
) -> Result<Value, MemoryError> {
    let agent = step["agentId"].as_str().unwrap_or_default();
    match text(step, "op") {
        "tool" => {
            let call = ToolCall {
                thread_id: "thr".into(),
                turn_id: text(step, "turnId").into(),
                call_id: text(step, "callId").into(),
                owner_agent_id: None,
                namespace: Some("codebot".into()),
                tool: text(step, "tool").into(),
                arguments: Some(step["args"].clone()),
            };
            Ok(memories
                .handle_tool(
                    &call,
                    agent,
                    &redact,
                    step["turnRunning"].as_bool().unwrap(),
                )
                .unwrap_or(Value::Null))
        }
        "finishTurn" => memories
            .finish_turn(text(step, "turnId"), text(step, "status"))
            .map(|entries| {
                Value::Array(
                    entries
                        .into_iter()
                        .map(|(agent, changes)| json!([agent, to_json(&changes)]))
                        .collect(),
                )
            }),
        "create" => memories
            .create(agent, text(step, "text"))
            .map(|m| to_json(&m)),
        "update" => memories
            .update(agent, text(step, "memoryId"), text(step, "text"))
            .map(|m| to_json(&m)),
        "delete" => memories
            .delete(agent, text(step, "memoryId"))
            .map(|_| Value::Null),
        "clear" => memories.clear(agent).map(|_| Value::Null),
        "duplicate" => memories
            .duplicate(text(step, "source"), text(step, "target"))
            .map(|_| Value::Null),
        "userInclusion" => {
            let changes: Vec<SelectionChange> = decode(&step["changes"]);
            memories
                .set_inclusions(agent, &changes)
                .map(|s| to_json(&s))
        }
        "initializeSelection" => memories.initialize_selection(agent).map(|_| Value::Null),
        "read" => match text(step, "which") {
            "list" => memories.list(agent).map(|v| to_json(&v)),
            "listFor" => memories.list_for(agent).map(|v| to_json(&v)),
            "essentialFor" => memories.essential_for(agent).map(|v| to_json(&v)),
            "selectionState" => memories.selection_state(agent).map(|v| to_json(&v)),
            "limit" => Ok(json!(memories.limit())),
            "reviewBase" => memories.review_base(agent).map(|v| to_json(&v)),
            other => panic!("read {other}"),
        },
        "applyReview" => {
            let base = memories.review_base(agent)?;
            if step["clearBetween"].as_bool().unwrap() {
                memories.clear(agent)?;
            }
            let operations: Vec<ReviewOperation> = step["operations"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| ReviewOperation::from_json(o).unwrap())
                .collect();
            memories
                .apply_review(agent, &base, &operations, text(step, "turnId"))
                .map(|c| to_json(&c))
        }
        other => panic!("op {other}"),
    }
}

#[test]
fn agent_memories_match_ts() {
    let all = fixture();
    let mut steps = 0;
    let mut calls = 0;
    for scenario in all["scenarios"].as_array().unwrap() {
        let seed = &scenario["seed"];
        let log: Shared = Rc::new(RefCell::new(Log::default()));
        let mut memories = AgentMemories::new(Scripted(log.clone()), ScriptedHost(log.clone()));
        for (index, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
            let context = format!(
                "seed {seed} step {index} ({} {})",
                step["op"],
                step.get("tool").unwrap_or(&Value::Null)
            );
            {
                let mut log = log.borrow_mut();
                log.context = context.clone();
                log.entries = step["log"].as_array().unwrap().iter().cloned().collect();
                calls += log.entries.len();
            }
            let got = run_step(&mut memories, step);
            let left = log.borrow().entries.len();
            assert_eq!(
                left,
                0,
                "{context}: the Rust code stopped before these calls: {:?}",
                log.borrow().entries.front()
            );
            match (got, error_of(step)) {
                (Ok(got), None) => assert_eq!(got, step["ret"], "{context}: the result"),
                (Err(got), Some(want)) => assert_eq!(got, want, "{context}: the error"),
                (got, want) => panic!("{context}: Rust gave {got:?}, TypeScript {want:?}"),
            }
            steps += 1;
        }
    }
    assert!(steps >= 1500, "{steps}");
    assert!(calls >= 9000, "{calls}");
}
