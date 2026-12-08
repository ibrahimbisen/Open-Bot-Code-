//! The core of the ACP facade in Rust: an [`AcpClient`] plus the turn mapper and the callbacks, giving
//! the Codex-style stream the app expects (`thread/start`, `turn/start`, `turn/interrupt`, events and
//! approval requests). It is the Rust counterpart of the turn path of `AcpAgentClient`
//! (`src/backend/acp-client.ts`).
//!
//! Done here: new thread, prompt turn with all mapped events, interrupt, permission and elicitation
//! requests (the app answers with [`AcpFacade::respond`]), ordering of updates and the prompt answer.
//! Left to the TS client (not ported): model discovery and the probe session, resume and history,
//! config option writes, steering by prompt, MCP servers, background wake turns, stall clocks,
//! process restart after a lost sign-in, and unprompted turns.
//! Conformance: `tests/acp_facade.rs` replays `tests/fixtures/acp-updates.cases.json` through a live
//! facade against a scripted in-process agent.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::acp::{AcpClient, AcpEvent};
use crate::acp_callbacks::{
    PermissionContext, approval_request, elicitation_questions, elicitation_response, permission_outcome,
    user_input_request,
};
use crate::acp_flavor::{Flavor, RequestError};
use crate::acp_turn::{Notification, TurnMapper, TurnOptions};
use crate::codex::ClientError;
use crate::rpc::RpcError;

/// What the app receives.
#[derive(Debug, Clone, PartialEq)]
pub enum FacadeEvent {
    Notification(Notification),
    /// A question for the user. Answer with [`AcpFacade::respond`] using `id`.
    Request { id: String, method: String, params: Value },
    Diagnostic(String),
    Exit { message: String, detail: Option<String> },
}

struct Thread {
    cwd: String,
    config_options: Vec<Value>,
    context_used: Option<f64>,
    mapper: Option<TurnMapper>,
}

enum Pending {
    Permission { acp_id: Value, session: String, options: Value },
    Elicitation { acp_id: Value, params: Value },
}

struct Inner {
    client: AcpClient,
    flavor: Flavor,
    label: String,
    threads: Mutex<HashMap<String, Arc<Mutex<Thread>>>>,
    pending: Mutex<HashMap<String, Pending>>,
    out: mpsc::UnboundedSender<FacadeEvent>,
    barrier: mpsc::UnboundedSender<oneshot::Sender<()>>,
    next_request: AtomicU64,
    prompt_timeout: Duration,
}

#[derive(Clone)]
pub struct AcpFacade {
    inner: Arc<Inner>,
}

