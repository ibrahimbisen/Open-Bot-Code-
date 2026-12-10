//! Stateful runtime service: Rust owns the `PlanContinuation` and `ContextBudget` instances (user decision, phase 4).
//!
//! `RuntimeService::call(method, params)` is the one entry for every `runtime:*` request. Params and results are
//! JSON with camelCase keys, like the TypeScript call sites. The service holds no timers and does no I/O: the
//! TypeScript side (later the tokio layer) arms the deadlines that `contextBudget.deadlineExpired` describes.
//!
//! State sits behind one `Mutex` that is never held across an `await` (every call is synchronous).
use crate::context_budget::*;
use crate::plan_continuation::*;
use crate::{prompts, usage_collection, usage_pricing};
use serde_json::{Value, json};
use std::sync::Mutex;

pub const INVALID_PARAMS: i64 = -32602;
pub const METHOD_NOT_FOUND: i64 = -32601;

#[derive(Debug, Clone, PartialEq)]
pub struct ServiceError {
    pub code: i64,
    pub message: String,
}

impl ServiceError {
    fn invalid(message: impl Into<String>) -> Self {
        Self { code: INVALID_PARAMS, message: message.into() }
    }
}

type Reply = Result<Value, ServiceError>;

/// Every method name this service answers (without the `runtime:` prefix handled by `call`).
pub const METHODS: &[&str] = &[
    "runtime:attention.planApprovalQuestion",
    "runtime:attention.promptQuestions",
    "runtime:attention.promptQuestionsProblem",
    "runtime:attention.validPromptQuestions",
    "runtime:attention.questionPromptText",
    "runtime:attention.promptResolution",
    "runtime:attention.commandText",
    "runtime:attention.elicitationFieldQuestions",
    "runtime:attention.mcpElicitationQuestions",
    "runtime:attention.declinedMcpElicitationText",
    "runtime:attention.codexAppNeedsAutoReview",
    "runtime:attention.mcpToolCallConsent",
    "runtime:attention.mcpElicitationResult",
    "runtime:attention.elicitationValue",
    "runtime:attention.secretElicitationField",
    "runtime:attention.dynamicPromptResult",
    "runtime:attention.detachedPromptResult",
    "runtime:attention.lateAnswerText",
    "runtime:attention.vaultLateAnswerText",
    "runtime:attention.expiredPromptResult",
    "runtime:attention.userMessagePromptResult",
    "runtime:attention.uiBlockPromptResult",
    "runtime:attention.apiKeyPromptResult",
    "runtime:attention.vaultPromptResult",
    "runtime:attention.browserTakeoverLateNotes",
    "runtime:attention.browserTakeoverResult",
    "runtime:attention.browserTakeoverWaitingResult",
    "runtime:attention.browserTakeoverReleasedResult",
    "runtime:attention.browserTakeoverExpiredResult",
    "runtime:attention.browserUserControlResult",
    "runtime:attention.browserTakeoverError",
    "runtime:attention.approvalPermissions",
    "runtime:attention.decodeSharedLocationAnswer",
    "runtime:attention.locationPromptResult",
    "runtime:attention.compactRuntimeQuestion",
    "runtime:attention.compactRuntimeApproval",
    "runtime:displayReferences.displayMessageReferences",
    "runtime:displayReferences.chatTagReferences",
    "runtime:planContinuation.init",
    "runtime:planContinuation.consider",
    "runtime:planContinuation.afterFinishCheck",
    "runtime:planContinuation.waitsForCheck",
    "runtime:planContinuation.afterFailedCompaction",
    "runtime:planContinuation.afterProviderExit",
    "runtime:planContinuation.claim",
    "runtime:planContinuation.cancel",
    "runtime:planContinuation.dispose",
    "runtime:contextBudget.updateBudget",
    "runtime:contextBudget.observeUsage",
    "runtime:contextBudget.observeCompaction",
    "runtime:contextBudget.abandonCompaction",
    "runtime:contextBudget.beginTurn",
    "runtime:contextBudget.retrying",
    "runtime:contextBudget.expectInput",
    "runtime:contextBudget.repeatsCompaction",
    "runtime:contextBudget.usedPercent",
    "runtime:contextBudget.contextInputCharacters",
    "runtime:contextBudget.reserve",
    "runtime:contextBudget.dropReservation",
    "runtime:contextBudget.claimTurn",
    "runtime:contextBudget.isCompactionTurn",
    "runtime:contextBudget.markCompacted",
    "runtime:contextBudget.finish",
    "runtime:contextBudget.deadlineExpired",
    "runtime:contextBudget.abandon",
    "runtime:contextBudget.replayUsageWhileCompacting",
    "runtime:contextBudget.forgetThread",
    "runtime:contextBudget.endThread",
    "runtime:contextBudget.forgetAgent",
    "runtime:contextBudget.heldThreads",
    "runtime:contextBudget.requested",
    "runtime:contextBudget.release",
    "runtime:contextBudget.countFailure",
    "runtime:contextBudget.rememberUsed",
    "runtime:contextBudget.clearHoldTurn",
    "runtime:contextBudget.rotated",
    "runtime:contextBudget.reset",
    "runtime:usage.estimateCost",
    "runtime:usage.inputPrice",
    "runtime:usage.collect",
    "runtime:text.waitsForUser",
    "runtime:text.promisesWork",
    "runtime:text.finishCheckPrompt",
    "runtime:text.finishCheckGap",
    "runtime:text.steerNote",
    "runtime:text.sectionTeammatesUpdate",
    "runtime:text.savedLoginsUpdate",
    "runtime:text.isTurnContextBlock",
    "runtime:text.withoutTurnContext",
    "runtime:text.teammatePrompts",
    "runtime:text.restartedResultInput",
    "runtime:text.combinedPromptInput",
    "runtime:text.taskReportFraming",
    "runtime:text.liveVoicePrompt",
    "runtime:text.skippedRoutineRunsNote",
    "runtime:text.messageIds",
    "runtime:text.visualReplyFileName",
    "runtime:text.toolGuidance",
    "runtime:text.deferredNote",
    "runtime:text.deliveryPromptInput",
    "runtime:text.developerInstructions",
    "runtime:text.toolCatalogNames",
    "runtime:queues.turnSlotsMayStart",
    "runtime:queues.steerNoteFor",
    "runtime:waits.wokenPromptText",
    "runtime:waits.wakeForRun",
    "runtime:waits.awaitEventResult",
    "runtime:waits.listResult",
    "runtime:waits.closeResult",
    "runtime:tasks.branchTitle",
    "runtime:tasks.taskReportText",
    "runtime:tasks.cutAnswer",
    "runtime:tasks.taskTitle",
    "runtime:tasks.startedTaskResult",
    "runtime:tasks.messagedTaskResult",
    "runtime:tasks.publicHold",
    "runtime:tasks.isStartedTask",
    "runtime:tasks.runPages",
    "runtime:tasks.branchFiles",
    "runtime:stepDetails.lineDiff",
    "runtime:stepDetails.addedLines",
    "runtime:stepDetails.stepInputParts",
    "runtime:stepDetails.stepDetail",
    "runtime:stepDetails.stepDetailBytes",
    "runtime:stepDetails.withinTurnBudget",
    "runtime:threadItems.toThreadItem",
    "runtime:threadItems.toolUsage",
    "runtime:threadItems.codeBotTool",
    "runtime:threadItems.toolTraceDetail",
    "runtime:threadItems.toolFailed",
    "runtime:threadItems.toolFailureText",
    "runtime:threadItems.toolResultText",
    "runtime:threadItems.toolCallName",
    "runtime:threadItems.isToolItem",
    "runtime:threadItems.toolProgressText",
    "runtime:threadItems.toolActivity",
    "runtime:threadItems.traceStepFacts",
    "runtime:threadItems.mergeTraceTargets",
    "runtime:toolCatalog.toolHidden",
    "runtime:toolCatalog.toolCatalogNames",
    "runtime:toolCatalog.visibleToolDefinitions",
    "runtime:toolCatalog.visibleDynamicTools",
    "runtime:toolCatalog.withCatalogTools",
    "runtime:toolCatalog.withChannelTools",
    "runtime:toolCatalog.claudeBridgedToolName",
    "runtime:toolCatalog.browserToolsPrimer",
    "runtime:toolCatalog.discoverTools",
    "runtime:toolCatalog.givesBrowserSchemas",
    "runtime:toolCatalog.deferredCallArgumentsError",
    "runtime:toolCatalog.resolveDeferredTool",
    "runtime:toolCatalog.deferredNullValueError",
    "runtime:toolCatalog.deferredCall",
    "runtime:toolCatalog.namesInSearch",
    "runtime:toolCatalog.mayNameMcpTool",
    "runtime:conversationOrder.sort",
    "runtime:providerErrors.isNonActionableCodexWarning",
    "runtime:providerErrors.refusedSessionFailure",
    "runtime:providerErrors.classifyFailure",
    "runtime:providerErrors.isArchivedThreadError",
    "runtime:providerErrors.isCodexMissingRollout",
    "runtime:providerErrors.isCodexRolloutPending",
    "runtime:providerErrors.isCodexCompactionRefusal",
    "runtime:providerErrors.isCodexThreadInUse",
    "runtime:providerErrors.isMissingProviderSessionError",
    "runtime:providerErrors.isRequestTimeout",
    "runtime:scheduler.routineStatusForDelivery",
    "runtime:scheduler.failedRunReason",
    "runtime:scheduler.runEventItemType",
    "runtime:scheduler.eventItemType",
    "runtime:scheduler.queuedRunReason",
    "runtime:scheduler.waitWakeKey",
    "runtime:scheduler.skippedRuns",
    "runtime:scheduler.idempotencyKey",
    "runtime:memory.memoryReviewPrompt",
    "runtime:memory.acceptedSuggestion",
    "runtime:memory.chatTranscript",
    "runtime:memory.workSteps",
    "runtime:quietRuns.isNoUpdateToolCall",
    "runtime:quietRuns.quietRoutineRun",
    "runtime:quietRuns.quietTeammateDelivery",
    "runtime:quietRuns.answeredRequestId",
    "runtime:quietRuns.teammateRequest",
    "runtime:quietRuns.quietTeammateTurnDelivery",
    "runtime:quietRuns.isNoUpdateAnswer",
    "runtime:quietRuns.isTextAnswer",
    "runtime:quietRuns.keptQuietAnswer",
    "runtime:quietRuns.settleQuietRoutineTurn",
    "runtime:quietRuns.settleQuietChannelTurn",
    "runtime:quietRuns.writesNoAnswer",
    "runtime:quietRuns.quietRunStepsMessage",
    "runtime:schemas.compact",
    "runtime:schemas.withSchemaTypes",
    "runtime:schemas.nullStructuredItemPaths",
    "runtime:redaction.registerSecretValues",
    "runtime:redaction.registerPublicValues",
    "runtime:redaction.redactText",
    "runtime:redaction.redactSecrets",
    "runtime:redaction.containsSecret",
    "runtime:redaction.redactPostText",
    "runtime:redaction.redactValue",
    "runtime:redaction.toSecretSafeValue",
    "runtime:stepLabels.stepLabel",
    "runtime:startRetry.schedule",
    "runtime:startRetry.waiting",
    "runtime:startRetry.agentWaits",
    "runtime:startRetry.providerResumed",
    "runtime:startRetry.forget",
    "runtime:startRetry.forgetAgent",
    "runtime:startRetry.dispose",
    "runtime:startRetry.advance",
    "runtime:usageLimitGate.failed",
    "runtime:usageLimitGate.notOffered",
    "runtime:usageLimitGate.reached",
    "runtime:usageLimitGate.completed",
    "runtime:usageLimitGate.accountReset",
    "runtime:usageLimitGate.credentialChanged",
    "runtime:usageLimitGate.retry",
    "runtime:usageLimitGate.chosen",
    "runtime:usageLimitGate.tryStarted",
    "runtime:usageLimitGate.returnConfirmed",
    "runtime:usageLimitGate.advance",
    "runtime:usageLimitGate.readDone",
    "runtime:usageLimitGate.dispose",
    "runtime:usageLimitGate.mayDrain",
    "runtime:usageLimitGate.passesOver",
    "runtime:usageLimitGate.mayTry",
    "runtime:usageLimitGate.isLimited",
    "runtime:usageLimitGate.returnPending",
    "runtime:usageLimitGate.isFailed",
    "runtime:usageLimitGate.isSpent",
    "runtime:usageLimitGate.failureKey",
    "runtime:usageLimitGate.backupWaitEnd",
    "runtime:usageLimitGate.limitedAgents",
    "runtime:usageLimitGate.limitedModels",
    "runtime:usageLimitGate.failedModels",
];

