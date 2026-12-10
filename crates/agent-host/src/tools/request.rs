//! `AppServerRequest` as the router handles it: the provider request and its `signal` (a [`CancellationToken`] that
//! the host cancels when the provider stops waiting, [`super::on_request_cancelled`]).
use codebot_runtime::agent_client::{RequestId, ServerRequest};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct ToolRequest {
    pub method: String,
    pub id: RequestId,
    pub params: Value,
    pub detach_after_ms: Option<u64>,
    /// `subagent: true` (a call of a Codex subagent that the router mapped to its parent thread).
    pub subagent: bool,
    pub answer_before_ms: Option<u64>,
    /// `request.signal`.
    pub signal: CancellationToken,
}

impl ToolRequest {
    pub fn new(request: ServerRequest, signal: CancellationToken) -> Self {
        Self {
            method: request.method,
            id: request.id,
            params: request.params,
            detach_after_ms: request.detach_after_ms,
            subagent: request.subagent,
            answer_before_ms: request.answer_before_ms,
            signal,
        }
    }

    /// `request.signal?.aborted`.
    pub fn aborted(&self) -> bool {
        self.signal.is_cancelled()
    }

    /// The request with other params (`{ ...request, params }`), and `subagent: true` when `subagent`.
    pub fn with_params(&self, params: Value, subagent: bool) -> Self {
        Self { params, subagent: self.subagent || subagent, ..self.clone() }
    }

    /// The request id as JSON (`string | number`).
    pub fn id_json(&self) -> Value {
        id_json(&self.id)
    }

    /// The request as the attention registry reads it: `{ method, id, params, detachAfterMs?, subagent?,
    /// answerBeforeMs? }`.
    pub fn to_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("method".into(), json!(self.method));
        object.insert("id".into(), self.id_json());
        object.insert("params".into(), self.params.clone());
        if let Some(ms) = self.detach_after_ms {
            object.insert("detachAfterMs".into(), json!(ms));
        }
        if self.subagent {
            object.insert("subagent".into(), json!(true));
        }
        if let Some(ms) = self.answer_before_ms {
            object.insert("answerBeforeMs".into(), json!(ms));
        }
        Value::Object(object)
    }

    /// The request as [`ServerRequest`] (for the attention parts that take one).
    pub fn server_request(&self) -> ServerRequest {
        ServerRequest {
            method: self.method.clone(),
            id: self.id.clone(),
            params: self.params.clone(),
            detach_after_ms: self.detach_after_ms,
            subagent: self.subagent,
            answer_before_ms: self.answer_before_ms,
        }
    }
}

/// A request id as JSON.
pub fn id_json(id: &RequestId) -> Value {
    match id {
        RequestId::Str(text) => Value::String(text.clone()),
        RequestId::Num(number) => Value::from(*number),
    }
}

/// The key of a request id among the running requests of a client (`string` and `number` ids differ).
pub fn id_key(id: &RequestId) -> String {
    match id {
        RequestId::Str(text) => format!("s:{text}"),
        RequestId::Num(number) => format!("n:{number}"),
    }
}
