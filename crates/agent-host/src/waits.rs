//! The waits of the agents: `AgentWaits` (`src/backend/agent-waits/agent-waits.ts`) on the host, the channels
//! `agent:list-waits` and `agent:cancel-wait`, and the calls of the other parts (`wakeForRun`, `sideThreadOfWait`,
//! `markWoken`, `wokenBy` of the routines; `countByAgent` and the wait tools of the tool router; `hasOpenWait` of the
//! turn engine).
//!
//! Owner: AGENT-TASKS. The class itself is `codebot_runtime::waits_runner::AgentWaits` (its replay test checks the order
//! of its store, mailbox and hook calls against the TS class); this module gives it the host's store
//! (`codebot_db::agent_waits` with the id maker and the clock of the task part), the mailbox and the hooks of
//! `AgentService` (`#emit`, the routines, `requireKnownAgent`, `isSideThread`). Every call runs on the agent thread.
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use crate::request::{IDENTIFIER_LIMIT, agent_id, require_string, scoped_payload};
use crate::texts::{Param, text_with};
use crate::threads::{deps, tasks};
use codebot_bridge::server::Registry;
use codebot_db::agent_waits::{AgentWaitStore, OpenOutcome, OpenWait};
use codebot_runtime::waits::ToolAnswer;
use codebot_runtime::waits_runner::{
    AGENT_WAIT_LIMIT, AgentWaits, DeliveryRef, OpenWaitInput, RequestChats, ToolCall, WaitCaller, WaitError, WaitMailbox,
    WaitResult, WaitStore, WaitsHooks, WakeRun,
};
use serde_json::{Value, json};
use std::sync::{Arc, Weak};

pub const LIST_WAITS: &str = "agent:list-waits";
pub const CANCEL_WAIT: &str = "agent:cancel-wait";

pub const METHODS: &[&str] = &[LIST_WAITS, CANCEL_WAIT];

/// The text when the host has stopped.
const STOPPED: &str = "The agent service has stopped.";

fn other(error: AgentError) -> WaitError {
    WaitError::Other(error.message)
}

fn alive(host: &Weak<AgentHost>) -> WaitResult<Arc<AgentHost>> {
    host.upgrade().ok_or_else(|| WaitError::Other(STOPPED.to_string()))
}

/// `AgentWaitStore` on the host's database.
struct HostWaitStore(Weak<AgentHost>);

impl HostWaitStore {
    fn with<T>(&self, work: impl FnOnce(&AgentWaitStore<'_>) -> codebot_db::schema::Result<T>) -> WaitResult<T> {
        let host = alive(&self.0)?;
        let store = host.store().map_err(other)?;
        store.database().with(|db| work(&AgentWaitStore::new(db))).map_err(other)
    }
}

impl WaitStore for HostWaitStore {
    fn list(&self, agent_id: &str) -> WaitResult<Vec<Value>> {
        self.with(|store| store.list(agent_id))
    }

    fn get(&self, agent_id: &str, wait_id: &str) -> WaitResult<Option<Value>> {
        self.with(|store| store.get(agent_id, wait_id))
    }

    /// `open(input)`: the id first, then the time, as the TS store makes them.
    fn open(&self, input: &OpenWaitInput) -> WaitResult<Value> {
        let host = alive(&self.0)?;
        let clock = &host.threads().clock;
        let wait_id = clock.uuid();
        let now = clock.now_iso();
        let open = OpenWait {
            agent_id: &input.agent_id,
            request_message_id: &input.request_message_id,
            request_text: &input.request_text,
            note: &input.note,
            routine_id: input.routine_id.as_deref(),
        };
        match self.with(|store| store.open(&open, &wait_id, &now, AGENT_WAIT_LIMIT))? {
            OpenOutcome::Opened(wait) => Ok(wait),
            OpenOutcome::Limit => Err(WaitError::Limit(text_with(
                "error.backend.agentWaitLimit",
                &[("count", Param::Number(AGENT_WAIT_LIMIT as f64))],
            ))),
        }
    }

    fn count(&self, agent_id: &str) -> WaitResult<i64> {
        self.with(|store| store.count(agent_id))
    }

    fn count_by_agent(&self) -> WaitResult<Vec<(String, i64)>> {
        self.with(|store| store.count_by_agent())
    }

    fn delete(&self, agent_id: &str, wait_id: &str) -> WaitResult<bool> {
        self.with(|store| store.delete(agent_id, wait_id))
    }

    fn for_routine_run(&self, agent_id: &str, routine_id: &str) -> WaitResult<Vec<Value>> {
        self.with(|store| store.for_routine_run(agent_id, routine_id))
    }