pub struct RuntimeService {
    state: Mutex<State>,
}

struct State {
    plan: PlanContinuation,
    budget: ContextBudget,
    gate: crate::usage_limit_gate::UsageLimitGate,
    start_retry: crate::start_retry::RoutineStartRetry,
    redactor: crate::redaction::Redactor,
    /// The limit `planContinuation.init` set (the turn engine's `planContinuation.limit` port reads it).
    plan_limit: i64,
    /// See [`RuntimeService::remember_consider`].
    consider_memo: Option<(String, Value)>,
}

impl Default for RuntimeService {
    fn default() -> Self {
        Self::new()
    }
}

fn str_of<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str)
}

fn req<'a>(p: &'a Value, key: &str) -> Result<&'a str, ServiceError> {
    str_of(p, key).ok_or_else(|| ServiceError::invalid(format!("Missing string parameter {key}.")))
}

fn num(p: &Value, key: &str) -> Option<f64> {
    p.get(key).and_then(Value::as_f64)
}

fn flag(p: &Value, key: &str) -> bool {
    p.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn plan_of(p: &Value, key: &str) -> Result<Option<Plan>, ServiceError> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(v.clone()).map(Some).map_err(|e| ServiceError::invalid(format!("Bad {key}: {e}"))),
    }
}

