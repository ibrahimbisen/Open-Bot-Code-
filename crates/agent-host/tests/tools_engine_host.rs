//! The Rust tools engine on a real host: a provider's `item/tool/call` goes through the router of the host
//! (`tools::on_request`), `runtime:tools.call` of the in-process engines, and back through the host's `tools` ports.
//! The answers are those of the TypeScript `CodeBotToolRouter` with `RustToolRoute` for the same state (the sidebar
//! tools' texts and layout are `sidebar-tools.ts` and `sidebar-layout-store.ts`).
use codebot_agent_host::conversation::ThreadIdentity;
use codebot_agent_host::ports::SharedClient;
use codebot_agent_host::{AgentHost, AgentHostConfig, tools};
use codebot_app_services::AppServices;
use codebot_db::endpoints::MainDb;
use codebot_runtime::agent_client::{
    AgentClient, Capabilities, ClientError, ClientEvent, RequestId, RpcError, ServerRequest,
};
use codebot_runtime::conversation_runtime::AgentThreadInfo;
use codebot_runtime::host_ports::HostCall;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Replies {
    answers: Vec<(RequestId, Value)>,
    errors: Vec<(RequestId, String)>,
}

struct FakeClient {
    capabilities: Capabilities,
    replies: Arc<Mutex<Replies>>,
}

impl AgentClient for FakeClient {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn running(&self) -> bool {
        true
    }
    fn start(&mut self) {}
    fn stop(&mut self) -> Result<(), ClientError> {
        Ok(())
    }
    fn request(&mut self, _method: &str, _params: Value, _timeout_ms: Option<u64>) -> Result<Value, ClientError> {
        Ok(Value::Null)
    }
    fn notify(&mut self, _method: &str, _params: Option<Value>) {}
    fn respond(&mut self, id: &RequestId, result: Value) {
        self.replies.lock().unwrap().answers.push((id.clone(), result));
    }
    fn respond_error(&mut self, id: &RequestId, error: RpcError) {
        self.replies.lock().unwrap().errors.push((id.clone(), error.message));
    }
    fn next_event(&mut self) -> Option<ClientEvent> {
        None
    }
}

/// a1 owns pub-t1.
struct Identity;

impl ThreadIdentity for Identity {
    fn agent_thread(&self, agent_id: &str) -> Option<AgentThreadInfo> {
        (agent_id == "a1").then(|| AgentThreadInfo {
            thread_id: Some("pub-t1".into()),
            updated_at: "2025-12-06T00:00:00.000Z".into(),
        })
    }
    fn owns_thread(&self, thread_id: &str) -> bool {
        thread_id == "pub-t1"
    }
    fn ensure_thread_id_now(&self, agent_id: &str) -> Result<String, String> {
        self.agent_thread(agent_id).and_then(|info| info.thread_id).ok_or_else(|| "unknown agent".into())
    }
    fn restore_thread_identity(&self, _agent_id: &str, _thread_id: Option<&str>, _updated_at: &str) -> Result<(), String> {
        Ok(())
    }
}

struct World {
    host: Arc<AgentHost>,
    client: SharedClient,
    replies: Arc<Mutex<Replies>>,
    _folder: tempfile::TempDir,
}

fn world() -> World {
    let folder = tempfile::tempdir().unwrap();
    let host = AgentHost::new(AgentHostConfig {
        user_data: folder.path().to_path_buf(),
        home: folder.path().to_path_buf(),
        app_version: "0.0.0".into(),
        db: Arc::new(MainDb::new(None)),
        services: AppServices::not_ready(),
    });
    host.conversation().set_identity(Arc::new(Identity));
    host.conversation().with(&host, |runtime| runtime.registry.bind_thread("t1", "a1", Some("pub-t1"))).unwrap();
    let replies: Arc<Mutex<Replies>> = Arc::default();
    let capabilities = Capabilities { provider: "codex".into(), ..Capabilities::default() };
    let client: SharedClient =
        Arc::new(Mutex::new(Box::new(FakeClient { capabilities, replies: replies.clone() })));
    World { host, client, replies, _folder: folder }
}

