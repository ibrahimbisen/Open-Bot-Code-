//! `CodeBotToolRouter.handle(client, request)`: the server requests of a provider (approvals, user input, dynamic tool
//! calls, MCP elicitations, the current time). Anything that escapes reaches `reportFailure`: a JSON-RPC error
//! (`-32603`, `String(error)`) while the client runs, and the `server_request_failed` error event.
use super::call;
use super::client::ToolClient;
use super::env::{Res, ToolEnv};
use super::request::ToolRequest;
use super::state::RouterState;
use codebot_runtime::tools::ToolError;
use serde_json::json;

/// One call of the router: its services, its state and the client of the request.
pub struct Cx<'a> {
    pub env: &'a dyn ToolEnv,
    pub state: &'a RouterState,
    pub client: &'a dyn ToolClient,
}

/// `handle(client, request)`. The abort listener (`attention.cancelRequest`) is the caller's ([`super::on_request`]).
pub async fn handle(cx: &Cx<'_>, request: &ToolRequest) {
    if request.aborted() {
        return;
    }
    if let Err(error) = run(cx, request).await {
        report_failure(cx, request, &error);
    }
}

async fn run(cx: &Cx<'_>, request: &ToolRequest) -> Res<()> {
    let env = cx.env;
    match request.method.as_str() {
        "item/commandExecution/requestApproval" => env.surface_approval(cx.client, request, "command"),
        "item/fileChange/requestApproval" => env.surface_approval(cx.client, request, "file-change"),
        "item/permissions/requestApproval" => env.surface_approval(cx.client, request, "permissions"),
        "applyPatchApproval" | "execCommandApproval" => env.surface_legacy_approval(cx.client, request),
        "item/tool/call" => call::tool_call(cx, request).await,
        "item/tool/requestUserInput" => env.surface_prompt(cx.client, request),
        "mcpServer/elicitation/request" => env.surface_mcp_elicitation(cx.client, request),
        "currentTime/read" => {
            let seconds = (env.now_ms() / 1_000.0).floor();
            cx.client.respond(&request.id, json!({ "currentTimeAt": seconds as i64 }));
            Ok(())
        }
        method => cx
            .client
            .respond_error(&request.id, -32601, &format!("CodeBot does not implement server request {method}."))
            .map_err(ToolError::Failed),
    }
}

/// `reportFailure(error)`.
pub fn report_failure(cx: &Cx<'_>, request: &ToolRequest, error: &ToolError) {
    if cx.client.running() {
        let _ = cx.client.respond_error(&request.id, -32603, &error.display_text());
    }
    cx.env.emit_error("server_request_failed", error, None);
}
