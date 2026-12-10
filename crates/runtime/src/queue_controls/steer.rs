//! `QueueControls.steer` (`src/backend/agent/queue-controls.ts`): sends a queued message into the running turn with
//! `turn/steer`, after the checks (the turn is still the expected one, the message is still queued, the endpoint still
//! serves the model, the provider steers turns), and moves the message into the chat when the provider joined it to the
//! turn.
//!
//! Built against [`SteerPorts`] (one method per TS call, in the same order; replayed by `tests/queue_steer.rs` against
//! `tests/fixtures/queue-steer.json`, recorded from the real class). The pure helpers that the TS module imports and
//! that are ported (or replayed) elsewhere are ports here: `deliveryPromptInput` (`delivery.rs`), `agentSteersTurns` and
//! `promptMessage`. `quietTeammateTurnDelivery` is here, with its two lazy mailbox reads. `steerNoteFor` is `queues.rs`.
//!
//! The live chat snapshot is reached by (agent id, thread id): the TS edits one live object, so the owner of the
//! snapshot does the edits (`push_steered_message`, `sync_snapshot_mailbox`, `sync_delivery_message`, `emit_snapshot`).
use super::QueueControlsPorts;
use crate::attention_prompts::text as source_text;
use crate::queues::steer_note_for;
use serde_json::{Map, Value, json};

/// `QueueOperationFailed` of `steer`: the message of the cause, and whether the cause is a `SteerUnsupportedError`
/// (the team API answers it with 409).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteerFailure {
    pub message: String,
    pub unsupported: bool,
}

impl SteerFailure {
    fn failed(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            unsupported: false,
        }
    }
    fn unsupported(message: String) -> Self {
        Self {
            message,
            unsupported: true,
        }
    }
}

