//! Agent waits as services: `AgentWaits` and `ProviderSignInWaits` of the TypeScript backend on port traits, and a tokio
//! wrapper that runs the blocking store calls off the async threads.
//!
//! - [`AgentWaits`] is the class of `agent-waits/agent-waits.ts` (list, cancel, `sideThreadOfWait`, `wakeForRun`,
//!   `markWoken`, `countByAgent`, `wokenBy` and the tool handler for `await_event`, `close_wait`, `list_waits`). It has no
//!   state of its own: the store, the mailbox and the hooks are ports ([`WaitStore`], [`WaitMailbox`], [`WaitsHooks`]).
//!   Every port call happens in the order of the TypeScript code (the replay test checks order and arguments against a
//!   recording of the real class). The pure text builders and the wake rules stay in `waits.rs`; the argument checks of the
//!   tools use the zod port of `tools/zod.rs`, so the error texts are zod's.
//! - [`ProviderSignInWaits`] is `agent/provider-sign-in-waits.ts`; its `signInWait` events go over a broadcast channel.
//! - [`WaitsService`] puts both behind async methods. A store call may be SQLite, so every call runs with
//!   `spawn_blocking`; the `waits-changed` events the hooks emit are also sent over a broadcast channel
//!   ([`WaitsService::subscribe`]); [`WaitsService::run`] is the service body for the supervisor and ends after the calls
//!   in flight are done.
//!
//! The ports map one to one onto `codebot_db::agent_waits::AgentWaitStore` (store), the mailbox store (mailbox) and the
//! agent service (hooks); the adapters belong to the code that wires the runtime to those.
use crate::service_clock::OrderedMap;
use crate::tools::zod::{S, prettify};
use crate::waits::{
    AGENT_WAIT_GONE, AWAIT_EVENT_TOOL, CLOSE_WAIT_TOOL, Candidate, LIST_WAITS_TOOL, ToolAnswer,
    await_event_result, await_limit_failure, close_wait_result, list_waits_result, wake_for_run,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::{Notify, broadcast};
use tokio_util::sync::CancellationToken;

/// `INPUT_LIMITS.agentWaits`.
pub const AGENT_WAIT_LIMIT: i64 = 20;
/// `INPUT_LIMITS.agentWaitNote`.
pub const AGENT_WAIT_NOTE_LIMIT: usize = 500;
/// `INPUT_LIMITS.identifier`.
pub const IDENTIFIER_LIMIT: usize = 128;

/// `error.backend.agentWaitNoteRequired`.
pub const TEXT_NOTE_REQUIRED: &str = "Give a short note that says what the wait is for.";
/// `error.backend.agentWaitNoRequest`.
pub const TEXT_NO_REQUEST: &str = "A wait needs a message to continue. This turn has no message.";
/// `error.backend.agentWaitOwnChatOnly`.
pub const TEXT_OWN_CHAT_ONLY: &str = "Open a wait in your own chat or in a side thread. A channel or messaging conversation cannot wait.";
/// `error.backend.agentWaitRoutineGone`.
pub const TEXT_ROUTINE_GONE: &str = "This agent has no routine with this id.";
/// `error.backend.agentWaitNoRoutine`.
pub const TEXT_NO_ROUTINE: &str = "Only a run of one of your routines wakes a wait, and you have no routine. Create one with codebot.create_routine, then open the wait.";
const TEXT_CONTINUES: &str = "This run continues these open waits. To wait again, leave them open and end your turn. Open a new wait only for a different request.";

/// What a port call can fail with. `Wait` is `AgentWaitError` (the tool handler turns it into a failure answer), `Limit` is
/// `AgentWaitLimitError` (an `AgentWaitError` too), `Other` is any other error: it goes up to the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitError {
    Wait(String),
    Limit(String),
    Other(String),
}

impl WaitError {
    pub fn message(&self) -> &str {
        match self {
            WaitError::Wait(m) | WaitError::Limit(m) | WaitError::Other(m) => m,
        }
    }
}

impl std::fmt::Display for WaitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for WaitError {}

pub type WaitResult<T> = Result<T, WaitError>;