fn ids_of(p: &Value, key: &str) -> Vec<String> {
    p.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn to_json<T: serde::Serialize>(v: Option<T>) -> Value {
    v.map_or(Value::Null, |x| serde_json::to_value(x).unwrap_or(Value::Null))
}

fn caps_of(p: &Value) -> Option<ClientCaps> {
    let client = p.get("client")?;
    let mode = match client.get("mode")?.as_str()? {
        "events" => CompactionMode::Events,
        "request" => CompactionMode::Request,
        "handoff" => CompactionMode::Handoff,
        "native" => CompactionMode::Native,
        _ => CompactionMode::None,
    };
    Some(ClientCaps { mode, compacts_on_demand: flag(client, "compactsOnDemand") })
}

fn status_of(p: &Value, key: &str) -> Result<CompactionStatus, ServiceError> {
    match req(p, key)? {
        "running" => Ok(CompactionStatus::Running),
        "completed" => Ok(CompactionStatus::Completed),
        "failed" => Ok(CompactionStatus::Failed),
        other => Err(ServiceError::invalid(format!("Unknown compaction status {other}."))),
    }
}

fn usage_of(p: &Value) -> Result<UsageDisplay, ServiceError> {
    Ok(UsageDisplay {
        used_tokens: num(p, "usedTokens").ok_or_else(|| ServiceError::invalid("Missing usedTokens."))?,
        window_tokens: num(p, "windowTokens").ok_or_else(|| ServiceError::invalid("Missing windowTokens."))?,
        native_managed: flag(p, "nativeManaged"),
        auto_compact_at: num(p, "autoCompactAt"),
        estimated: flag(p, "estimated"),
    })
}

fn phase_name(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => "idle",
        Phase::Requested => "requested",
        Phase::Running => "running",
        Phase::Stopping => "stopping",
    }
}

