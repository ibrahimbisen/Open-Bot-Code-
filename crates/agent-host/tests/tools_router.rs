//! Replays `tests/fixtures/tools-router.json` (recorded from the TypeScript `CodeBotToolRouter.handle` by
//! `tools/record-tools.ts`) against the Rust router: the same fakes, built from each scenario's state, must give the
//! same responses and the same side effects.
use codebot_agent_host::tools::client::ToolClient;
use codebot_agent_host::tools::dispatch::{self, Cx};
use codebot_agent_host::tools::env::{Fut, Res, ToolEnv, ready};
use codebot_agent_host::tools::request::{ToolRequest, id_json};
use codebot_agent_host::tools::state::RouterState;
use codebot_runtime::agent_client::{RequestId, ServerRequest};
use codebot_runtime::tool_catalog::Gate;
use codebot_runtime::tools::ToolError;
use serde_json::{Value, json};
use std::cell::RefCell;
use tokio_util::sync::CancellationToken;

const NOW_MS: f64 = 1_780_315_200_250.0;
const FEATURES: [&str; 6] = ["routines", "channels", "marketplace", "chatApps", "computerUse", "remoteDesktop"];

struct FakeEnv {
    state: Value,
    uuid: String,
    effects: RefCell<Vec<Value>>,
}

impl FakeEnv {
    fn log(&self, entry: Value) {
        self.effects.borrow_mut().push(entry);
    }

    fn map_get(&self, key: &str, name: &str) -> Option<&Value> {
        self.state.get(key).and_then(|map| map.get(name)).filter(|value| !value.is_null())
    }

    fn surface(&self, name: &str, args: Vec<Value>) -> Res<()> {
        if let Some(message) = self.state.get("surfaceThrows").and_then(Value::as_str) {
            return Err(ToolError::failed(message));
        }
        let mut entry = vec![json!(name)];
        entry.extend(args);
        self.log(Value::Array(entry));
        Ok(())
    }

    fn agents(&self) -> Vec<Value> {
        self.state.get("agents").and_then(Value::as_array).cloned().unwrap_or_default()
    }

    fn mcp(&self) -> Option<Vec<Value>> {
        self.state.get("mcpServers").and_then(Value::as_array).cloned()
    }
}

impl ToolEnv for FakeEnv {
    fn now_ms(&self) -> f64 {
        NOW_MS
    }
    fn random_uuid(&self) -> String {
        self.uuid.clone()
    }
    fn gate(&self) -> Gate {
        let off: Vec<&str> = self
            .state
            .get("featuresOff")
            .and_then(Value::as_array)
            .map(|off| off.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        Gate {
            features: FEATURES.iter().map(|feature| ((*feature).to_string(), !off.contains(feature))).collect(),
            browser: self.state.get("browser") != Some(&json!(false)),
        }
    }
    fn emit_error(&self, code: &str, error: &ToolError, _agent_id: Option<&str>) {
        self.log(json!(["emitError", code, error.message()]));
    }
    fn redact_text(&self, text: &str) -> String {
        text.to_string()
    }
    fn redact_mcp(&self, text: &str) -> String {
        regex::Regex::new(r"mcp-secret-\d+").expect("pattern").replace_all(text, "[mcp]").into_owned()
    }
    fn agent_for_thread(&self, thread_id: &str) -> Res<Option<String>> {
        Ok(self.map_get("threads", thread_id).and_then(Value::as_str).map(str::to_string))
    }
    fn public_thread_id(&self, _agent_id: &str, thread_id: &str) -> Res<String> {
        Ok(self.map_get("public", thread_id).and_then(Value::as_str).unwrap_or(thread_id).to_string())
    }
    fn history_scope(&self, thread_id: &str, _client: &dyn ToolClient) -> Res<Option<(String, String)>> {
        Ok(self.map_get("scopes", thread_id).map(|scope| {
            (scope[0].as_str().unwrap_or_default().to_string(), scope[1].as_str().unwrap_or_default().to_string())
        }))
    }
    fn codex_subagent_parent(&self, child_thread_id: &str) -> Res<Option<Value>> {
        Ok(self.map_get("subagentParents", child_thread_id).cloned())
    }
    fn store_list(&self) -> Res<Vec<Value>> {
        Ok(self.agents())
    }
    fn agent_defaults(&self) -> Res<Value> {
        Ok(self.state.get("defaults").cloned().unwrap_or(json!({ "quickAcknowledgement": false, "planStartAfterMs": null })))
    }
    fn list_agents(&self) -> Res<Vec<Value>> {
        Ok(self.agents())
    }
    fn channel_for_thread(&self, thread_id: &str) -> Res<Option<String>> {
        Ok(self.map_get("channels", thread_id).and_then(Value::as_str).map(str::to_string))
    }
    fn link_for_thread(&self, thread_id: &str) -> Res<Option<Value>> {
        let links = self.state.get("links").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(links.contains(&json!(thread_id)).then(|| json!({ "linkId": "link-1", "threadId": thread_id })))
    }
    fn task_for_thread(&self, thread_id: &str) -> Res<Option<String>> {
        Ok(self.map_get("tasks", thread_id).and_then(Value::as_str).map(str::to_string))
    }
    fn task_has(&self, agent_id: &str, task_id: &str) -> Res<bool> {
        Ok(self.map_get("agentTasks", agent_id).and_then(Value::as_array).is_some_and(|tasks| tasks.contains(&json!(task_id))))
    }
    fn task_require(&self, _agent_id: &str, task_id: &str) -> Res<Value> {
        Ok(json!({ "id": task_id, "threadId": format!("task-thread-{task_id}") }))
    }
    fn mcp_servers_list(&self) -> Res<Option<Vec<Value>>> {
        Ok(self.mcp())
    }
    fn mcp_servers_for_agent(&self, agent_id: &str) -> Res<Option<Vec<Value>>> {
        Ok(self.mcp().map(|configs| {
            configs
                .into_iter()
                .filter(|config| match config.get("agents").and_then(Value::as_array) {
                    Some(agents) => agents.contains(&json!(agent_id)),
                    None => true,
                })
                .collect()
        }))
    }
    fn search_sign_ins<'a>(&'a self, _agent_id: &'a str, _params: &'a Value) -> Fut<'a, Vec<Value>> {
        ready(Ok(Vec::new()))
    }
    fn user_mcp_tool<'a>(&'a self, _: &'a dyn ToolClient, _: &'a ToolRequest, _: &'a Value) -> Fut<'a, Option<Value>> {
        ready(Ok(None))
    }
    fn surface_approval(&self, _client: &dyn ToolClient, request: &ToolRequest, kind: &str) -> Res<()> {
        self.surface("surfaceApproval", vec![json!(kind), request.to_json()])
    }
    fn surface_legacy_approval(&self, _client: &dyn ToolClient, request: &ToolRequest) -> Res<()> {
        self.surface("surfaceLegacyApproval", vec![request.to_json()])
    }
    fn surface_prompt(&self, _client: &dyn ToolClient, request: &ToolRequest) -> Res<()> {
        self.surface("surfacePrompt", vec![request.to_json()])
    }
    fn surface_mcp_elicitation(&self, _client: &dyn ToolClient, request: &ToolRequest) -> Res<()> {
        self.surface("surfaceMcpElicitation", vec![request.to_json()])
    }
    fn surface_dynamic_prompt(&self, _client: &dyn ToolClient, request: &ToolRequest) -> Res<()> {
        self.surface("surfaceDynamicPrompt", vec![request.to_json()])
    }
    fn surface_ui_block(&self, _: &dyn ToolClient, request: &ToolRequest, block: &Value, auto: Option<&Value>) -> Res<()> {
        self.surface("surfaceUiBlock", vec![request.to_json(), block.clone(), auto.cloned().unwrap_or(Value::Null)])
    }
}