/// `OpenAgentWaitInput`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenWaitInput {
    pub agent_id: String,
    pub request_message_id: String,
    pub request_text: String,
    pub note: String,
    pub routine_id: Option<String>,
}

/// `AgentWaitStore`. A wait is the JSON of `AgentWait`: `id, agentId, note, requestMessageId, requestText, routineId,
/// createdAt, wokenAt, wakeDeliveryId`.
pub trait WaitStore: Send + Sync {
    fn list(&self, agent_id: &str) -> WaitResult<Vec<Value>>;
    fn get(&self, agent_id: &str, wait_id: &str) -> WaitResult<Option<Value>>;
    /// Opens a wait; `Err(WaitError::Limit)` when the agent has `AGENT_WAIT_LIMIT` open waits.
    fn open(&self, input: &OpenWaitInput) -> WaitResult<Value>;
    fn count(&self, agent_id: &str) -> WaitResult<i64>;
    fn count_by_agent(&self) -> WaitResult<Vec<(String, i64)>>;
    fn delete(&self, agent_id: &str, wait_id: &str) -> WaitResult<bool>;
    fn for_routine_run(&self, agent_id: &str, routine_id: &str) -> WaitResult<Vec<Value>>;
    fn mark_woken(&self, agent_id: &str, wait_ids: &[String], delivery_id: &str) -> WaitResult<()>;
    fn woken_by(&self, delivery_id: &str) -> WaitResult<Vec<Value>>;
}

/// What `findDeliveriesByTurn` gives for one delivery: `delivery.id`, `delivery.text`, `delivery.sender.kind`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryRef {
    pub id: String,
    pub text: String,
    pub sender_kind: String,
}

/// The parts of `MailboxStore` the waits read.
pub trait WaitMailbox: Send + Sync {
    /// `getDelivery(id)?.delivery.status`: `None` when there is no such delivery.
    fn delivery_status(&self, delivery_id: &str) -> WaitResult<Option<String>>;
    /// `taskIdForDelivery(id)`.
    fn task_id_for_delivery(&self, delivery_id: &str) -> WaitResult<Option<String>>;
    /// `findDeliveriesByTurn(agentId, turnId)`.
    fn find_deliveries_by_turn(
        &self,
        agent_id: &str,
        turn_id: &str,
    ) -> WaitResult<Vec<DeliveryRef>>;
}

/// `AgentWaitsHooks`.
pub trait WaitsHooks: Send + Sync {
    /// `emit({ type: "waits-changed", snapshot })`; `snapshot` is `{ agentId, waits }`.
    fn emit_waits_changed(&self, snapshot: &Value);
    fn owns_routine(&self, agent_id: &str, routine_id: &str) -> bool;
    fn has_routine(&self, agent_id: &str) -> bool;
    /// `requireKnownAgent`: `Err(message)` when the agent does not exist.
    fn require_known_agent(&self, agent_id: &str) -> Result<(), String>;
    fn is_side_thread(&self, agent_id: &str, task_id: &str) -> bool;
}

/// `DynamicToolCallParams` as far as the waits read it.
#[derive(Debug, Clone, Copy)]
pub struct ToolCall<'a> {
    pub tool: &'a str,
    pub turn_id: &'a str,
    /// `params.arguments`; `None` is `undefined`, `Some(Null)` is `null`.
    pub arguments: Option<&'a Value>,
}

/// `AgentWaitCaller`.
#[derive(Debug, Clone, Copy)]
pub struct WaitCaller<'a> {
    pub agent_id: &'a str,
    pub in_execution_thread: bool,
}

/// The run that wakes waits: `{ agentId, routineId }`.
#[derive(Debug, Clone, Copy)]
pub struct WakeRun<'a> {
    pub agent_id: &'a str,
    pub routine_id: &'a str,
}

/// The waits of the other request chats a run found: chat (`None` = the main chat) and wait ids, in first-seen order.
pub type RequestChats = Vec<(Option<String>, Vec<String>)>;

/// The class `AgentWaits`.
#[derive(Clone)]
pub struct AgentWaits {
    store: Arc<dyn WaitStore>,
    mailbox: Arc<dyn WaitMailbox>,
    hooks: Arc<dyn WaitsHooks>,
}

fn text_of<'a>(wait: &'a Value, key: &str) -> &'a str {
    wait.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `wait.wakeDeliveryId` when it is truthy.