/// What `steer` asks of the runtime beyond [`QueueControlsPorts`].
pub trait SteerPorts: QueueControlsPorts {
    /// `store.existing(agentId)`: the agent summary (`{ id, provider, model, threadId, ... }`).
    fn store_existing(&mut self, agent_id: &str) -> Result<Value, String>;
    /// `providers.requireReadyClientForAgent(agent)`: the client (`{ name, provider }`); an error is the throw.
    fn require_ready_client(&mut self, agent: &Value) -> Result<Value, String>;
    /// `hooks.taskThreadId(deliveryId)`.
    fn task_thread_id(&mut self, delivery_id: &str) -> Option<String>;
    /// `conversation.routineSession(agentId, publicThreadId)`.
    fn routine_session(&mut self, agent_id: &str, public_thread_id: &str) -> Option<String>;
    /// `store.database.activeProviderSession(taskThreadId, provider)?.externalSessionId`.
    fn task_session(&mut self, task_thread_id: &str, provider: &str) -> Option<String>;
    /// `store.activeProviderSession(agentId)?.externalSessionId`.
    fn agent_session(&mut self, agent_id: &str) -> Option<String>;
    /// `conversation.ensureSnapshot(agentId, threadId)`.
    fn ensure_snapshot(&mut self, agent_id: &str, thread_id: Option<&str>) -> Value;
    /// `drain.modelForTurn(agentId, turnId)`.
    fn model_for_turn(&mut self, agent_id: &str, turn_id: &str) -> Option<String>;
    /// `providers.configRevision(client)`.
    fn config_revision(&mut self, client: &Value) -> Value;
    /// `endpoints.servesClient(model, provider, revision)`.
    fn serves_client(&mut self, model: &str, provider: &str, revision: &Value) -> bool;
    /// `mailbox.markSteerFallback(deliveryId, reason)`.
    fn mark_steer_fallback(&mut self, delivery_id: &str, reason: &str) -> Result<(), String>;
    /// `endpoints.available()`.
    fn endpoints_available(&mut self) -> Value;
    /// `agentSteersTurns({ provider, model }, models)`.
    fn agent_steers_turns(&mut self, runtime: &Value, models: &Value) -> bool;
    /// `mailbox.markSteering(deliveryId, turnId)`.
    fn mark_steering(&mut self, delivery_id: &str, turn_id: &str) -> Result<(), String>;
    /// `routines.runForDelivery(deliveryId)`.
    fn run_for_delivery(&mut self, delivery_id: &str) -> Value;
    /// `mailbox.findDeliveriesByTurn(agentId, turnId)`: the delivery contexts (`{ delivery, ... }`).
    fn find_deliveries_by_turn(&mut self, agent_id: &str, turn_id: &str) -> Vec<Value>;
    /// `mailbox.hasOwnReplyFrom(requestId)`.
    fn has_own_reply_from(&mut self, request_id: &str) -> bool;
    /// `store.list()`.
    fn store_list(&mut self) -> Vec<Value>;
    /// `routines.linkedRunForDelivery(deliveryId)`.
    fn linked_run_for_delivery(&mut self, delivery_id: &str) -> Value;
    /// `routines.skippedBefore(run)`.
    fn skipped_before(&mut self, run: &Value) -> Value;
    /// `routines.workflowRunSource(deliveryId)`.
    fn workflow_run_source(&mut self, delivery_id: &str) -> Value;
    /// `routines.wokenWaits(deliveryId)`.
    fn woken_waits(&mut self, delivery_id: &str) -> Value;
    /// `routines.continuesWait(deliveryId)`.
    fn continues_wait(&mut self, delivery_id: &str) -> bool;
    /// `routines.timezoneForDelivery(deliveryId)`.
    fn timezone_for_delivery(&mut self, delivery_id: &str) -> Value;
    /// `drain.answeredRoutine(delivery)`.
    fn answered_routine(&mut self, delivery: &Value) -> Value;
    /// `mailbox.followsUpOwnAnswer(delivery)`.
    fn follows_up_own_answer(&mut self, delivery: &Value) -> bool;
    /// `drain.taskReport(context)`.
    fn task_report(&mut self, context: &Value) -> Value;
    /// `drain.taskReportWaiting(context)`.
    fn task_report_waiting(&mut self, context: &Value) -> Value;
    /// `hooks.tagReferences(agentId, threadId)`.
    fn tag_references(&mut self, agent_id: &str, thread_id: Option<&str>) -> Value;
    /// `hooks.liveVoiceRelayed(deliveryId)`.
    fn live_voice_relayed(&mut self, delivery_id: &str) -> Value;
    /// `hooks.fromChrome(deliveryId)`.
    fn comes_from_chrome(&mut self, delivery_id: &str) -> bool;
    /// `deliveryPromptInput(context, options)` (`options.agentNames` as an object of id to name).
    fn delivery_prompt_input(&mut self, context: &Value, options: &Value) -> Vec<Value>;
    /// `client.request("turn/steer", params, decodeRecordResponse)`.
    fn steer_request(&mut self, client: &Value, params: &Value) -> Result<Value, String>;
    /// `mailbox.restoreUnsteered(deliveryId, turnId)`.
    fn restore_unsteered(&mut self, delivery_id: &str, turn_id: &str) -> Result<(), String>;
    /// `mailboxSync.syncMailboxMessages(snapshot)` on the live snapshot of (agent, thread).
    fn sync_snapshot_mailbox(&mut self, agent_id: &str, thread_id: Option<&str>);
    /// `mailbox.markRunning(deliveryId, turnId)`.
    fn mark_running(&mut self, delivery_id: &str, turn_id: &str) -> Result<(), String>;
    /// `conversation.isExecutionThread(threadId)`.
    fn is_execution_thread(&mut self, thread_id: &Value) -> bool;
    /// `promptMessage(context, delivery)`.
    fn prompt_message(&mut self, context: &Value, delivery: &Value) -> Value;
    /// Pushes the message into the live snapshot of (agent, thread).
    fn push_steered_message(&mut self, agent_id: &str, thread_id: Option<&str>, message: &Value);
    /// `mailboxSync.syncDeliveryMessage(snapshot, deliveryId)` on the live snapshot of (agent, thread).
    fn sync_delivery_message(&mut self, agent_id: &str, thread_id: Option<&str>, delivery_id: &str);
    /// `conversation.emitConversation(snapshot, reason?, details?)` of the live snapshot of (agent, thread).
    fn emit_snapshot(
        &mut self,
        agent_id: &str,
        thread_id: Option<&str>,
        reason: Option<&str>,
        details: Option<&Value>,
    );
}