impl RuntimeService {
    pub fn new() -> Self {
        Self { state: Mutex::new(State { plan: PlanContinuation::new(AGENT_SERVICE_CONTINUATION_LIMIT), budget: ContextBudget::new(), gate: crate::usage_limit_gate::UsageLimitGate::new(), start_retry: crate::start_retry::RoutineStartRetry::new(), redactor: crate::redaction::Redactor::new(), plan_limit: AGENT_SERVICE_CONTINUATION_LIMIT, consider_memo: None }) }
    }

    /// The plan continuation limit (`PlanContinuationPort.limit`).
    pub fn plan_limit(&self) -> i64 {
        self.lock().plan_limit
    }

    /// The Rust turn engine answered `planContinuation.consider` with `result`, then handed the turn to the
    /// TypeScript loop (an `Unsupported` branch). That loop repeats the same `consider` through `rustPlanContinuation`;
    /// a second real call would count the continuation twice. The next `consider` for the same lane and deliveries
    /// gets `result` back without touching the chains; any other `consider` drops the memo.
    pub fn remember_consider(&self, input: &Value, result: Value) {
        self.lock().consider_memo = Some((consider_key(input), result));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Run one `runtime:*` request. `method` may include the `runtime:` prefix.
    pub fn call(&self, method: &str, params: &Value) -> Reply {
        let method = method.strip_prefix("runtime:").unwrap_or(method);
        let Some((group, name)) = method.split_once('.') else {
            return Err(ServiceError { code: METHOD_NOT_FOUND, message: format!("No such method: runtime:{method}") });
        };
        let mut state = self.lock();
        if matches!(group, "stepDetails" | "threadItems" | "stepLabels" | "displayReferences") {
            crate::redaction::absorb_process_registry(&mut state.redactor);
        }
        let reply = match group {
            "planContinuation" => {
                let state = &mut *state;
                if name == "init" {
                    state.plan_limit = params.get("limit").and_then(Value::as_i64).unwrap_or(AGENT_SERVICE_CONTINUATION_LIMIT);
                }
                match state.consider_memo.take() {
                    Some((key, result)) if name == "consider" && key == consider_key(params) => Some(Ok(result)),
                    Some(memo) if !matches!(name, "consider" | "init" | "dispose") => {
                        state.consider_memo = Some(memo);
                        plan_call(&mut state.plan, name, params)
                    }
                    _ => plan_call(&mut state.plan, name, params),
                }
            }
            "contextBudget" => budget_call(&mut state.budget, name, params),
            "usage" => usage_call(name, params),
            "quietRuns" => crate::quiet_runs::call(name, params),
            "memory" => crate::memory_review::call(name, params),
            "conversationOrder" => crate::conversation_order::call(name, params),
            "providerErrors" => crate::provider_errors::call(name, params),
            "toolCatalog" => crate::tool_catalog::call(name, params),
            "stepDetails" => crate::step_details::call(&state.redactor, name, params),
            "threadItems" => crate::thread_items::call(&state.redactor, name, params),
            "scheduler" => crate::routine_scheduler::call(name, params).or_else(|| crate::routine_ops::call(name, params)),
            "schemas" => crate::schemas::call(name, params),
            "redaction" => crate::redaction::call(&mut state.redactor, name, params),
            "stepLabels" => crate::step_labels::call(&state.redactor, name, params),
            "startRetry" => crate::start_retry::call(&mut state.start_retry, name, params),
            "usageLimitGate" => crate::usage_limit_gate::call(&mut state.gate, name, params),
            "queues" => crate::queues::call(name, params),
            "waits" => crate::waits::call(name, params),
            "tasks" => crate::tasks::call(name, params),
            "attention" => crate::attention_prompts::call(name, params),
            "displayReferences" => crate::display_references::call(&state.redactor, name, params),
            "text" => prompts::call(name, params).or_else(|| crate::delivery::call(name, params)).or_else(|| crate::developer::call(name, params)),
            _ => None,
        };
        reply.unwrap_or_else(|| Err(ServiceError { code: METHOD_NOT_FOUND, message: format!("No such method: runtime:{method}") }))
    }
}

/// Lane and deliveries of a `consider` input: what identifies "the same consider" across the two loops.
fn consider_key(input: &Value) -> String {
    let mut ids = ids_of(input, "deliveryIds");
    ids.sort();
    json!([str_of(input, "agentId"), str_of(input, "taskId"), ids]).to_string()
}

fn plan_call(pc: &mut PlanContinuation, name: &str, p: &Value) -> Option<Reply> {
    let agent = str_of(p, "agentId").unwrap_or("");
    let task = str_of(p, "taskId");
    let out: Reply = (|| match name {
        "init" => {
            let limit = p.get("limit").and_then(Value::as_i64).unwrap_or(AGENT_SERVICE_CONTINUATION_LIMIT);
            *pc = PlanContinuation::new(limit);
            Ok(Value::Null)
        }
        "consider" => {
            let delivery = ids_of(p, "deliveryIds");
            let (plan, earlier) = (plan_of(p, "plan")?, plan_of(p, "earlierPlan")?);
            let finish_check = match str_of(p, "finishCheck") {
                Some("no") => Some(FinishCheckMode::No),
                Some("allowed") => Some(FinishCheckMode::Allowed),
                Some("only") => Some(FinishCheckMode::Only),
                _ => None,
            };
            Ok(to_json(pc.consider(&ConsiderInput {
                agent_id: agent,
                task_id: task,
                delivery_ids: &delivery,
                plan: plan.as_ref(),
                earlier_plan: earlier.as_ref(),
                answer: str_of(p, "answer"),
                finish_check,
                next_step: p.get("nextStep").and_then(Value::as_bool),
            })))
        }
        "afterFinishCheck" => Ok(to_json(pc.after_finish_check(agent, task, req(p, "gap")?))),
        "waitsForCheck" => Ok(Value::Bool(pc.waits_for_check(agent, task))),
        "afterFailedCompaction" | "afterProviderExit" => {
            let delivery = ids_of(p, "deliveryIds");
            let (plan, earlier) = (plan_of(p, "plan")?, plan_of(p, "earlierPlan")?);
            let input = FailureInput { agent_id: agent, task_id: task, delivery_ids: &delivery, plan: plan.as_ref(), earlier_plan: earlier.as_ref() };
            Ok(to_json(if name == "afterFailedCompaction" { pc.after_failed_compaction(&input) } else { pc.after_provider_exit(&input) }))
        }
        "claim" => Ok(to_json(pc.claim(agent, task, req(p, "deliveryId")?, flag(p, "othersQueued")))),
        "cancel" => {
            // Key `taskId` present (even null): one lane. Absent: every lane of the agent.
            if p.get("taskId").is_some() {
                pc.cancel(agent, Some(task));
            } else {
                pc.cancel(agent, None);
            }
            Ok(Value::Null)
        }
        "dispose" => {
            pc.dispose();
            Ok(Value::Null)
        }
        _ => Err(ServiceError { code: METHOD_NOT_FOUND, message: String::new() }),
    })();
    match out {
        Err(e) if e.code == METHOD_NOT_FOUND && e.message.is_empty() => None,
        other => Some(other),
    }
}

/// Reply of a budget call: `{ "result": ..., "errors": [codes emitted by this call] }`.
fn budget_call(cb: &mut ContextBudget, name: &str, p: &Value) -> Option<Reply> {
    let agent = str_of(p, "agentId").unwrap_or("");
    let thread = str_of(p, "threadId").unwrap_or("");
    let result: Reply = (|| match name {
        "updateBudget" => {
            cb.update_budget(thread, num(p, "usedTokens"), num(p, "contextWindow"));
            Ok(Value::Null)
        }
        "observeUsage" => {
            cb.observe_usage(thread, usage_of(p)?);
            Ok(Value::Null)
        }
        "observeCompaction" => {
            let comparison = if str_of(p, "comparison") == Some("none") { TokenComparison::None } else { TokenComparison::Context };
            cb.observe_compaction(thread, status_of(p, "status")?, comparison);
            Ok(Value::Null)
        }
        "abandonCompaction" => {
            cb.abandon_compaction(thread);
            Ok(Value::Null)
        }
        "beginTurn" => {
            cb.begin_turn(thread);
            Ok(Value::Null)
        }
        "retrying" => Ok(Value::Bool(cb.retrying(thread))),
        "expectInput" => {
            cb.expect_input(thread, num(p, "characters").unwrap_or(0.0));
            Ok(Value::Null)
        }
        "repeatsCompaction" => Ok(Value::Bool(cb.repeats_compaction(thread))),
        "usedPercent" => Ok(cb.used_percent(thread).map_or(Value::Null, Value::from)),
        "contextInputCharacters" => Ok(json!(cb.context_input_characters(thread))),
        "reserve" => Ok(Value::Bool(cb.reserve(
            agent,
            thread,
            flag(p, "manual"),
            str_of(p, "turnId"),
            flag(p, "hasReason"),
            caps_of(p),
            flag(p, "rotatesSession"),
        ))),
        "dropReservation" => {
            cb.drop_reservation(agent, thread, req(p, "turnId")?);
            Ok(Value::Null)
        }
        "claimTurn" => Ok(Value::Bool(cb.claim_turn(agent, thread, req(p, "turnId")?))),
        "isCompactionTurn" => Ok(Value::Bool(cb.is_compaction_turn(thread, req(p, "turnId")?))),
        "markCompacted" => {
            cb.mark_compacted(thread);
            Ok(Value::Null)
        }
        "finish" => {
            cb.finish(agent, thread, flag(p, "completed"));
            Ok(Value::Null)
        }
        "deadlineExpired" => Ok(match cb.deadline_expired(agent, thread) {
            DeadlineAction::Stop { turn_id } => json!({ "action": "stop", "turnId": turn_id }),
            DeadlineAction::Abandon => json!({ "action": "abandon" }),
        }),
        "abandon" => {
            cb.abandon(agent, thread);
            Ok(Value::Null)
        }
        "replayUsageWhileCompacting" => {
            cb.replay_usage_while_compacting(thread);
            Ok(Value::Null)
        }
        "forgetThread" => {
            cb.forget_thread(thread);
            Ok(Value::Null)
        }
        "endThread" => {
            cb.end_thread(thread);
            Ok(Value::Null)
        }
        "forgetAgent" => Ok(json!(cb.forget_agent(agent))),
        "reset" => {
            *cb = ContextBudget::new();
            Ok(Value::Null)
        }
        "release" => {
            cb.release(agent, thread);
            Ok(Value::Null)
        }
        "countFailure" => {
            cb.count_failure(thread);
            Ok(Value::Null)
        }
        "rememberUsed" => {
            cb.remember_used(thread);
            Ok(Value::Null)
        }
        "clearHoldTurn" => {
            cb.clear_hold_turn(thread);
            Ok(Value::Null)
        }
        "rotated" => {
            cb.rotated(thread, req(p, "next")?, num(p, "compactedTokens"));
            Ok(Value::Null)
        }
        "heldThreads" => {
            let mut held = cb.held_threads(agent);
            held.sort();
            Ok(json!(held))
        }
        "requested" => Ok(Value::Bool(cb.requested(thread))),
        _ => Err(ServiceError { code: METHOD_NOT_FOUND, message: String::new() }),
    })();
    match result {
        Err(e) if e.code == METHOD_NOT_FOUND && e.message.is_empty() => None,
        Err(e) => Some(Err(e)),
        Ok(value) => {
            let errors = cb.take_errors();
            let mut reply = json!({ "result": value, "errors": errors });
            if let Some(b) = cb.budget(thread).filter(|_| name == "updateBudget" || name == "reserve") {
                reply["phase"] = json!(phase_name(b.phase));
                reply["pending"] = json!(b.pending);
            }
            // The state the TypeScript side reads synchronously (`isCompactionTurn`, `heldThreads`, `usedPercent`, ...).
            // `rotated` also changes the next thread, so it is sent too.
            let mut views = serde_json::Map::new();
            for id in [Some(thread), str_of(p, "next")].into_iter().flatten().filter(|id| !id.is_empty()) {
                views.insert(id.to_string(), view_of(cb, id));
            }
            reply["views"] = Value::Object(views);
            Some(Ok(reply))
        }
    }
}

/// A thread as the TypeScript side caches it. `null` when Rust knows neither a budget nor a hold.
fn view_of(cb: &ContextBudget, thread: &str) -> Value {
    let budget = cb.budget(thread);
    let hold = cb.hold_agent(thread);
    if budget.is_none() && hold.is_none() {
        return Value::Null;
    }
    json!({
        "phase": budget.map(|b| phase_name(b.phase)),
        "turnId": budget.and_then(|b| b.compaction_turn_id.clone()),
        "heldBy": hold,
        "usedTokens": budget.map(|b| b.used_tokens),
        "usedPercent": cb.used_percent(thread),
        "inputCharacters": cb.context_input_characters(thread),
        "generation": budget.map_or(0, |b| b.generation),
    })
}

fn usage_call(name: &str, p: &Value) -> Option<Reply> {
    Some(match name {
        "estimateCost" => (|| {
            let tokens: usage_pricing::UsageTokens =
                serde_json::from_value(p.get("tokens").cloned().unwrap_or(Value::Null)).map_err(|e| ServiceError::invalid(format!("Bad tokens: {e}")))?;
            let cost = usage_pricing::estimate_usage_cost(
                req(p, "provider")?,
                req(p, "model")?,
                &tokens,
                num(p, "lastRequestInputTokens"),
                num(p, "smallestRequestInputTokens"),
                req(p, "at")?,
            );
            Ok(json!({ "cost": cost.cost, "basis": cost.basis }))
        })(),
        "inputPrice" => (|| Ok(json!(usage_pricing::input_price(req(p, "provider")?, req(p, "model")?))))(),
        "collect" => usage_collection::call(p),
        _ => return None,
    })
}
