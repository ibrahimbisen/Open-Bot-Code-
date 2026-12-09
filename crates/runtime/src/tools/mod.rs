//! The CodeBot tool router (plan S6, group 8), ported tool by tool from `agent/codebot-tool-router.ts` and the
//! `*-tools.ts` files. Library only: nothing in the app calls it until the turn lifecycle moves to Rust.
//!
//! How it fits: the provider sends a dynamic tool call (`item/tool/call`). [`Router::call`] runs the registered
//! handlers in the order of the TypeScript chain; the first handler that knows the tool answers. A tool that no
//! handler knows gives `None`, so the caller (TypeScript today) keeps its own path for the tools that are not ported
//! yet. Every handler is written against ports (traits), so the stores can be the Rust ones (`codebot-db`) or test fakes.

pub mod data;
pub mod memory;
pub mod net;
pub mod router;
pub mod sidebar;
pub mod skills;
pub mod zod;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub use router::{Handler, Router};

/// `DynamicToolCallParams`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolCall {
    pub thread_id: String,
    pub turn_id: String,
    pub call_id: String,
    pub owner_agent_id: Option<String>,
    pub namespace: Option<String>,
    pub tool: String,
    /// `None` is a missing value (`undefined`).
    pub arguments: Option<Value>,
}

impl ToolCall {
    pub fn new(
        thread_id: &str,
        turn_id: &str,
        call_id: &str,
        tool: &str,
        arguments: Value,
    ) -> Self {
        Self {
            thread_id: thread_id.into(),
            turn_id: turn_id.into(),
            call_id: call_id.into(),
            owner_agent_id: None,
            namespace: Some("codebot".into()),
            tool: tool.into(),
            arguments: Some(arguments),
        }
    }

    /// Read the params of an `item/tool/call` request.
    pub fn from_json(params: &Value) -> Option<Self> {
        let text = |key: &str| params.get(key).and_then(Value::as_str).map(str::to_string);
        Some(Self {
            thread_id: text("threadId")?,
            turn_id: text("turnId")?,
            call_id: text("callId")?,
            owner_agent_id: text("ownerAgentId"),
            namespace: text("namespace"),
            tool: text("tool")?,
            arguments: params.get("arguments").cloned(),
        })
    }

    /// The arguments as `unknown`: `Null` stands for `undefined` and `null` alike where the code only checks for a record.
    pub fn args(&self) -> &Value {
        self.arguments.as_ref().unwrap_or(&Value::Null)
    }
}

/// `codeBotToolResult(value)`: a successful answer whose text is the JSON of `value`.
pub fn tool_result(value: &Value) -> Value {
    json!({ "success": true, "contentItems": [{ "type": "inputText", "text": serde_json::to_string(value).unwrap_or_default() }] })
}

/// A successful answer with this text as it is.
pub fn tool_text(text: &str) -> Value {
    json!({ "success": true, "contentItems": [{ "type": "inputText", "text": text }] })
}

/// `codeBotToolFailure(message, details)`: `{ ...details, error: message }` as the text.
pub fn tool_failure(message: &str) -> Value {
    tool_failure_with(message, None)
}

pub fn tool_failure_with(message: &str, details: Option<&Map<String, Value>>) -> Value {
    let mut body = details.cloned().unwrap_or_default();
    body.insert("error".into(), Value::String(message.into()));
    json!({ "success": false, "contentItems": [{ "type": "inputText", "text": serde_json::to_string(&Value::Object(body)).unwrap_or_default() }] })
}

/// A failed answer with this text as it is (the router's `{ success: false, contentItems }` literals).
pub fn failure_text(text: &str) -> Value {
    json!({ "success": false, "contentItems": [{ "type": "inputText", "text": text }] })
}

/// The text of the first content item of an answer.
pub fn answer_text(answer: &Value) -> Option<&str> {
    answer.get("contentItems")?.get(0)?.get("text")?.as_str()
}

pub fn answer_success(answer: &Value) -> bool {
    answer
        .get("success")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// `toolCallIdempotencyKey`: `thread:turn:call`, or a digest form when the key is longer than an identifier.
pub fn tool_call_idempotency_key(thread_id: &str, turn_id: &str, call_id: &str) -> String {
    let key = format!("{thread_id}:{turn_id}:{call_id}");
    if crate::js_text::utf16_len(&key) <= 128 {
        return key;
    }
    let digest = Sha256::digest(
        serde_json::to_string(&json!([thread_id, call_id]))
            .unwrap_or_default()
            .as_bytes(),
    );
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{hex}:{turn_id}:tool-call")
}

/// What a handler returns: `Ok(None)` when the tool is not its own, `Ok(Some(answer))` for an answer, and `Err` for
/// a failure that the TypeScript lets escape (the provider then gets a JSON-RPC error, or the router words it for the
/// model, see [`router::correctable`]).
pub type HandlerResult = Result<Option<Value>, ToolError>;

#[derive(Debug, Clone, PartialEq)]
pub enum ToolError {
    /// A thrown `Error` with this message (`String(error)` is `Error: message`).
    Failed(String),
    /// A `ZodError`: its `message` is the JSON of the issues, and the router words it for the model when it can.
    Invalid(Vec<zod::Issue>),
    /// Any other thrown value, with the text `String(value)` gives.
    Other(String),
}

impl ToolError {
    pub fn failed(message: impl Into<String>) -> Self {
        ToolError::Failed(message.into())
    }

    /// `error instanceof Error ? error.message : String(error)`.
    pub fn message(&self) -> String {
        match self {
            ToolError::Failed(m) | ToolError::Other(m) => m.clone(),
            ToolError::Invalid(issues) => zod::error_message(issues),
        }
    }

    /// `String(error)`: what a JSON-RPC error carries when the error escapes the router.
    pub fn display_text(&self) -> String {
        match self {
            ToolError::Failed(m) => format!("Error: {m}"),
            ToolError::Invalid(issues) => zod::error_message(issues),
            ToolError::Other(m) => m.clone(),
        }
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.display_text())
    }
}