struct FakeClient {
    state: Value,
    responses: RefCell<Vec<Value>>,
}

impl ToolClient for FakeClient {
    fn provider(&self) -> String {
        self.state.get("provider").and_then(Value::as_str).unwrap_or("codex").to_string()
    }
    fn running(&self) -> bool {
        self.state.get("running") != Some(&json!(false))
    }
    fn respond(&self, id: &RequestId, result: Value) {
        self.responses.borrow_mut().push(json!({ "id": id_json(id), "result": result }));
    }
    fn respond_error(&self, id: &RequestId, code: i64, message: &str) -> Result<(), String> {
        self.responses.borrow_mut().push(json!({ "id": id_json(id), "error": { "code": code, "message": message } }));
        Ok(())
    }
    fn deferred_mcp_tools(&self, _thread_id: &str) -> bool {
        self.state.get("deferredMcpTools") == Some(&json!(true))
    }
}

fn request_id(value: &Value, index: usize) -> RequestId {
    match value {
        Value::String(text) => RequestId::Str(text.clone()),
        Value::Number(number) => RequestId::Num(number.as_i64().unwrap_or_default()),
        _ => RequestId::Num(index as i64 + 1),
    }
}

#[test]
fn the_router_answers_as_the_typescript_router() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/tools-router.json")).expect("fixture");
    let uuid = fixture["uuid"].as_str().expect("uuid").to_string();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    let mut failures = Vec::new();
    let scenarios = fixture["scenarios"].as_array().expect("scenarios");
    for scenario in scenarios {
        let state = scenario["state"].clone();
        let env = FakeEnv { state: state.clone(), uuid: uuid.clone(), effects: RefCell::default() };
        let client = FakeClient { state: state.clone(), responses: RefCell::default() };
        let router = RouterState::default();
        let cx = Cx { env: &env, state: &router, client: &client };
        for (index, next) in scenario["requests"].as_array().expect("requests").iter().enumerate() {
            let signal = CancellationToken::new();
            if state.get("aborted") == Some(&json!(true)) {
                signal.cancel();
            }
            let request = ToolRequest::new(
                ServerRequest {
                    method: next["method"].as_str().unwrap_or_default().to_string(),
                    id: request_id(next.get("id").unwrap_or(&Value::Null), index),
                    params: next.get("params").cloned().unwrap_or(Value::Null),
                    detach_after_ms: None,
                    subagent: false,
                    answer_before_ms: None,
                },
                signal,
            );
            runtime.block_on(dispatch::handle(&cx, &request));
        }
        let responses = Value::Array(client.responses.take());
        let effects = Value::Array(env.effects.take());
        if responses != scenario["responses"] || effects != scenario["effects"] {
            failures.push(format!(
                "{}\n  responses: {responses}\n  expected:  {}\n  effects:   {effects}\n  expected:  {}",
                scenario["name"], scenario["responses"], scenario["effects"]
            ));
        }
    }
    assert!(failures.is_empty(), "{} of {} scenarios differ:\n{}", failures.len(), scenarios.len(), failures.join("\n"));
}