    fn mark_woken(&self, agent_id: &str, wait_ids: &[String], delivery_id: &str) -> WaitResult<()> {
        let now = alive(&self.0)?.threads().clock.now_iso();
        self.with(|store| store.mark_woken(agent_id, wait_ids, delivery_id, &now))
    }

    fn woken_by(&self, delivery_id: &str) -> WaitResult<Vec<Value>> {
        self.with(|store| store.woken_by(delivery_id))
    }
}

/// The parts of `MailboxStore` that the waits read.
struct HostWaitMailbox(Weak<AgentHost>);

impl WaitMailbox for HostWaitMailbox {
    fn delivery_status(&self, delivery_id: &str) -> WaitResult<Option<String>> {
        let host = alive(&self.0)?;
        Ok(deps::get_delivery(&host, delivery_id).map_err(other)?.map(|context| {
            context
                .get("delivery")
                .and_then(|delivery| delivery.get("status"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        }))
    }

    fn task_id_for_delivery(&self, delivery_id: &str) -> WaitResult<Option<String>> {
        deps::task_id_for_delivery(&alive(&self.0)?, delivery_id).map_err(other)
    }

    fn find_deliveries_by_turn(&self, agent_id: &str, turn_id: &str) -> WaitResult<Vec<DeliveryRef>> {
        let contexts = deps::find_deliveries_by_turn(&alive(&self.0)?, agent_id, turn_id).map_err(other)?;
        Ok(contexts
            .iter()
            .map(|context| {
                let delivery = context.get("delivery").unwrap_or(&Value::Null);
                let field = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
                DeliveryRef {
                    id: field(delivery, "id"),
                    text: field(delivery, "text"),
                    sender_kind: field(delivery.get("sender").unwrap_or(&Value::Null), "kind"),
                }
            })
            .collect())
    }
}

/// `AgentWaitsHooks` of `AgentService`.
struct HostWaitsHooks(Weak<AgentHost>);

impl WaitsHooks for HostWaitsHooks {
    fn emit_waits_changed(&self, snapshot: &Value) {
        if let Some(host) = self.0.upgrade() {
            host.emit(json!({ "type": "waits-changed", "snapshot": snapshot }));
        }
    }

    /// `this.#routines.getRecord(agentId, routineId) !== null`.
    fn owns_routine(&self, agent_id: &str, routine_id: &str) -> bool {
        self.0.upgrade().is_some_and(|host| deps::owns_routine(&host, agent_id, routine_id))
    }

    /// `this.#routines.listRecordsFor(agentId).length > 0`.
    fn has_routine(&self, agent_id: &str) -> bool {
        self.0.upgrade().is_some_and(|host| deps::has_routine(&host, agent_id))
    }

    /// `this.#conversation.requireKnownAgent(agentId)`: one of `listAgents()`.
    fn require_known_agent(&self, agent_id: &str) -> Result<(), String> {
        let host = self.0.upgrade().ok_or_else(|| STOPPED.to_string())?;
        if deps::visible_agent_ids(&host).map_err(|error| error.message)?.iter().any(|id| id == agent_id) {
            return Ok(());
        }
        Err(text_with("error.agent.unknown", &[("id", Param::Text(agent_id))]))
    }

    /// `this.#tasks.isSideThread(agentId, taskId)`.
    fn is_side_thread(&self, agent_id: &str, task_id: &str) -> bool {
        let Some(host) = self.0.upgrade() else {
            return false;
        };
        tasks::is_side_thread(&host, agent_id, task_id).unwrap_or_else(|error| {
            tracing::warn!(agent_id, task_id, error = %error.message, "Could not read a side thread of a wait.");
            false
        })
    }
}

/// The `AgentWaits` of the host.
fn waits(host: &Arc<AgentHost>) -> AgentWaits {
    let weak = Arc::downgrade(host);
    AgentWaits::new(
        Arc::new(HostWaitStore(weak.clone())),
        Arc::new(HostWaitMailbox(weak.clone())),
        Arc::new(HostWaitsHooks(weak)),
    )
}

/// An error of the class as the TS caller sees it (`AgentWaitError` and `AgentWaitLimitError` are plain `Error`s).
fn failed(error: WaitError) -> AgentError {
    AgentError::new(error.message())
}

/// `listWaits(agentId)`: `AgentWaitsSnapshot`.
pub fn list(host: &Arc<AgentHost>, agent_id: &str) -> AgentResult<Value> {
    waits(host).list(agent_id).map_err(failed)
}

/// `cancelWait(agentId, waitId)`.
pub fn cancel(host: &Arc<AgentHost>, agent_id: &str, wait_id: &str) -> AgentResult<()> {
    waits(host).cancel(agent_id, wait_id).map_err(failed)
}

/// `sideThreadOfWait(agentId, waitId)`.
pub fn side_thread_of_wait(host: &Arc<AgentHost>, agent_id: &str, wait_id: &str) -> AgentResult<Option<String>> {
    waits(host).side_thread_of_wait(agent_id, wait_id).map_err(failed)
}

/// `wakeForRun(run, deliveryId, waitId, runTaskId)`.
pub fn wake_for_run(
    host: &Arc<AgentHost>,
    agent_id: &str,
    routine_id: &str,
    delivery_id: &str,
    wait_id: Option<&str>,
    run_task_id: Option<&str>,
) -> AgentResult<RequestChats> {
    waits(host)
        .wake_for_run(WakeRun { agent_id, routine_id }, delivery_id, wait_id, run_task_id)
        .map_err(failed)
}

/// `markWoken(agentId, waitIds, deliveryId)`.
pub fn mark_woken(host: &Arc<AgentHost>, agent_id: &str, wait_ids: &[String], delivery_id: &str) -> AgentResult<()> {
    waits(host).mark_woken(agent_id, wait_ids, delivery_id).map_err(failed)
}

/// `countByAgent()`.
pub fn count_by_agent(host: &Arc<AgentHost>) -> AgentResult<Vec<(String, i64)>> {
    waits(host).count_by_agent().map_err(failed)
}

/// `wokenBy(deliveryId)`.
pub fn woken_by(host: &Arc<AgentHost>, delivery_id: &str) -> AgentResult<Vec<Value>> {
    waits(host).woken_by(delivery_id).map_err(failed)
}

/// The answer of a tool (`codeBotToolResult` / `codeBotToolFailure`).
fn tool_answer(answer: ToolAnswer) -> Value {
    json!({ "success": answer.success, "contentItems": [{ "type": "inputText", "text": answer.text }] })
}

/// `handleTool(params, caller)`: `await_event`, `close_wait` and `list_waits`; None for another tool.
pub fn handle_tool(
    host: &Arc<AgentHost>,
    params: &Value,
    agent_id: &str,
    in_execution_thread: bool,
) -> AgentResult<Option<Value>> {
    let call = ToolCall {
        tool: params.get("tool").and_then(Value::as_str).unwrap_or_default(),
        turn_id: params.get("turnId").and_then(Value::as_str).unwrap_or_default(),
        arguments: params.get("arguments"),
    };
    let caller = WaitCaller { agent_id, in_execution_thread };
    Ok(waits(host).handle_tool(&call, &caller).map_err(failed)?.map(tool_answer))
}

/// The `hasOpenWait` hook of the turn engine: a wait of the agent asked by one of the deliveries, or woken by one.
pub fn has_open_wait(host: &Arc<AgentHost>, agent_id: &str, delivery_ids: &[String]) -> AgentResult<bool> {
    let snapshot = list(host, agent_id)?;
    let has = |wait: &Value, key: &str| {
        wait.get(key).and_then(Value::as_str).is_some_and(|id| delivery_ids.iter().any(|delivery| delivery == id))
    };
    Ok(snapshot
        .get("waits")
        .and_then(Value::as_array)
        .is_some_and(|waits| waits.iter().any(|wait| has(wait, "requestMessageId") || has(wait, "wakeDeliveryId"))))
}

/// `parseCancelAgentWait(value)`.
fn parse_cancel(value: &Value) -> AgentResult<(String, String)> {
    let object = value.as_object().ok_or_else(|| AgentError::invalid("Invalid wait cancellation request."))?;
    Ok((
        require_string(object.get("agentId"), "agentId", IDENTIFIER_LIMIT)?,
        require_string(object.get("waitId"), "waitId", IDENTIFIER_LIMIT)?,
    ))
}

fn channel<T: Send + 'static>(
    registry: &mut Registry,
    host: &Arc<AgentHost>,
    method: &'static str,
    decode: fn(&Value) -> AgentResult<T>,
    work: fn(&Arc<AgentHost>, T) -> AgentResult<Value>,
) {
    let host = Arc::clone(host);
    registry.register(method, move |call| {
        let host = Arc::clone(&host);
        async move {
            host.remember(&call);
            let payload = scoped_payload(&call.params)?;
            let input = decode(&payload)?;
            let value = host.run(move |host| async move { work(&host, input) }).await??;
            Ok(value)
        }
    });
}

pub fn register(registry: &mut Registry, host: &Arc<AgentHost>) {
    channel(registry, host, LIST_WAITS, agent_id, |host, agent_id| list(host, &agent_id));
    channel(registry, host, CANCEL_WAIT, parse_cancel, |host, (agent_id, wait_id)| {
        cancel(host, &agent_id, &wait_id).map(|()| Value::Null)
    });
}