impl AcpFacade {
    /// Wrap a client whose event stream is `events` (from [`AcpClient::new`]).
    pub fn new(
        client: AcpClient,
        events: mpsc::UnboundedReceiver<AcpEvent>,
        flavor: Flavor,
        label: &str,
    ) -> (AcpFacade, mpsc::UnboundedReceiver<FacadeEvent>) {
        let (out, out_rx) = mpsc::unbounded_channel();
        let (barrier, barrier_rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            client,
            flavor,
            label: label.to_string(),
            threads: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            out,
            barrier,
            next_request: AtomicU64::new(1),
            prompt_timeout: Duration::from_secs(60 * 60),
        });
        let facade = AcpFacade { inner };
        facade.pump(events, barrier_rx);
        (facade, out_rx)
    }

    fn pump(&self, mut events: mpsc::UnboundedReceiver<AcpEvent>, mut barrier: mpsc::UnboundedReceiver<oneshot::Sender<()>>) {
        let facade = self.clone();
        tokio::spawn(async move {
            loop {
                let event = tokio::select! {
                    biased;
                    Some(ack) = barrier.recv() => {
                        while let Ok(event) = events.try_recv() {
                            facade.handle(event);
                        }
                        let _ = ack.send(());
                        continue;
                    }
                    event = events.recv() => event,
                };
                let Some(event) = event else { break };
                facade.handle(event);
            }
        });
    }

    fn emit(&self, event: FacadeEvent) {
        let _ = self.inner.out.send(event);
    }

    fn emit_all(&self, notes: Vec<Notification>) {
        for note in notes {
            self.emit(FacadeEvent::Notification(note));
        }
    }

    fn thread(&self, id: &str) -> Option<Arc<Mutex<Thread>>> {
        self.inner.threads.lock().unwrap().get(id).cloned()
    }

    fn handle(&self, event: AcpEvent) {
        match event {
            AcpEvent::Update { session_id, update } => {
                let Some(thread) = self.thread(&session_id) else { return };
                let mut thread = thread.lock().unwrap();
                if let Some(mapper) = thread.mapper.as_mut() {
                    let notes = mapper.update(&update);
                    drop(thread);
                    self.emit_all(notes);
                }
            }
            AcpEvent::Request { id, method, params } => self.handle_request(id, &method, params),
            AcpEvent::Notification { .. } => {}
            AcpEvent::Diagnostic(text) => self.emit(FacadeEvent::Diagnostic(text)),
            AcpEvent::Exit { message, detail } => self.emit(FacadeEvent::Exit { message, detail }),
        }
    }

    fn handle_request(&self, acp_id: Value, method: &str, params: Value) {
        let client = &self.inner.client;
        match method {
            "session/request_permission" => {
                let session = params.get("sessionId").and_then(Value::as_str).unwrap_or("").to_string();
                let request = self.thread(&session).and_then(|thread| {
                    let thread = thread.lock().unwrap();
                    let mapper = thread.mapper.as_ref().filter(|m| !m.is_stopped() && !m.is_completing())?;
                    let id = params.get("toolCall").and_then(|c| c.get("toolCallId")).and_then(Value::as_str).unwrap_or("");
                    Some(approval_request(
                        &params,
                        &PermissionContext { turn_id: mapper.turn_id(), facts: mapper.tool_facts(id), cwd: Some(&thread.cwd), confine: false },
                    ))
                });
                let Some(request) = request else {
                    let _ = client.respond(acp_id, json!({"outcome": {"outcome": "cancelled"}}));
                    return;
                };
                let id = self.new_request_id();
                let options = params.get("options").cloned().unwrap_or(Value::Null);
                self.inner.pending.lock().unwrap().insert(id.clone(), Pending::Permission { acp_id, session, options });
                self.emit(FacadeEvent::Request { id, method: request.method.to_string(), params: request.params });
            }
            "elicitation/create" => {
                let session = params.get("sessionId").and_then(Value::as_str).map(str::to_string);
                let turn = session.as_deref().and_then(|s| self.thread(s)).and_then(|t| t.lock().unwrap().mapper.as_ref().map(|m| m.turn_id().to_string()));
                let mut asked = params.as_object().cloned().unwrap_or_default();
                asked.insert("questions".into(), Value::Array(elicitation_questions(&params)));
                let turn_id = turn.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                let request = user_input_request("session/elicitation", &Value::Object(asked), session.as_deref(), &turn_id);
                let id = self.new_request_id();
                self.inner.pending.lock().unwrap().insert(id.clone(), Pending::Elicitation { acp_id, params });
                self.emit(FacadeEvent::Request { id, method: "item/tool/requestUserInput".into(), params: request });
            }
            _ => {
                let _ = client.respond_error(acp_id, -32601, "Method not found");
            }
        }
    }

    fn new_request_id(&self) -> String {
        format!("acp-request-{}", self.inner.next_request.fetch_add(1, Ordering::Relaxed))
    }

    /// Answer a [`FacadeEvent::Request`]. The result has the shape of the matching app answer
    /// (`{decision}` or `{permissions}` for approvals, `{answers}` for questions).
    pub fn respond(&self, request_id: &str, result: &Value) -> Result<(), ClientError> {
        let Some(pending) = self.inner.pending.lock().unwrap().remove(request_id) else {
            return Err(ClientError::NotRunning(format!("No open request {request_id}.")));
        };
        match pending {
            Pending::Permission { acp_id, session, options } => {
                let stopped = self.thread(&session).is_none_or(|t| t.lock().unwrap().mapper.as_ref().is_none_or(|m| m.is_stopped() || m.is_completing()));
                let outcome = if stopped { json!({"outcome": {"outcome": "cancelled"}}) } else { permission_outcome(&options, Some(result)) };
                self.inner.client.respond(acp_id, outcome)
            }
            Pending::Elicitation { acp_id, params } => self.inner.client.respond(acp_id, elicitation_response(&params, result)),
        }
    }

    async fn local_barrier(&self) {
        let (ack, done) = oneshot::channel();
        if self.inner.barrier.send(ack).is_ok() {
            let _ = done.await;
        }
    }

    /// `thread/start`: a new ACP session in `cwd`. Returns the thread (session) id.
    pub async fn thread_start(&self, cwd: &str) -> Result<String, ClientError> {
        let result = self.inner.client.request("session/new", json!({"cwd": cwd, "mcpServers": []})).await?;
        let id = result
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ClientError::History("ACP session/new returned no sessionId.".into()))?;
        let config_options = result.get("configOptions").and_then(Value::as_array).cloned().unwrap_or_default();
        let thread = Thread { cwd: cwd.to_string(), config_options, context_used: None, mapper: None };
        self.inner.threads.lock().unwrap().insert(id.clone(), Arc::new(Mutex::new(thread)));
        Ok(id)
    }

    /// `turn/start`: send `text` as a prompt. Returns the turn id; the events follow on the stream.
    pub async fn turn_start(&self, thread_id: &str, text: &str) -> Result<String, ClientError> {
        let thread = self.thread(thread_id).ok_or_else(|| ClientError::NotRunning(format!("Unknown ACP session: {thread_id}")))?;
        let turn_id = uuid::Uuid::new_v4().to_string();
        let start = {
            let mut guard = thread.lock().unwrap();
            if guard.mapper.is_some() {
                return Err(ClientError::SessionBusy);
            }
            let mapper = TurnMapper::new(TurnOptions {
                thread_id: thread_id.to_string(),
                turn_id: turn_id.clone(),
                flavor: self.inner.flavor,
                label: self.inner.label.clone(),
                config_options: guard.config_options.clone(),
                context_used: guard.context_used,
                answer_optional: false,
            });
            let start = mapper.start();
            guard.mapper = Some(mapper);
            start
        };
        self.emit_all(start);
        let facade = self.clone();
        let session = thread_id.to_string();
        let prompt = json!({"sessionId": thread_id, "prompt": [{"type": "text", "text": text}]});
        tokio::spawn(async move {
            let result = facade.inner.client.request_with_timeout("session/prompt", prompt, facade.inner.prompt_timeout).await;
            // Updates sent before the answer must be mapped first.
            facade.inner.client.barrier().await;
            facade.local_barrier().await;
            let Some(thread) = facade.thread(&session) else { return };
            let notes = {
                let mut guard = thread.lock().unwrap();
                let Some(mut mapper) = guard.mapper.take() else { return };
                let notes = match result {
                    Ok(response) => mapper.finish_response(&response),
                    Err(ClientError::Rpc(RpcError::Remote { code, message, data })) => {
                        mapper.finish_error(RequestError::new(code, message, data))
                    }
                    Err(other) => mapper.finish_failure(&other.to_string()),
                };
                guard.config_options = mapper.config_options().to_vec();
                guard.context_used = mapper.context_used();
                notes
            };
            facade.emit_all(notes);
        });
        Ok(turn_id)
    }

    /// `turn/interrupt`: stop the running turn of `thread_id`.
    pub fn turn_interrupt(&self, thread_id: &str) -> Result<(), ClientError> {
        if let Some(thread) = self.thread(thread_id)
            && let Some(mapper) = thread.lock().unwrap().mapper.as_mut()
        {
            mapper.mark_stopped();
        }
        self.inner.client.cancel(thread_id)
    }
}