/// `quietTeammateTurnDelivery(delivery, (request) => mailbox.hasOwnReplyFrom(request.id), mailbox.followsUpOwnAnswer)`:
/// the predicates of `quiet_runs.rs`, with the mailbox read only when the TS reads it.
fn quiet_turn_delivery(ports: &mut dyn SteerPorts, delivery: &Value) -> bool {
    let other_agent = string(&delivery["sender"], "kind") == Some("agent")
        && delivery["sender"].get("agentId") != delivery.get("recipientAgentId");
    let replies_to = delivery
        .get("replyToMessageId")
        .and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty());
    let expects_reply = delivery.get("expectsReply");
    if other_agent
        && expects_reply == Some(&Value::Bool(false))
        && (!replies_to || ports.follows_up_own_answer(delivery))
    {
        return true;
    }
    other_agent
        && expects_reply != Some(&Value::Bool(false))
        && !replies_to
        && ports.has_own_reply_from(string(delivery, "id").unwrap_or(""))
}

fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `agentNamesById(store.list())`, as an object (the TS map, in insertion order; a later id wins in place).
fn agent_names(agents: &[Value]) -> Value {
    let mut names = Map::new();
    for agent in agents {
        if let Some(id) = string(agent, "id") {
            names.insert(
                id.to_string(),
                agent.get("name").cloned().unwrap_or(Value::Null),
            );
        }
    }
    Value::Object(names)
}

/// `QueueControls.steer(input, busyModeSteer)`; `input` is `{ agentId, deliveryId, expectedTurnId }`.
pub fn steer(
    ports: &mut dyn SteerPorts,
    input: &Value,
    busy_mode_steer: bool,
) -> Result<(), SteerFailure> {
    let prepared = steer_prepare(ports, input, busy_mode_steer)?;
    let response = ports.steer_request(&prepared.client, &prepared.params);
    steer_finish(ports, prepared, response)
}

/// The state of a steer between the checks and the `turn/steer` request ([`steer_prepare`], [`steer_finish`]): a host
/// whose provider request is asynchronous runs the request between the two halves.
pub struct SteerPrepared {
    /// `providers.requireReadyClientForAgent(agent)`.
    pub client: Value,
    /// The `turn/steer` request parameters.
    pub params: Value,
    agent_id: String,
    delivery_id: String,
    turn_id: String,
    public_thread_id: Option<String>,
    context: Value,
}