fn wake_delivery(wait: &Value) -> Option<&str> {
    Some(text_of(wait, "wakeDeliveryId")).filter(|id| !id.is_empty())
}

/// `codeBotToolFailure(message)`.
fn failure(message: &str) -> ToolAnswer {
    ToolAnswer {
        success: false,
        text: json!({ "error": message }).to_string(),
    }
}

/// `codeBotToolResult(value)`.
fn result(value: Value) -> ToolAnswer {
    ToolAnswer {
        success: true,
        text: value.to_string(),
    }
}

impl AgentWaits {
    pub fn new(
        store: Arc<dyn WaitStore>,
        mailbox: Arc<dyn WaitMailbox>,
        hooks: Arc<dyn WaitsHooks>,
    ) -> Self {
        Self {
            store,
            mailbox,
            hooks,
        }
    }

    /// `list(agentId)`: the snapshot `{ agentId, waits }`.
    pub fn list(&self, agent_id: &str) -> WaitResult<Value> {
        Ok(json!({ "agentId": agent_id, "waits": self.store.list(agent_id)? }))
    }

    /// `cancel(agentId, waitId)`: `Err(Wait)` when the wait is not open.
    pub fn cancel(&self, agent_id: &str, wait_id: &str) -> WaitResult<()> {
        if !self.store.delete(agent_id, wait_id)? {
            return Err(WaitError::Wait(AGENT_WAIT_GONE.to_string()));
        }
        self.changed(agent_id)
    }

    /// `sideThreadOfWait(agentId, waitId)`.
    pub fn side_thread_of_wait(&self, agent_id: &str, wait_id: &str) -> WaitResult<Option<String>> {
        let Some(wait) = self.store.get(agent_id, wait_id)? else {
            return Ok(None);
        };
        if let Some(delivery) = wake_delivery(&wait)
            && self.is_pending(delivery)?
        {
            return Ok(None);
        }
        self.side_thread_of(&wait)
    }

    /// `wakeForRun(run, deliveryId, waitId, runTaskId)`: marks the waits of this run woken and answers the waits that
    /// belong to other request chats.
    pub fn wake_for_run(
        &self,
        run: WakeRun<'_>,
        delivery_id: &str,
        wait_id: Option<&str>,
        run_task_id: Option<&str>,
    ) -> WaitResult<RequestChats> {
        let wait_id = wait_id.filter(|id| !id.is_empty());
        let candidates = match wait_id {
            Some(id) => self.store.get(run.agent_id, id)?.into_iter().collect(),
            None => self.store.for_routine_run(run.agent_id, run.routine_id)?,
        };
        // The facts are read one wait at a time, in the order of the TypeScript loop; the rules are `waits::wake_for_run`.
        let mut facts = Vec::with_capacity(candidates.len());
        for wait in &candidates {
            let id = text_of(wait, "id").to_string();
            let pending = match wake_delivery(wait) {
                Some(delivery) => self.is_pending(delivery)?,
                None => false,
            };
            if pending {
                facts.push(Candidate {
                    id,
                    wake_pending: true,
                    request_known: false,
                    task_id: None,
                    task_is_side: false,
                });
                continue;
            }
            let request = text_of(wait, "requestMessageId");
            let mut fact = Candidate {
                id,
                wake_pending: false,
                request_known: false,
                task_id: None,
                task_is_side: false,
            };
            if self.mailbox.delivery_status(request)?.is_some() {
                fact.request_known = true;
                fact.task_id = self.mailbox.task_id_for_delivery(request)?;
                if let Some(task) = &fact.task_id {
                    fact.task_is_side = self.hooks.is_side_thread(text_of(wait, "agentId"), task);
                }
            }
            facts.push(fact);
        }
        let woken = wake_for_run(&facts, run_task_id);
        self.mark_woken(run.agent_id, &woken.in_run, delivery_id)?;
        Ok(woken.in_request_chats)
    }

    /// `markWoken(agentId, waitIds, deliveryId)`.
    pub fn mark_woken(
        &self,
        agent_id: &str,
        wait_ids: &[String],
        delivery_id: &str,
    ) -> WaitResult<()> {
        if wait_ids.is_empty() {
            return Ok(());
        }
        self.store.mark_woken(agent_id, wait_ids, delivery_id)?;
        self.changed(agent_id)
    }

