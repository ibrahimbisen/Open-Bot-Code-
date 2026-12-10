//! The tools of the Rust tools engine (`runtime:tools.*`, [`codebot_runtime::host_ports::tools`]): the Velm, sidebar
//! and data tools. `#rustTool(route, client, toolRequest)` and `RustToolRoute` of the TS, and the ports of scope
//! `tools` that the engine calls back.
use super::dispatch::Cx;
use super::env::Res;
use super::request::ToolRequest;
use crate::host::AgentHost;
use crate::ports::PortResult;
use codebot_runtime::tools::ToolError;
use serde_json::{Value, json};
use std::sync::Arc;

/// The scope of the engine's ports.
pub const SCOPE: &str = "tools";

/// A reply of `runtime:tools.call`.
#[derive(Debug, Clone, PartialEq)]
pub enum RustOutcome {
    /// `typescript`: the engine does not answer the tool.
    NotHandled,
    /// The provider stopped waiting: no answer.
    Cancelled,
    /// A failure that escapes: the JSON-RPC error text (`String(error)`).
    Error(String),
    /// The answer, after the tool failures to remember (`{ threadId, tool, answer }`).
    Answer { answer: Value, remembered: Vec<Value> },
}

impl RustOutcome {
    /// The reply of `runtime:tools.call`.
    pub fn from_reply(reply: &Value) -> RustOutcome {
        match reply.get("outcome").and_then(Value::as_str) {
            Some("answer") => RustOutcome::Answer {
                answer: reply.get("answer").cloned().unwrap_or(Value::Null),
                remembered: reply.get("remembered").and_then(Value::as_array).cloned().unwrap_or_default(),
            },
            Some("cancelled") => RustOutcome::Cancelled,
            Some("error") => {
                RustOutcome::Error(reply.get("message").and_then(Value::as_str).unwrap_or_default().to_string())
            }
            _ => RustOutcome::NotHandled,
        }
    }
}

/// `rustTools?.owns(tool) && (yield* this.#rustTool(rustTools, client, toolRequest))`.
pub async fn rust_tool(cx: &Cx<'_>, request: &ToolRequest, tool: &str) -> Res<bool> {
    if !cx.env.rust_tool_owns(tool).await? {
        return Ok(false);
    }
    match cx.env.rust_tool_call(&request.params, &request.signal).await? {
        RustOutcome::NotHandled => Ok(false),
        RustOutcome::Cancelled => Ok(true),
        // `Effect.die(new RustToolError(message))`: its `String(error)` is the message.
        RustOutcome::Error(message) => Err(ToolError::Other(message)),
        RustOutcome::Answer { answer, remembered } => {
            for failure in &remembered {
                let text = |key: &str| failure.get(key).and_then(Value::as_str).unwrap_or_default();
                let answer = failure.get("answer").unwrap_or(&Value::Null);
                cx.state.failures.remember(text("threadId"), text("tool"), answer, cx.env.now_ms());
            }
            cx.client.respond(&request.id, answer);
            Ok(true)
        }
    }
}

/// `{ ok: false, message }`: a failed table operation (`String(error)`).
fn table_failure(message: &str) -> PortResult {
    Ok(json!({ "ok": false, "message": format!("Error: {message}") }))
}

/// Registers the ports of scope `tools`. The MCP gateway's redaction for agents, the Velm guard, the sidebar layout, the
/// channel ids and the shared tables are not parts of the Rust host yet: their ports fail as a not-ready app.
pub fn register_ports(host: &Arc<AgentHost>) {
    let ports = host.ports();
    let weak = Arc::downgrade(host);
    let with_host = move || weak.upgrade().ok_or_else(|| crate::texts::text("error.app.notReady"));
    {
        let with_host = with_host.clone();
        ports.answer(SCOPE, "conversation.agentForThread", move |request| {
            let host = with_host()?;
            let thread = request.str_arg(0)?.to_string();
            let agent = host.conversation().with(&host, |runtime| runtime.registry.agent_for_thread(&thread).map(str::to_string))?;
            Ok(agent.map_or(Value::Null, Value::String))
        });
    }
    {
        let with_host = with_host.clone();
        ports.answer(SCOPE, "hooks.redactMcp", move |request| Ok(json!(with_host()?.redact_mcp(request.str_arg(0)?))));
    }
    {
        let with_host = with_host.clone();
        ports.answer(SCOPE, "logging.redactText", move |request| {
            Ok(json!(with_host()?.parts().redact_text(request.str_arg(0)?)))
        });
    }
    {
        let with_host = with_host.clone();
        ports.answer(SCOPE, "ids.agents", move |_| {
            let host = with_host()?;
            let store = host.store().map_err(|error| error.message)?;
            let ids: Vec<Value> = store.list().into_iter().filter_map(|agent| agent.get("id").cloned()).collect();
            Ok(Value::Array(ids))
        });
    }
    for name in ["hooks.redactMcpForAgent", "velm.fromRemoteMember", "velm.visibleToMembers", "velm.externalOrChannel", "sidebar.getSnapshot", "sidebar.mutate", "ids.channels"] {
        let part = name.to_string();
        ports.answer(SCOPE, name, move |_| Err(super::env::not_ready(&part).message()));
    }
    for name in ["tables.list", "tables.query", "tables.execute", "tables.remove"] {
        let part = name.to_string();
        ports.answer(SCOPE, name, move |_| table_failure(&super::env::not_ready(&part).message()));
    }
}