/// `QueueControls.steer` up to the `turn/steer` request: the checks, the `markSteering` and the request parameters.
pub fn steer_prepare(
    ports: &mut dyn SteerPorts,
    input: &Value,
    busy_mode_steer: bool,
) -> Result<SteerPrepared, SteerFailure> {
    let agent_id_in = string(input, "agentId").unwrap_or("");
    let delivery_id = string(input, "deliveryId").unwrap_or("").to_string();
    let agent = ports
        .store_existing(agent_id_in)
        .map_err(SteerFailure::failed)?;
    let agent_id = string(&agent, "id").unwrap_or("").to_string();
    let provider = string(&agent, "provider").unwrap_or("").to_string();

    // The checks (`queueStep`).
    let client = ports
        .require_ready_client(&agent)
        .map_err(SteerFailure::failed)?;
    let task_thread_id = ports.task_thread_id(&delivery_id);
    let public_thread_id = task_thread_id
        .clone()
        .or_else(|| string(&agent, "threadId").map(str::to_string));
    let routine_session = match public_thread_id.as_deref() {
        Some(thread) if !thread.is_empty() => ports.routine_session(&agent_id, thread),
        _ => None,
    };
    let session = match &routine_session {
        Some(session) => Some(session.clone()),
        None => match &task_thread_id {
            Some(task) if !task.is_empty() => ports.task_session(task, &provider),
            _ => ports.agent_session(&agent_id),
        },
    };
    let snapshot = ports.ensure_snapshot(&agent_id, public_thread_id.as_deref());
    let active = snapshot
        .get("activeTurnId")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty());
    let expected = input.get("expectedTurnId");
    if session.as_deref().is_none_or(str::is_empty)
        || active.is_none()
        || active.map(|t| json!(t)).as_ref() != expected
    {
        return Err(SteerFailure::failed(source_text(
            "error.backend.steerTurnChanged",
        )));
    }
    let turn_id = active.unwrap_or("").to_string();
    if ports.has_channel_assignment(&delivery_id) {
        return Err(SteerFailure::failed(source_text(
            "error.backend.useChannelTaskControls",
        )));
    }
    let context = ports.get_delivery(&delivery_id);
    let context = match context {
        Some(context)
            if string(&context["delivery"], "recipientAgentId") == Some(agent_id.as_str())
                && string(&context["delivery"], "status") == Some("queued") =>
        {
            context
        }
        _ => {
            return Err(SteerFailure::failed(source_text(
                "error.backend.steerQueuedOnly",
            )));
        }
    };
    let turn_model = ports
        .model_for_turn(&agent_id, &turn_id)
        .or_else(|| string(&agent, "model").map(str::to_string))
        .unwrap_or_default();
    let revision = ports.config_revision(&client);
    if !ports.serves_client(
        &turn_model,
        string(&client, "provider").unwrap_or(""),
        &revision,
    ) {
        return Err(SteerFailure::failed(source_text(
            "error.agent.endpointRemoved",
        )));
    }

    if routine_session.is_some() {
        ports
            .mark_steer_fallback(&delivery_id, "steer-failed")
            .map_err(SteerFailure::failed)?;
        ports.emit_queue(&agent_id);
        return Err(SteerFailure::unsupported(source_text(
            "error.backend.steerRoutineRun",
        )));
    }
    let models = ports.endpoints_available();
    if !ports.agent_steers_turns(
        &json!({ "provider": provider, "model": turn_model }),
        &models,
    ) {
        ports
            .mark_steer_fallback(&delivery_id, "provider-unsupported")
            .map_err(SteerFailure::failed)?;
        ports.emit_queue(&agent_id);
        return Err(SteerFailure::unsupported(source_text(
            "error.backend.steerUnsupported",
        )));
    }
    ports
        .mark_steering(&delivery_id, &turn_id)
        .map_err(SteerFailure::failed)?;
    ports.emit_queue(&agent_id);
    let delivery = &context["delivery"];
    let sender_kind = string(&delivery["sender"], "kind").unwrap_or("");
    let note = steer_note_for(
        &provider,
        sender_kind,
        string(delivery, "text").unwrap_or(""),
    );
    let routine = sender_kind == "routine";
    let routine_run = if routine {
        Some(ports.run_for_delivery(&delivery_id)).filter(|run| !run.is_null())
    } else {
        None
    };
    let turn_deliveries: Vec<Value> = ports
        .find_deliveries_by_turn(&agent_id, &turn_id)
        .into_iter()
        .filter(|c| string(&c["delivery"], "id") != Some(delivery_id.as_str()))
        .collect();
    let steers_quiet_turn = !turn_deliveries.is_empty()
        && turn_deliveries
            .iter()
            .all(|c| quiet_turn_delivery(ports, &c["delivery"]));

    let mut options = Map::new();
    let agents = ports.store_list();
    options.insert("agentNames".into(), agent_names(&agents));
    options.insert("snapshot".into(), snapshot.clone());
    let run = match &routine_run {
        Some(run) => run.clone(),
        None => ports.linked_run_for_delivery(&delivery_id),
    };
    options.insert("routineRun".into(), run);
    options.insert(
        "skippedRoutineRuns".into(),
        match &routine_run {
            Some(run) => ports.skipped_before(run),
            None => Value::Null,
        },
    );
    options.insert(
        "workflowRunSource".into(),
        if routine {
            ports.workflow_run_source(&delivery_id)
        } else {
            Value::Null
        },
    );
    options.insert(
        "wokenWaits".into(),
        if routine {
            ports.woken_waits(&delivery_id)
        } else {
            json!([])
        },
    );
    options.insert(
        "continuesWait".into(),
        json!(routine && ports.continues_wait(&delivery_id)),
    );
    if routine {
        let zone = ports.timezone_for_delivery(&delivery_id);
        options.insert("routineTimezone".into(), zone);
    }
    let answered = ports.answered_routine(delivery);
    options.insert("answeredRoutine".into(), answered);
    let follows = ports.follows_up_own_answer(delivery);
    options.insert("followsUpOwnAnswer".into(), json!(follows));
    let report = ports.task_report(&context);
    options.insert("taskReport".into(), report);
    let waiting = ports.task_report_waiting(&context);
    options.insert("taskReportWaiting".into(), waiting);
    let tags = ports.tag_references(&agent_id, public_thread_id.as_deref());
    options.insert("tags".into(), tags);
    let voice = ports.live_voice_relayed(&delivery_id);
    options.insert("liveVoice".into(), voice);
    let chrome = ports.comes_from_chrome(&delivery_id);
    options.insert("fromChrome".into(), json!(chrome));
    options.insert("steerFramedAsUser".into(), json!(provider == "claude"));
    options.insert("steersQuietTurn".into(), json!(steers_quiet_turn));

    let mut params = Map::new();
    params.insert("threadId".into(), json!(session));
    params.insert("expectedTurnId".into(), json!(turn_id));
    params.insert("clientUserMessageId".into(), json!(delivery_id));
    if busy_mode_steer && provider == "claude" && sender_kind != "user" {
        params.insert("waitsForRunningTools".into(), json!(true));
    }
    let mut prompt: Vec<Value> = note
        .map(|text| json!({ "type": "text", "text": text }))
        .into_iter()
        .collect();
    prompt.extend(ports.delivery_prompt_input(&context, &Value::Object(options)));
    params.insert("input".into(), Value::Array(prompt));

    Ok(SteerPrepared {
        client,
        params: Value::Object(params),
        agent_id,
        delivery_id,
        turn_id,
        public_thread_id,
        context,
    })
}

