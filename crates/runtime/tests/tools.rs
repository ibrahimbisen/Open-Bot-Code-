//! Replays `tests/fixtures/tools.json` (recorded by `tools/record-tools.ts` from the real TypeScript): the SQL rules, the
//! data tools, the sidebar tools and the local skill tools, with their zod argument errors. The tool handlers ran on
//! fakes that logged every call; here the same calls are answered from the recording.

use codebot_runtime::tools::data::{
    AgentTables, Check, Mode, check_agent_parameters, check_agent_sql, handle_data_tool,
    schema_change,
};
use codebot_runtime::tools::router::{Ctx, Handler, agent_tool_error_message};
use codebot_runtime::tools::sidebar::{AgentSidebar, handle_sidebar_tool};
use codebot_runtime::tools::skills::{LocalSkillTools, SkillEvent, SkillTools};
use codebot_runtime::tools::{ToolCall, ToolError, zod};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

fn fixture() -> Value {
    let path = format!("{}/tests/fixtures/tools.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}")))
        .expect("json")
}

fn check_json<T>(check: Check<T>, value: impl Fn(T) -> Value) -> Value {
    match check {
        Check::Ok(v) => json!({ "ok": true, "value": value(v) }),
        Check::Fail(message) => json!({ "ok": false, "message": message }),
    }
}

#[test]
fn sql_rules_match_ts() {
    let all = fixture();
    let cases = all["rules"].as_array().unwrap();
    assert!(cases.len() >= 1800);
    let mut refused = 0;
    for case in cases {
        let sql = case["sql"].as_str().unwrap();
        let read = check_json(check_agent_sql(sql, Mode::Read), Value::String);
        let write = check_json(check_agent_sql(sql, Mode::Write), Value::String);
        assert_eq!(read, case["read"], "read: {sql:?}");
        assert_eq!(write, case["write"], "write: {sql:?}");
        assert_eq!(
            json!(schema_change(sql)),
            case["change"],
            "schema change: {sql:?}"
        );
        let parameters = check_json(
            check_agent_parameters(case.get("params"), sql),
            Value::Array,
        );
        assert_eq!(
            parameters,
            case["parameters"],
            "parameters: {sql:?} {:?}",
            case.get("params")
        );
        refused += usize::from(read["ok"] == false);
    }
    assert!(
        refused > 300 && refused < cases.len() - 300,
        "the corpus must mix allowed and refused statements: {refused}"
    );
}

/// A thrown error of a tool as the recording describes it.
fn assert_error(context: &str, got: &ToolError, want: &Value) {
    if want["zod"] == true {
        let ToolError::Invalid(issues) = got else {
            panic!("{context}: expected a zod error, got {got:?}")
        };
        let issues_json: Vec<Value> = issues.iter().map(zod::Issue::to_json).collect();
        assert_eq!(
            Value::Array(issues_json),
            want["issues"],
            "{context}: issues"
        );
        assert_eq!(
            got.message(),
            want["message"].as_str().unwrap(),
            "{context}: message"
        );
        assert_eq!(
            agent_tool_error_message(got),
            want["agentMessage"].as_str().unwrap(),
            "{context}: agent message"
        );
    } else {
        assert!(
            !matches!(got, ToolError::Invalid(_)),
            "{context}: unexpected zod error {got:?}"
        );
        assert_eq!(
            got.message(),
            want["message"].as_str().unwrap(),
            "{context}"
        );
    }
}

fn check_outcome(context: &str, got: Result<Option<Value>, ToolError>, step: &Value) {
    match (got, step.get("threw")) {
        (Ok(got), None) => assert_eq!(got.unwrap_or(Value::Null), step["ret"], "{context}: result"),
        (Err(got), Some(want)) => assert_error(context, &got, want),
        (got, want) => panic!(
            "{context}: Rust {got:?}, TypeScript threw {want:?} / returned {:?}",
            step.get("ret")
        ),
    }
}

// ---- data tools ----

struct Tables {
    script: Value,
    calls: Rc<RefCell<Vec<Value>>>,
}

