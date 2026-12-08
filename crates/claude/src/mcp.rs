//! In-process MCP server routed over the control channel (`mcp_message`), the same route the Node SDK
//! uses for `createSdkMcpServer`. Only initialize, tools/list, tools/call and notifications are served.
use async_trait::async_trait;
use serde_json::{Value, json};
use std::sync::Arc;

pub const MCP_PROTOCOL_VERSION: &str = "2025-11-25";

#[derive(Clone, Debug)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[async_trait]
pub trait ToolHandler: Send + Sync {
    /// Returns an MCP CallToolResult (`{"content":[...], "isError"?: bool}`).
    async fn call(&self, tool: &str, arguments: Value) -> Result<Value, String>;
}

#[derive(Clone)]
pub struct SdkMcpServer {
    pub name: String,
    pub version: String,
    pub tools: Vec<ToolDef>,
    pub handler: Arc<dyn ToolHandler>,
}

impl SdkMcpServer {
    pub fn initialize_result(&self) -> Value {
        json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {"tools": {"listChanged": true}},
            "serverInfo": {"name": self.name, "version": self.version},
        })
    }

    pub fn tools_list_result(&self) -> Value {
        let tools: Vec<Value> = self
            .tools
            .iter()
            .map(|t| {
                json!({"name": t.name, "description": t.description, "inputSchema": t.input_schema,
                       "execution": {"taskSupport": "forbidden"}})
            })
            .collect();
        json!({ "tools": tools })
    }

    /// Entry of `sdkMcpServerManifests` in the initialize request (saves two round trips).
    pub fn manifest(&self) -> Value {
        json!({"initializeResult": self.initialize_result(), "toolsListResult": self.tools_list_result()})
    }

    /// Handles one JSON-RPC message; returns the `mcp_response` payload.
    pub async fn handle(&self, message: &Value) -> Value {
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let reply = |result: Result<Value, (i64, String)>| match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id.clone().unwrap_or(json!(0)), "result": r}),
            Err((code, msg)) => {
                json!({"jsonrpc": "2.0", "id": id.clone().unwrap_or(json!(0)), "error": {"code": code, "message": msg}})
            }
        };
        match method {
            "initialize" => reply(Ok(self.initialize_result())),
            "tools/list" => reply(Ok(self.tools_list_result())),
            "tools/call" => {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                let name = params.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                if !self.tools.iter().any(|t| t.name == name) {
                    return reply(Err((-32602, format!("unknown tool {name}"))));
                }
                match self.handler.call(&name, args).await {
                    Ok(v) => reply(Ok(v)),
                    Err(e) => reply(Ok(json!({"content": [{"type": "text", "text": e}], "isError": true}))),
                }
            }
            m if m.starts_with("notifications/") => json!({"jsonrpc": "2.0", "result": {}, "id": 0}),
            "ping" => reply(Ok(json!({}))),
            other => reply(Err((-32601, format!("method not found: {other}")))),
        }
    }
}

impl std::fmt::Debug for SdkMcpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SdkMcpServer").field("name", &self.name).field("tools", &self.tools).finish()
    }
}