/// `QueueControls.steer` after the `turn/steer` request: `response` is the request's answer (its error is the message
/// of the failure).
pub fn steer_finish(
    ports: &mut dyn SteerPorts,
    prepared: SteerPrepared,
    response: Result<Value, String>,
) -> Result<(), SteerFailure> {
    let SteerPrepared { agent_id, delivery_id, turn_id, public_thread_id, context, .. } = prepared;
    let delivery = &context["delivery"];
    if let Err(error) = response {
        ports
            .restore_unsteered(&delivery_id, &turn_id)
            .map_err(SteerFailure::failed)?;
        ports.ensure_snapshot(&agent_id, public_thread_id.as_deref());
        ports.sync_snapshot_mailbox(&agent_id, public_thread_id.as_deref());
        ports.emit_queue(&agent_id);
        ports.schedule_drain(&agent_id);
        return Err(SteerFailure::failed(error));
    }
    let steering = ports.get_delivery(&delivery_id);
    let joined = steering.as_ref().is_some_and(|c| {
        string(&c["delivery"], "status") == Some("starting")
            && string(&c["delivery"], "turnId") == Some(turn_id.as_str())
    });
    if joined {
        ports
            .mark_running(&delivery_id, &turn_id)
            .map_err(SteerFailure::failed)?;
    }
    let thread = public_thread_id.as_deref();
    let current = ports.ensure_snapshot(&agent_id, thread);
    if joined && ports.is_execution_thread(current.get("threadId").unwrap_or(&Value::Null)) {
        let present = current["messages"].as_array().is_some_and(|list| {
            list.iter()
                .any(|m| string(m, "id") == Some(delivery_id.as_str()))
        });
        if !present {
            let mut joined_delivery = delivery.clone();
            joined_delivery["turnId"] = json!(turn_id);
            let mut message = ports.prompt_message(&context, &joined_delivery);
            message["steered"] = json!(true);
            ports.push_steered_message(&agent_id, thread, &message);
            ports.sync_delivery_message(&agent_id, thread, &delivery_id);
        }
    }
    ports.sync_snapshot_mailbox(&agent_id, thread);
    ports.emit_queue(&agent_id);
    if joined {
        ports.emit_snapshot(
            &agent_id,
            thread,
            Some("queue.message-steered"),
            Some(&json!({ "deliveryId": delivery_id })),
        );
    } else {
        ports.emit_snapshot(&agent_id, thread, None, None);
    }
    Ok(())
}