/// One `item/tool/call` of a1's thread t1, and its answer (or the JSON-RPC error text).
async fn call(world: &World, id: i64, tool: &str, arguments: Value) -> Result<Value, String> {
    let request = ServerRequest {
        method: "item/tool/call".into(),
        id: RequestId::Num(id),
        params: json!({
            "threadId": "t1",
            "turnId": "turn-1",
            "callId": format!("call-{id}"),
            "namespace": "codebot",
            "tool": tool,
            "arguments": arguments,
        }),
        detach_after_ms: None,
        subagent: false,
        answer_before_ms: None,
    };
    tools::on_request(&world.host, &world.client, request);
    for _ in 0..1_000 {
        {
            let replies = world.replies.lock().unwrap();
            if let Some((_, answer)) = replies.answers.iter().find(|(reply, _)| *reply == RequestId::Num(id)) {
                return Ok(answer.clone());
            }
            if let Some((_, error)) = replies.errors.iter().find(|(reply, _)| *reply == RequestId::Num(id)) {
                return Err(error.clone());
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no answer to the {tool} call");
}

fn text(answer: &Value) -> String {
    answer["contentItems"][0]["text"].as_str().unwrap_or_default().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sidebar_tools_run_in_the_engine_against_the_hosts_layout() {
    let world = world();
    let listed = call(&world, 1, "list_sections", json!({})).await.unwrap();
    assert_eq!(listed["success"], json!(true), "{listed}");
    let layout: Value = serde_json::from_str(&text(&listed)).unwrap();
    assert_eq!(layout["sections"], json!([]), "a new layout has no section: {layout}");

    let created = call(&world, 2, "create_section", json!({ "name": "  Work  " })).await.unwrap();
    assert_eq!(created["success"], json!(true), "{created}");
    let layout: Value = serde_json::from_str(&text(&created)).unwrap();
    let sections = layout["sections"].as_array().unwrap();
    assert_eq!(sections.len(), 1, "{layout}");
    assert_eq!(sections[0]["name"], json!("Work"), "the name is trimmed: {layout}");
    let stored = codebot_agent_host::admin::with_layout(&world.host, |store| Ok(store.snapshot())).unwrap();
    assert_eq!(stored, layout, "the tool's answer is the stored layout");
    assert_eq!(layout["revision"], json!(1), "one change: {layout}");
    // (`sidebar-layout-changed` goes to the window only, `forwardAgentEvent`: this host has no window.)

    let unknown = call(&world, 3, "assign_agent_section", json!({ "agentId": "nobody", "sectionId": null })).await.unwrap();
    assert_eq!(unknown["success"], json!(false), "{unknown}");
    assert_eq!(
        text(&unknown),
        json!({ "error": "Unknown agent or channel. Use an id from codebot.list_agents or codebot.list_channels." })
            .to_string()
    );

    // A schema failure of a sidebar tool is worded for the model (a correctable tool).
    let invalid = call(&world, 4, "create_section", json!({ "name": "" })).await.unwrap();
    assert_eq!(invalid["success"], json!(false), "{invalid}");

    let stats = world.host.engine_call("runtime:tools.stats", json!({})).await.unwrap();
    assert_eq!(stats["calls"], json!(4), "{stats}");
    assert_eq!(stats["portFailures"], json!(0), "{stats}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_tools_ports_answer_from_the_host() {
    let world = world();
    let host = &world.host;
    let port = |name: &str, args: Vec<Value>| host.ports().handle(&HostCall::new("tools", None, name, args));
    assert_eq!(port("ids.channels", vec![]), Ok(json!([])));
    assert_eq!(port("conversation.agentForThread", vec![json!("t1")]), Ok(json!("a1")));
    assert_eq!(port("conversation.agentForThread", vec![json!("t9")]), Ok(Value::Null));
    // No delivery of the turn came from a team member.
    assert_eq!(port("velm.fromRemoteMember", vec![json!("a1"), json!("turn-1")]), Ok(json!(false)));
    // A host without a configured team has no members who could see the agent.
    assert_eq!(port("velm.visibleToMembers", vec![json!("a1")]), Ok(json!(false)));
    // The host has no channel and no external chat for the thread.
    assert_eq!(port("velm.externalOrChannel", vec![json!("a1"), json!("t1")]), Ok(json!(false)));
    let snapshot = port("sidebar.getSnapshot", vec![]).unwrap();
    assert_eq!(snapshot["sections"], json!([]), "{snapshot}");
    let redacted = port("hooks.redactMcpForAgent", vec![json!("plain words")]).unwrap();
    assert_eq!(redacted, json!("plain words"));
}