    /// `countByAgent()`.
    pub fn count_by_agent(&self) -> WaitResult<Vec<(String, i64)>> {
        self.store.count_by_agent()
    }

    /// `wokenBy(deliveryId)`.
    pub fn woken_by(&self, delivery_id: &str) -> WaitResult<Vec<Value>> {
        self.store.woken_by(delivery_id)
    }

    /// `handleTool(params, caller)`: `Ok(None)` for a tool that is not a wait tool. An `AgentWaitError` becomes a failure
    /// answer; any other error is returned.
    pub fn handle_tool(
        &self,
        call: &ToolCall<'_>,
        caller: &WaitCaller<'_>,
    ) -> WaitResult<Option<ToolAnswer>> {
        let outcome = match call.tool {
            AWAIT_EVENT_TOOL => self.await_event(call, caller).map(Some),
            CLOSE_WAIT_TOOL => self.close_wait(call, caller).map(Some),
            LIST_WAITS_TOOL => self.list_waits(call, caller).map(Some),
            _ => Ok(None),
        };
        match outcome {
            Err(WaitError::Wait(message) | WaitError::Limit(message)) => {
                Ok(Some(failure(&message)))
            }
            other => other,
        }
    }

    fn await_event(&self, call: &ToolCall<'_>, caller: &WaitCaller<'_>) -> WaitResult<ToolAnswer> {
        let schema = S::strict(vec![
            ("note", S::trimmed(1, AGENT_WAIT_NOTE_LIMIT)),
            ("routineId", S::trimmed(1, IDENTIFIER_LIMIT).opt()),
        ]);
        let Ok(parsed) = schema.safe_parse(call.arguments) else {
            return Ok(failure(TEXT_NOTE_REQUIRED));
        };
        let note = text_of(&parsed, "note").to_string();
        let routine_id = Some(text_of(&parsed, "routineId")).filter(|id| !id.is_empty());
        if caller.in_execution_thread {
            return Ok(failure(TEXT_OWN_CHAT_ONLY));
        }
        let deliveries = self
            .mailbox
            .find_deliveries_by_turn(caller.agent_id, call.turn_id)?;
        let mut continued = Vec::new();
        for context in &deliveries {
            continued.extend(self.store.woken_by(&context.id)?);
        }
        if !continued.is_empty() {
            let ids: Vec<&str> = continued.iter().map(|wait| text_of(wait, "id")).collect();
            return Ok(result(json!({ "waitIds": ids, "note": TEXT_CONTINUES })));
        }
        let request = deliveries
            .iter()
            .rfind(|context| context.sender_kind == "user")
            .or(deliveries.first());
        let Some(request) = request else {
            return Ok(failure(TEXT_NO_REQUEST));
        };
        if let Some(routine) = routine_id
            && !self.hooks.owns_routine(caller.agent_id, routine)
        {
            return Ok(failure(TEXT_ROUTINE_GONE));
        }
        if !self.hooks.has_routine(caller.agent_id) {
            return Ok(failure(TEXT_NO_ROUTINE));
        }
        let opened = self.store.open(&OpenWaitInput {
            agent_id: caller.agent_id.to_string(),
            request_message_id: request.id.clone(),
            request_text: request.text.clone(),
            note,
            routine_id: routine_id.map(str::to_string),
        });
        let wait = match opened {
            Ok(wait) => wait,
            Err(WaitError::Limit(message)) => {
                let waits = self.store.list(caller.agent_id)?;
                return Ok(await_limit_failure(&message, &waits));
            }
            Err(other) => return Err(other),
        };
        self.changed(caller.agent_id)?;
        let open_waits = self.store.count(caller.agent_id)?;
        Ok(await_event_result(&wait, open_waits, AGENT_WAIT_LIMIT))
    }