impl Tables {
    fn answer(&mut self, name: &str, args: Value) -> Result<Check<Value>, String> {
        self.calls
            .borrow_mut()
            .push(json!({ "m": name, "args": args }));
        let entry = &self.script[name];
        if entry == "throw" {
            return Err(format!("scripted {name} failure"));
        }
        Ok(if entry["ok"] == true {
            Check::Ok(entry["value"].clone())
        } else {
            Check::Fail(entry["message"].as_str().unwrap().to_string())
        })
    }
}

impl AgentTables for Tables {
    fn list(&mut self) -> Result<Check<Value>, String> {
        self.answer("list", json!([]))
    }
    fn query(&mut self, sql: &str, params: &[Value]) -> Result<Check<Value>, String> {
        self.answer("query", json!([sql, params]))
    }
    fn execute(
        &mut self,
        agent_id: &str,
        sql: &str,
        params: &[Value],
    ) -> Result<Check<Value>, String> {
        self.answer("execute", json!([agent_id, sql, params]))
    }
    fn remove(&mut self, agent_id: &str, name: &str) -> Result<Check<Value>, String> {
        self.answer("remove", json!([agent_id, name]))
    }
}

#[test]
fn data_tools_match_ts() {
    let all = fixture();
    let steps = all["data"].as_array().unwrap();
    let mut thrown = 0;
    for (index, step) in steps.iter().enumerate() {
        let tool = step["tool"].as_str().unwrap();
        let context = format!("data step {index} {tool} {}", step["args"]);
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut tables = Tables {
            script: step["script"].clone(),
            calls: calls.clone(),
        };
        let available = step["available"].as_bool().unwrap();
        let got = handle_data_tool(
            tool,
            Some(&step["args"]),
            "agent-1",
            available.then_some(&mut tables as &mut dyn AgentTables),
        );
        thrown += usize::from(got.is_err());
        assert_eq!(
            Value::Array(calls.borrow().clone()),
            step["calls"],
            "{context}: calls"
        );
        check_outcome(&context, got, step);
    }
    assert!(thrown > 100 && thrown < steps.len() - 100, "{thrown}");
}

// ---- sidebar tools ----

struct Sidebar {
    layout: Value,
    script: Value,
    calls: Rc<RefCell<Vec<Value>>>,
}

impl AgentSidebar for Sidebar {
    fn snapshot(&mut self) -> Value {
        self.calls.borrow_mut().push(json!({ "m": "getSnapshot" }));
        self.layout.clone()
    }
    fn mutate(&mut self, action: &Value, known_ids: &BTreeSet<String>) -> Result<Value, String> {
        self.calls.borrow_mut().push(json!({ "m": "mutate", "action": action, "known": known_ids.iter().collect::<Vec<_>>() }));
        match self.script.get("fail") {
            Some(message) => Err(message.as_str().unwrap().to_string()),
            None => Ok(self.script["ok"].clone()),
        }
    }
}

#[test]
fn sidebar_tools_match_ts() {
    let all = fixture();
    let steps = all["sidebar"].as_array().unwrap();
    let agents = || BTreeSet::from(["a1".to_string(), "a2".to_string()]);
    let channels = || BTreeSet::from(["ch1".to_string()]);
    let mut answered = 0;
    for (index, step) in steps.iter().enumerate() {
        let tool = step["tool"].as_str().unwrap();
        let context = format!("sidebar step {index} {tool} {}", step["args"]);
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut sidebar = Sidebar {
            layout: step["layout"].clone(),
            script: step["mutateScript"].clone(),
            calls: calls.clone(),
        };
        let has = step["hasSidebar"].as_bool().unwrap();
        let got = handle_sidebar_tool(
            tool,
            &step["args"],
            has.then_some(&mut sidebar as &mut dyn AgentSidebar),
            &agents,
            &channels,
        );
        answered += usize::from(matches!(got, Ok(Some(_))));
        assert_eq!(
            Value::Array(calls.borrow().clone()),
            step["calls"],
            "{context}: calls"
        );
        check_outcome(&context, got, step);
    }
    assert!(answered > 150, "{answered}");
}

// ---- skill tools ----

struct Skills {
    script: Value,
    calls: Rc<RefCell<Vec<Value>>>,
    events: Rc<RefCell<Vec<Value>>>,
}