    fn close_wait(&self, call: &ToolCall<'_>, caller: &WaitCaller<'_>) -> WaitResult<ToolAnswer> {
        let schema = S::strict(vec![
            ("waitId", S::trimmed(1, IDENTIFIER_LIMIT)),
            ("agentId", S::trimmed(1, IDENTIFIER_LIMIT).opt()),
        ]);
        let parsed = match schema.safe_parse(call.arguments) {
            Ok(parsed) => parsed,
            Err(issues) => return Ok(failure(&prettify(&issues))),
        };
        let agent_id = self.wait_owner(parsed.get("agentId").and_then(Value::as_str), caller)?;
        let wait_id = text_of(&parsed, "waitId");
        let closed = self.store.delete(&agent_id, wait_id)?;
        if !closed {
            return Ok(close_wait_result(wait_id, false));
        }
        self.changed(&agent_id)?;
        Ok(close_wait_result(wait_id, true))
    }

    fn list_waits(&self, call: &ToolCall<'_>, caller: &WaitCaller<'_>) -> WaitResult<ToolAnswer> {
        let schema = S::strict(vec![("agentId", S::trimmed(1, IDENTIFIER_LIMIT).opt())]);
        // `params.arguments ?? {}`
        let empty = json!({});
        let arguments = match call.arguments {
            None | Some(Value::Null) => &empty,
            Some(value) => value,
        };
        let parsed = match schema.safe_parse(Some(arguments)) {
            Ok(parsed) => parsed,
            Err(issues) => return Ok(failure(&prettify(&issues))),
        };
        let agent_id = self.wait_owner(parsed.get("agentId").and_then(Value::as_str), caller)?;
        let waits = self.store.list(&agent_id)?;
        Ok(list_waits_result(&agent_id, AGENT_WAIT_LIMIT, &waits))
    }

    /// `#waitOwner`: the caller, or another agent that must exist.
    fn wait_owner(&self, agent_id: Option<&str>, caller: &WaitCaller<'_>) -> WaitResult<String> {
        match agent_id {
            None => Ok(caller.agent_id.to_string()),
            Some(id) if id == caller.agent_id => Ok(caller.agent_id.to_string()),
            Some(id) => {
                self.hooks
                    .require_known_agent(id)
                    .map_err(WaitError::Wait)?;
                Ok(id.to_string())
            }
        }
    }

    fn side_thread_of(&self, wait: &Value) -> WaitResult<Option<String>> {
        let Some(task) = self
            .mailbox
            .task_id_for_delivery(text_of(wait, "requestMessageId"))?
        else {
            return Ok(None);
        };
        Ok(self
            .hooks
            .is_side_thread(text_of(wait, "agentId"), &task)
            .then_some(task))
    }

    /// `#isPending`: the delivery is queued, starting or running.
    fn is_pending(&self, delivery_id: &str) -> WaitResult<bool> {
        let status = self.mailbox.delivery_status(delivery_id)?;
        Ok(matches!(
            status.as_deref(),
            Some("queued" | "starting" | "running")
        ))
    }

    /// `#changed`: emit the new list of the agent.
    fn changed(&self, agent_id: &str) -> WaitResult<()> {
        let snapshot = self.list(agent_id)?;
        self.hooks.emit_waits_changed(&snapshot);
        Ok(())
    }
}

/// `ProviderSignInWait`: an agent waits for the sign-in of a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInWait {
    pub agent_id: String,
    pub provider: String,
}

/// One entry of `AgentStatus.providers`.
#[derive(Debug, Clone, Copy)]
pub struct ProviderState<'a> {
    pub id: &'a str,
    pub state: &'a str,
}

/// The class `ProviderSignInWaits`. The `signInWait` event goes to every subscriber of [`Self::subscribe`].
pub struct ProviderSignInWaits {
    waits: Mutex<OrderedMap<String>>,
    agent_exists: Box<dyn Fn(&str) -> bool + Send + Sync>,
    events: broadcast::Sender<SignInWait>,
}

impl ProviderSignInWaits {
    pub fn new(agent_exists: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        Self {
            waits: Mutex::new(OrderedMap::default()),
            agent_exists: Box::new(agent_exists),
            events: broadcast::channel(64).0,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SignInWait> {
        self.events.subscribe()
    }

    /// `note(agentId, provider)`: a repeat of the same provider is not an event.
    pub fn note(&self, agent_id: &str, provider: &str) {
        {
            let mut waits = self.waits.lock().unwrap_or_else(|e| e.into_inner());
            if waits.get(agent_id).is_some_and(|p| p == provider) {
                return;
            }
            waits.set(agent_id, provider.to_string());
        }
        let _ = self.events.send(SignInWait {
            agent_id: agent_id.to_string(),
            provider: provider.to_string(),
        });
    }

    /// `statusChanged(status)`: drop the waits whose provider is available again or whose agent is gone. `agentExists`
    /// runs without the lock (it is a host call); an entry that changed meanwhile is left alone.
    pub fn status_changed(&self, providers: &[ProviderState<'_>]) {
        let snapshot: Vec<(String, String)> = self
            .waits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (agent_id, provider) in snapshot {
            let available = providers
                .iter()
                .any(|entry| entry.id == provider && entry.state == "available");
            if available || !(self.agent_exists)(&agent_id) {
                let mut waits = self.waits.lock().unwrap_or_else(|e| e.into_inner());
                if waits.get(&agent_id).is_some_and(|p| *p == provider) {
                    waits.remove(&agent_id);
                }
            }
        }
    }
}

/// Hooks that also send `waits-changed` over the channel of the service.
struct TeeHooks {
    inner: Arc<dyn WaitsHooks>,
    events: broadcast::Sender<Value>,
}

impl WaitsHooks for TeeHooks {
    fn emit_waits_changed(&self, snapshot: &Value) {
        self.inner.emit_waits_changed(snapshot);
        let _ = self.events.send(snapshot.clone());
    }
    fn owns_routine(&self, agent_id: &str, routine_id: &str) -> bool {
        self.inner.owns_routine(agent_id, routine_id)
    }
    fn has_routine(&self, agent_id: &str) -> bool {
        self.inner.has_routine(agent_id)
    }
    fn require_known_agent(&self, agent_id: &str) -> Result<(), String> {
        self.inner.require_known_agent(agent_id)
    }
    fn is_side_thread(&self, agent_id: &str, task_id: &str) -> bool {
        self.inner.is_side_thread(agent_id, task_id)
    }
}

/// Counts the calls in flight so the service can end after them.
#[derive(Default)]
struct InFlight {
    count: Mutex<usize>,
    idle: Notify,
}

struct InFlightGuard(Arc<InFlight>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut count = self.0.count.lock().unwrap_or_else(|e| e.into_inner());
        *count -= 1;
        if *count == 0 {
            self.0.idle.notify_waiters();
        }
    }
}

/// The waits as a tokio service. Cheap to clone; all clones share the same waits.
#[derive(Clone)]
pub struct WaitsService {
    waits: AgentWaits,
    sign_in: Arc<ProviderSignInWaits>,
    changed: broadcast::Sender<Value>,
    stopped: CancellationToken,
    in_flight: Arc<InFlight>,
}

impl WaitsService {
    pub fn new(
        store: Arc<dyn WaitStore>,
        mailbox: Arc<dyn WaitMailbox>,
        hooks: Arc<dyn WaitsHooks>,
        agent_exists: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Self {
        let (changed, _) = broadcast::channel(256);
        let hooks: Arc<dyn WaitsHooks> = Arc::new(TeeHooks {
            inner: hooks,
            events: changed.clone(),
        });
        Self {
            waits: AgentWaits::new(store, mailbox, hooks),
            sign_in: Arc::new(ProviderSignInWaits::new(agent_exists)),
            changed,
            stopped: CancellationToken::new(),
            in_flight: Arc::new(InFlight::default()),
        }
    }

    /// The `waits-changed` snapshots (`{ agentId, waits }`), in the order the waits emit them.
    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.changed.subscribe()
    }

    /// The sign-in waits (sync: they only touch memory).
    pub fn sign_in(&self) -> &ProviderSignInWaits {
        &self.sign_in
    }

    /// The service body for the supervisor: it waits for `cancel`, stops taking calls, and ends when the calls in
    /// flight are done.
    pub async fn run(&self, cancel: CancellationToken) {
        cancel.cancelled().await;
        self.shutdown();
        loop {
            let idle = self.in_flight.idle.notified();
            tokio::pin!(idle);
            // register before the check, so a call that ends in between is not missed
            idle.as_mut().enable();
            if *self
                .in_flight
                .count
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                == 0
            {
                return;
            }
            idle.await;
        }
    }

    /// Stop taking calls (the ones in flight finish).
    pub fn shutdown(&self) {
        self.stopped.cancel();
    }

    async fn blocking<R: Send + 'static>(
        &self,
        op: impl FnOnce(&AgentWaits) -> WaitResult<R> + Send + 'static,
    ) -> WaitResult<R> {
        if self.stopped.is_cancelled() {
            return Err(WaitError::Other(
                "The waits service is stopped.".to_string(),
            ));
        }
        *self
            .in_flight
            .count
            .lock()
            .unwrap_or_else(|e| e.into_inner()) += 1;
        let guard = InFlightGuard(self.in_flight.clone());
        let waits = self.waits.clone();
        let joined = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            op(&waits)
        })
        .await;
        joined.unwrap_or_else(|e| Err(WaitError::Other(format!("The waits call failed: {e}"))))
    }

    pub async fn list(&self, agent_id: &str) -> WaitResult<Value> {
        let agent_id = agent_id.to_string();
        self.blocking(move |w| w.list(&agent_id)).await
    }

    pub async fn cancel(&self, agent_id: &str, wait_id: &str) -> WaitResult<()> {
        let (agent_id, wait_id) = (agent_id.to_string(), wait_id.to_string());
        self.blocking(move |w| w.cancel(&agent_id, &wait_id)).await
    }

    pub async fn side_thread_of_wait(
        &self,
        agent_id: &str,
        wait_id: &str,
    ) -> WaitResult<Option<String>> {
        let (agent_id, wait_id) = (agent_id.to_string(), wait_id.to_string());
        self.blocking(move |w| w.side_thread_of_wait(&agent_id, &wait_id))
            .await
    }

    pub async fn wake_for_run(
        &self,
        agent_id: &str,
        routine_id: &str,
        delivery_id: &str,
        wait_id: Option<&str>,
        run_task_id: Option<&str>,
    ) -> WaitResult<RequestChats> {
        let (agent_id, routine_id, delivery_id) = (
            agent_id.to_string(),
            routine_id.to_string(),
            delivery_id.to_string(),
        );
        let (wait_id, run_task_id) = (wait_id.map(str::to_string), run_task_id.map(str::to_string));
        self.blocking(move |w| {
            w.wake_for_run(
                WakeRun {
                    agent_id: &agent_id,
                    routine_id: &routine_id,
                },
                &delivery_id,
                wait_id.as_deref(),
                run_task_id.as_deref(),
            )
        })
        .await
    }

    pub async fn mark_woken(
        &self,
        agent_id: &str,
        wait_ids: &[String],
        delivery_id: &str,
    ) -> WaitResult<()> {
        let (agent_id, wait_ids, delivery_id) = (
            agent_id.to_string(),
            wait_ids.to_vec(),
            delivery_id.to_string(),
        );
        self.blocking(move |w| w.mark_woken(&agent_id, &wait_ids, &delivery_id))
            .await
    }

    pub async fn count_by_agent(&self) -> WaitResult<Vec<(String, i64)>> {
        self.blocking(|w| w.count_by_agent()).await
    }

    pub async fn woken_by(&self, delivery_id: &str) -> WaitResult<Vec<Value>> {
        let delivery_id = delivery_id.to_string();
        self.blocking(move |w| w.woken_by(&delivery_id)).await
    }

    /// `handleTool`: `Ok(None)` for a tool that is not a wait tool.
    pub async fn handle_tool(
        &self,
        tool: &str,
        turn_id: &str,
        arguments: Option<Value>,
        agent_id: &str,
        in_execution_thread: bool,
    ) -> WaitResult<Option<ToolAnswer>> {
        let (tool, turn_id, agent_id) =
            (tool.to_string(), turn_id.to_string(), agent_id.to_string());
        self.blocking(move |w| {
            let call = ToolCall {
                tool: &tool,
                turn_id: &turn_id,
                arguments: arguments.as_ref(),
            };
            w.handle_tool(
                &call,
                &WaitCaller {
                    agent_id: &agent_id,
                    in_execution_thread,
                },
            )
        })
        .await
    }
}