impl Skills {
    fn answer(&mut self, name: &str, args: Value, value: Value) -> Result<Value, String> {
        self.calls
            .borrow_mut()
            .push(json!({ "m": name, "args": args }));
        match self.script["fail"].as_str() {
            Some(message) => Err(message.to_string()),
            None => Ok(value),
        }
    }
}

impl LocalSkillTools for Skills {
    fn create(&mut self, input: &Value) -> Result<Value, String> {
        self.answer("create", input.clone(), self.script["detail"].clone())
    }
    fn revise(&mut self, input: &Value) -> Result<Value, String> {
        self.answer("revise", input.clone(), self.script["detail"].clone())
    }
    fn list(&mut self) -> Result<(Vec<Value>, Vec<Value>), String> {
        self.answer("list", json!([]), Value::Null)?;
        Ok((
            self.script["listed"].as_array().unwrap().clone(),
            self.script["unreadable"].as_array().unwrap().clone(),
        ))
    }
    fn get(&mut self, input: &Value) -> Result<Value, String> {
        self.answer("get", input.clone(), self.script["detail"].clone())
    }
    fn install(&mut self, input: &Value) -> Result<Value, String> {
        self.answer(
            "install",
            input.clone(),
            self.script["installedSkill"].clone(),
        )
    }
    fn list_installed(&mut self, agent_id: &str) -> Result<Vec<Value>, String> {
        self.answer("listInstalled", json!(agent_id), Value::Null)?;
        Ok(self.script["installed"].as_array().unwrap().clone())
    }
    fn set_enabled(&mut self, input: &Value) -> Result<Value, String> {
        self.answer(
            "setEnabled",
            input.clone(),
            self.script["installedSkill"].clone(),
        )
    }
    fn uninstall(&mut self, agent_id: &str, skill_id: &str) -> Result<(), String> {
        self.answer(
            "uninstall",
            json!({ "agentId": agent_id, "skillId": skill_id }),
            Value::Null,
        )
        .map(|_| ())
    }
    fn target_agent(&mut self, requested: Option<&str>, _sender: &str) -> Result<String, String> {
        self.calls
            .borrow_mut()
            .push(json!({ "m": "targetAgent", "args": [requested] }));
        if self.script["failTarget"] == true || requested == Some("ghost") {
            return Err("Unknown agent.".into());
        }
        Ok(requested.unwrap_or("agent-1").to_string())
    }
    fn changed(
        &mut self,
        _sender: &str,
        _call: &ToolCall,
        event: &SkillEvent,
    ) -> Result<(), String> {
        self.events.borrow_mut().push(json!({ "action": event.action, "skillId": event.skill_id, "revision": event.revision, "skillName": event.skill_name }));
        if self.script["failEvent"] == true {
            Err("secret-3 could not be saved".into())
        } else {
            Ok(())
        }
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

#[test]
fn skill_tools_match_ts() {
    let all = fixture();
    let steps = all["skills"].as_array().unwrap();
    let mut failures = 0;
    let mut events = 0;
    for (index, step) in steps.iter().enumerate() {
        let tool = step["tool"].as_str().unwrap();
        let context = format!("skill step {index} {tool} {}", step["args"]);
        let calls = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let skills = Skills {
            script: step["script"].clone(),
            calls: calls.clone(),
            events: seen.clone(),
        };
        let available = step["script"]["available"].as_bool().unwrap();
        let mut handler = SkillTools {
            api: available.then_some(skills),
        };
        let call = ToolCall::new("thread-1", "turn-1", "call-1", tool, step["args"].clone());
        let identity = |text: &str| text.to_string();
        let ctx = Ctx {
            sender_agent_id: "agent-1",
            redact: &identity,
            redact_for_agent: &identity,
            redact_text: &redact,
        };
        let got = handler.handle(&call, &ctx).unwrap().unwrap();
        assert_eq!(
            Value::Array(calls.borrow().clone()),
            step["calls"],
            "{context}: calls"
        );
        assert_eq!(
            Value::Array(seen.borrow().clone()),
            step["events"],
            "{context}: events"
        );
        assert_eq!(got, step["answer"], "{context}: answer");
        failures += usize::from(got["success"] == false);
        events += seen.borrow().len();
    }
    assert!(failures > 100 && failures < steps.len() - 100, "{failures}");
    assert!(events > 20, "{events}");
}
