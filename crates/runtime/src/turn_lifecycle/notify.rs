//! `TurnLifecycle.handleNotification` and `#applyItem`: the provider notifications of a turn.
use super::file_history::{shell_read_paths, shell_work_folders};
use super::file_history::skill_loads;
use super::subagents::{BACKGROUND_PROCESS_UPDATED_METHOD, PLAN_UPDATED_METHOD, SUBAGENTS_UPDATED_METHOD, background_process_from_notification, plan_from_notification, subagents_from_notification};
use super::texts::source_text;
use super::util::{ga, gr, gs, iso, messages, messages_mut, new_assistant_message, parse_iso, set, some_text};
use super::{DeliveryStart, Res, RunningTurn, SourceInfo, TurnError, TurnLifecycle, TurnPorts, WaitingThread, call, call_bool, is_streaming_delta, strings_of};
use crate::agent_client::Notification;
use crate::js_text::{js_regex, js_trim};
use crate::quiet_runs::{is_narration_item_id, is_no_update_tool_call};
use crate::step_details::{step_detail, step_detail_bytes, step_input_parts, within_turn_budget};
use crate::step_labels::Env;
use crate::thread_items as items;
use crate::thread_registry::OrderedMap;
use crate::turn_traces::TraceEvent;
use fancy_regex::Regex;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::OnceLock;

pub const USAGE_LIMIT_METHOD: &str = "codebot/usageLimit";
const USAGE_METHODS: [&str; 4] = ["turn/started", "thread/tokenUsage/updated", "codebot/usage", "model/rerouted"];
const HANDOFF_START: &str = crate::prompts::HANDOFF_START;
const NARRATION_KEEPING_TOOLS: [&str; 10] = [
    "messaging_history",
    "messaging_list_places",
    "messaging_remember",
    "messaging_forget_memory",
    "remember",
    "forget_memory",
    "search_memories",
    "history_read",
    "history_search",
    "react_to_user_message",
];

fn cached(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| js_regex(pattern, true, false))
}

fn item_type(item: &Value) -> &str {
    gs(item, "type").unwrap_or("")
}

fn has_text(item: &Value) -> bool {
    gs(item, "text").is_some_and(|t| !js_trim(t).is_empty())
}

/// `isEmptyAnswer(item)`.
fn is_empty_answer(item: &Value) -> bool {
    item_type(item) == "agentMessage" && gs(item, "phase") != Some("commentary") && !has_text(item)
}

/// `isRepeatedWork(item)`.
fn is_repeated_work(item: &Value) -> bool {
    let kind = item_type(item);
    if matches!(kind, "userMessage" | "reasoning" | "contextCompaction") {
        return false;
    }
    if kind != "agentMessage" {
        return true;
    }
    if item.get("failureReport") == Some(&json!(true)) {
        return false;
    }
    gs(item, "phase") != Some("commentary") && has_text(item)
}

fn carries_handoff(item: &Value) -> bool {
    ga(item, "content").iter().any(|part| gs(part, "text").is_some_and(|t| t.starts_with(HANDOFF_START)))
}

fn code_mode_code_bot_tool(call: &Value) -> Option<String> {
    let tool = gs(call, "tool");
    let name = if tool == Some("codebot.tool_call") { gs(gr(call, "input").unwrap_or(&Value::Null), "name") } else { tool };
    name.and_then(|n| n.strip_prefix("codebot.")).map(str::to_string)
}

/// `keepsNarration(item, completed)`.
fn keeps_narration(item: &Value, completed: bool) -> bool {
    let thread_item = items::to_thread_item(item);
    if thread_item.is_null() {
        return false;
    }
    if let Some(tool) = items::code_bot_tool(&thread_item) {
        return NARRATION_KEEPING_TOOLS.contains(&tool.as_str());
    }
    if item_type(&thread_item) != "toolCall" || gs(&thread_item, "name") != Some("execute") {
        return false;
    }
    if !completed {
        return true;
    }
    let result = gr(&thread_item, "result").unwrap_or(&Value::Null);
    let metadata = gr(result, "metadata").unwrap_or(&Value::Null);
    let calls = ga(metadata, "toolCalls");
    !calls.is_empty() && calls.iter().all(|c| code_mode_code_bot_tool(c).is_some_and(|t| NARRATION_KEEPING_TOOLS.contains(&t.as_str())))
}

/// `channelNoteStep(item)`: `Some("result")`, `Some("other")` or `None`.
fn channel_note_step(item: &Value) -> Option<&'static str> {
    static RESULT_NAME: OnceLock<Regex> = OnceLock::new();
    static BRIDGE: OnceLock<Regex> = OnceLock::new();
    static CODE_CALL: OnceLock<Regex> = OnceLock::new();
    let thread_item = items::to_thread_item(item);
    if thread_item.is_null() || !items::is_tool_item(&thread_item) {
        return None;
    }
    if items::code_bot_tool(&thread_item).as_deref() == Some("channel_result") {
        return Some("result");
    }
    if item_type(&thread_item) != "toolCall" {
        return Some("other");
    }
    let name = gs(&thread_item, "name").unwrap_or("");
    let result_name = cached(&RESULT_NAME, r"(?:^|[._])channel_result$");
    if name == "execute" {
        let code = gs(gr(&thread_item, "arguments").unwrap_or(&Value::Null), "code").filter(|c| !c.is_empty())?;
        return Some(if cached(&CODE_CALL, r#"\bchannel_result\s*\(|["'`]codebot\.channel_result["'`]"#).is_match(code).unwrap_or(false) { "result" } else { "other" });
    }
    if !cached(&BRIDGE, r"(?:^|[._])(?:tool_call|use_tool)$").is_match(name).unwrap_or(false) {
        return Some(if result_name.is_match(name).unwrap_or(false) { "result" } else { "other" });
    }
    let args = thread_item.get("arguments").unwrap_or(&Value::Null);
    let called = gs(args, "name").or_else(|| gs(args, "tool")).or_else(|| gs(args, "tool_name"))?;
    Some(if result_name.is_match(called).unwrap_or(false) { "result" } else { "other" })
}

fn is_user_reaction_call(item: &Value) -> bool {
    let thread_item = items::to_thread_item(item);
    !thread_item.is_null() && items::code_bot_tool(&thread_item).as_deref() == Some("react_to_user_message")
}

/// `codexAppNeedsAutoReview(item)` (prompts.ts).
fn codex_app_needs_auto_review(item: &Value) -> bool {
    if gs(item, "type") != Some("mcpToolCall") || gs(item, "server") != Some("codex_apps") || gs(item, "status") != Some("failed") {
        return false;
    }
    let result = gr(item, "result").unwrap_or(&Value::Null);
    let mut texts = vec![gs(gr(item, "error").unwrap_or(&Value::Null), "message")];
    texts.extend(ga(result, "content").iter().map(|part| gs(part, "text")));
    texts.iter().any(|t| {
        let lower = t.unwrap_or("").to_lowercase();
        lower.contains("automatic approval review") && lower.contains("full access")
    })
}

const CONTEXT_CATEGORIES: [&str; 7] = ["systemPrompt", "memoryFiles", "tools", "skills", "toolResults", "messages", "other"];

/// `isAgentContextCategories(value)`.
fn is_context_categories(value: &Value) -> bool {
    let Some(rows) = value.as_array() else { return false };
    let mut seen: Vec<&str> = Vec::new();
    rows.len() <= CONTEXT_CATEGORIES.len()
        && rows.iter().all(|row| {
            let category = gs(row, "category");
            let tokens = row.get("tokens").and_then(Value::as_f64);
            let ok = row.is_object() && category.is_some_and(|c| CONTEXT_CATEGORIES.contains(&c)) && tokens.is_some_and(|t| t.is_finite() && t >= 0.0);
            if let Some(c) = category {
                seen.push(c);
            }
            ok
        })
        && {
            let mut unique = seen.clone();
            unique.sort_unstable();
            unique.dedup();
            unique.len() == seen.len()
        }
}

impl TurnLifecycle {
    /// `#usageSession(agentId, threadId, source)`: `(agent, session)`.
    pub(crate) fn usage_session(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, thread_id: &str, source: &SourceInfo) -> Res<Option<(Value, Value)>> {
        let agent = call(ports, "store.get", &[json!(agent_id)])?;
        if agent.is_null() {
            return Ok(None);
        }
        let public = self.public_thread_id(ports, agent_id, thread_id)?;
        let sessions = call(ports, "store.database.listProviderSessions", &[json!(public)])?;
        let found = sessions.as_array().and_then(|list| list.iter().find(|s| gs(s, "externalSessionId") == Some(thread_id) && gs(s, "provider") == Some(&source.provider)).cloned());
        if let Some(session) = found {
            return Ok(Some((agent, session)));
        }
        if call_bool(ports, "conversation.isRoutineSession", &[json!(thread_id)])? {
            let session = json!({ "id": format!("routine:{thread_id}"), "provider": source.provider, "createdAt": iso(self.now) });
            return Ok(Some((agent, session)));
        }
        Ok(None)
    }

    /// `handleNotification(notification, source)`. `now` is `Date.now()` for this event.
    pub fn handle_notification(&mut self, ports: &mut dyn TurnPorts, notification: &Notification, source: &SourceInfo, now: i64) -> Res<()> {
        self.now = now;
        if is_streaming_delta(&notification.method) {
            return self.handle_streaming_delta(ports, notification, now);
        }
        let method = notification.method.as_str();
        let params = &notification.params;
        let (thread_id, agent_id) = self.note_event(ports, params)?;

        if let (Some(thread), Some(agent)) = (&thread_id, &agent_id) {
            if USAGE_METHODS.contains(&method) {
                if let Some((agent_value, session)) = self.usage_session(ports, agent, thread, source)? {
                    let summary = json!({ "id": agent_value.get("id").cloned().unwrap_or(Value::Null), "model": agent_value.get("model").cloned().unwrap_or(Value::Null) });
                    if ports.call("usage.collect", &[summary, session, json!(method), params.clone()]).is_err() {
                        call(ports, "hooks.emitError", &[json!("usage_collection_failed"), json!({ "$error": "Usage data could not be saved." }), json!(agent)])?;
                    }
                }
            }
        }

        match method {
            "account/login/completed" => {
                call(ports, "providers.completeCodexLogin", &[params.clone(), source.arg(), Value::Null])?;
                Ok(())
            }
            "error" | "warning" => self.error_event(ports, notification, thread_id, agent_id, source),
            "turn/started" => self.turn_started(ports, params, thread_id, agent_id, source),
            "item/started" | "item/completed" => self.item_event(ports, notification, thread_id, agent_id, source),
            PLAN_UPDATED_METHOD => {
                let (Some(thread), Some(agent)) = (thread_id, agent_id) else { return Ok(()) };
                let turn_id = some_text(gs(params, "turnId"));
                let plan = plan_from_notification(params);
                let Some(turn) = turn_id.filter(|t| self.running_turns.has(t)) else { return Ok(()) };
                match plan {
                    Some(plan) => self.apply_plan(ports, &agent, &thread, turn, plan),
                    None if params.get("plan").is_some_and(Value::is_array) => self.clear_plan(ports, &agent, &thread, turn),
                    None => Ok(()),
                }
            }
            SUBAGENTS_UPDATED_METHOD => {
                let (Some(thread), Some(agent)) = (thread_id, agent_id) else { return Ok(()) };
                let turn_id = some_text(gs(params, "turnId"));
                let subagents = subagents_from_notification(params);
                match (turn_id, subagents) {
                    (Some(turn), Some(list)) => self.apply_subagents(ports, &agent, &thread, turn, list),
                    _ => Ok(()),
                }
            }
            "turn/completed" => self.turn_completed_event(ports, params, thread_id, agent_id, source),
            "thread/tokenUsage/updated" => {
                let (Some(thread), Some(agent)) = (thread_id, agent_id) else { return Ok(()) };
                if !client_is(ports, &thread, source)? {
                    return Ok(());
                }
                call(ports, "compaction.updateBudget", &[json!(thread), params.clone(), json!(agent)])?;
                let usage = gr(params, "tokenUsage").unwrap_or(&Value::Null);
                let last = gr(usage, "last").unwrap_or(&Value::Null);
                if let (Some(total), Some(window)) = (last.get("totalTokens").filter(|v| v.is_number()), usage.get("modelContextWindow").filter(|v| v.is_number())) {
                    let on_request = matches!(source.context_compaction.as_deref(), Some("events" | "request" | "handoff"));
                    let native_or_self = source.context_compaction.as_deref() == Some("native") || source.compacts_itself;
                    let categories = usage.get("categories").filter(|c| is_context_categories(c)).cloned().unwrap_or(Value::Null);
                    call(
                        ports,
                        "compaction.observeUsage",
                        &[json!(thread), total.clone(), window.clone(), json!(native_or_self), if on_request { json!(0.8) } else { Value::Null }, json!(usage.get("estimated") == Some(&json!(true))), categories],
                    )?;
                }
                Ok(())
            }
            "codebot/turn-continues" => {
                let turn_id = gs(params, "turnId").unwrap_or("").to_string();
                let origin = gs(params, "continues").map(str::to_string);
                let Some(running) = self.running_turns.get_mut(&turn_id) else { return Ok(()) };
                running.continues = match &origin {
                    Some(o) if !running.continues.is_empty() => {
                        let mut next = running.continues.clone();
                        next.push(o.clone());
                        next
                    }
                    _ => vec![],
                };
                if let Some(o) = origin {
                    let mut origins = self.self_started_origins.get(&turn_id).cloned().unwrap_or_default();
                    origins.push(o);
                    self.note_self_started_origins(&turn_id, &origins);
                }
                Ok(())
            }
            "codebot/unread-steers" => {
                let turn_id = some_text(gs(params, "turnId"));
                let (Some(thread), Some(agent), Some(turn)) = (thread_id, agent_id, turn_id) else { return Ok(()) };
                self.requeue_unread_steers(ports, &agent, &thread, turn, &strings_of(ga(params, "unreadSteers")))?;
                call(ports, "hooks.scheduleDrain", &[json!(agent)])?;
                Ok(())
            }
            BACKGROUND_PROCESS_UPDATED_METHOD => {
                let process = agent_id.as_deref().and_then(|a| background_process_from_notification(a, params));
                let (Some(_), Some(process)) = (thread_id, process) else { return Ok(()) };
                self.background_processes.note(process);
                call(ports, "hooks.emitRuntimeSnapshot", &[])?;
                Ok(())
            }
            "codebot/background-work" => {
                let (Some(thread), Some(agent)) = (thread_id, agent_id) else { return Ok(()) };
                let runs = params.get("running") == Some(&json!(true));
                if runs {
                    let keys: Vec<String> = self.running_turns.iter().map(|(k, _)| k.to_string()).collect();
                    for key in keys {
                        if let Some(turn) = self.running_turns.get_mut(&key) {
                            if turn.thread_id == thread && turn.client.id == source.id {
                                turn.started_background_work = true;
                            }
                        }
                    }
                }
                let waited = self.waiting_threads.has(&thread);
                if !runs && params.is_object() && params.get("closed") == Some(&json!(true)) {
                    let waker = (params.get("lost") == Some(&json!(true))).then_some(source);
                    self.lose_background_work(ports, &thread, &agent, waker)?;
                }
                if runs == waited {
                    return Ok(());
                }
                if runs {
                    self.waiting_threads.set(&thread, WaitingThread { agent_id: agent, client: source.clone(), since: self.now });
                } else {
                    self.waiting_threads.delete(&thread);
                }
                call(ports, "hooks.emitRuntimeSnapshot", &[])?;
                Ok(())
            }
            "codebot/context-compaction" => {
                let (Some(thread), Some(_agent)) = (thread_id, agent_id) else { return Ok(()) };
                if !client_is(ports, &thread, source)? {
                    return Ok(());
                }
                let status = gs(params, "status");
                if !matches!(status, Some("running" | "completed" | "failed")) {
                    return Ok(());
                }
                if source.compacts_on_demand && call_bool(ports, "compaction.requested", &[json!(thread)])? {
                    return Ok(());
                }
                call(ports, "compaction.observeCompaction", &[json!(thread), json!(status), json!("none")])?;
                Ok(())
            }
            "codebot/turn-progress" => {
                let turn_id = gs(params, "turnId");
                let detail = gs(params, "detail");
                let (Some(thread), Some(agent), Some(turn), Some(detail)) = (thread_id, agent_id, some_text(turn_id), some_text(detail)) else { return Ok(()) };
                if !self.running_turns.has(turn) {
                    return Ok(());
                }
                if !loaded_client_is(ports, &thread, source)? {
                    return Ok(());
                }
                let public = self.public_thread_id(ports, &agent, &thread)?;
                self.emit_turn_progress(ports, &agent, &public, turn, detail, None, None)
            }
            "thread/archived" => {
                if let Some(thread) = thread_id {
                    if loaded_client_is(ports, &thread, source)? {
                        call(ports, "conversation.unloadThread", &[json!(thread)])?;
                    }
                }
                Ok(())
            }
            "account/rateLimits/updated" => {
                call(ports, "providers.applyPushedUsage", &[source.arg(), params.clone()])?;
                Ok(())
            }
            USAGE_LIMIT_METHOD => {
                let turn_id = some_text(gs(params, "turnId"));
                let resets_at = params.get("resetsAt").and_then(Value::as_f64);
                if let Some(turn) = turn_id.filter(|t| self.running_turns.has(t)) {
                    self.limited_turns.set(turn, resets_at);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// `#loseBackgroundWork(threadId, agentId, waker)`.
    pub(crate) fn lose_background_work(&mut self, ports: &mut dyn TurnPorts, thread_id: &str, agent_id: &str, waker: Option<&SourceInfo>) -> Res<()> {
        self.waiting_threads.delete(thread_id);
        let task = self.task_for_thread(ports, agent_id, thread_id)?;
        match task {
            Some(task) => {
                if call_bool(ports, "hooks.taskOpen", &[json!(task)])? {
                    call(ports, "hooks.taskBackgroundLost", &[json!(task)])?;
                }
            }
            None => {
                if let Some(waker) = waker.filter(|w| w.wakes_after_lost_work) {
                    // A failure is only logged (`logger.warn`).
                    let _ = ports.call("client.wakeAfterLostWork", &[waker.arg(), json!(thread_id)]);
                }
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------ turn/started

    fn turn_started(&mut self, ports: &mut dyn TurnPorts, params: &Value, thread_id: Option<String>, agent_id: Option<String>, source: &SourceInfo) -> Res<()> {
        if let (Some(thread), None) = (&thread_id, &agent_id) {
            if source.provider == "codex" {
                if let Some(child) = some_text(gs(gr(params, "turn").unwrap_or(&Value::Null), "id")) {
                    self.codex_child_turns.set(thread, (child.to_string(), source.clone()));
                }
                return Ok(());
            }
        }
        let (Some(thread_id), Some(agent_id)) = (thread_id, agent_id) else { return Ok(()) };
        let turn = gr(params, "turn").unwrap_or(&Value::Null);
        let Some(turn_id) = some_text(gs(turn, "id")).map(str::to_string) else { return Ok(()) };
        if call_bool(ports, "compaction.claimTurn", &[json!(agent_id), json!(thread_id), json!(turn_id)])? {
            return Ok(());
        }
        call(ports, "compaction.beginTurn", &[json!(thread_id)])?;
        let unprompted = params.get("unprompted") == Some(&json!(true));
        let lane_id = self.lane_for_thread(ports, &agent_id, &thread_id)?;
        let lane_value = lane_id.as_ref().map_or(Value::Null, |l| json!(l));
        let starting: Option<Value> = if unprompted {
            None
        } else {
            let found = call(ports, "mailbox.findDeliveriesByTurn", &[json!(agent_id), json!(turn_id)])?;
            let first = found.as_array().and_then(|a| a.first()).cloned();
            match first {
                Some(f) => Some(f),
                None => {
                    let starting = call(ports, "mailbox.startingDeliveryForAgent", &[json!(agent_id), lane_value.clone()])?;
                    (!starting.is_null()).then_some(starting)
                }
            }
        };
        let starting = starting.as_ref().map(|context| context.get("delivery").cloned().unwrap_or(Value::Null));
        let sent_at = starting.as_ref().and_then(|d| gs(d, "createdAt")).and_then(parse_iso);
        let start = starting.as_ref().and_then(|d| gs(d, "id")).and_then(|id| self.take_delivery_start(id));
        let continues: Vec<String> = if unprompted { strings_of(ga(params, "continues")) } else { vec![] };
        self.running_turns.set(
            &turn_id,
            RunningTurn {
                client: source.clone(),
                agent_id: agent_id.clone(),
                thread_id: thread_id.clone(),
                started_at: self.now,
                sent_at,
                start,
                first_output_at: None,
                produced: false,
                acted: false,
                carried_history: false,
                worked_besides_reaction: false,
                compacted: false,
                started_background_work: false,
                narration: None,
                narration_step_known: false,
                narration_open_tools: HashSet::new(),
                open_tools: vec![],
                failure_reports: Vec::new(),
                last_event_at: self.now,
                unprompted,
                reports: OrderedMap::default(),
                continues,
            },
        );
        let now_iso = iso(self.now);
        self.traces.begin(&turn_id, &now_iso);
        let public = self.public_thread_id(ports, &agent_id, &thread_id)?;
        let reports_key = format!("{agent_id}\u{0}{public}");
        let reports = self.unread_reports.get(&reports_key).cloned();
        self.unread_reports.delete(&reports_key);
        if let (Some(reports), true) = (reports, unprompted) {
            if let Some(started) = self.running_turns.get_mut(&turn_id) {
                started.reports = reports;
            }
        }
        if unprompted {
            let continues = self.running_turns.get(&turn_id).map(|t| t.continues.clone()).unwrap_or_default();
            self.note_self_started_origins(&turn_id, &continues);
        }
        let mut snapshot = self.ensure_snapshot(ports, &agent_id, &public)?;
        set(&mut snapshot, "activeTurnId", json!(turn_id));
        if lane_id.is_none() || lane_id.as_deref() == Some(super::MESSAGING_LANE) {
            self.failed_turns.delete(&agent_id);
        }
        let origin = starting.as_ref().and_then(|d| gs(gr(d, "sender").unwrap_or(&Value::Null), "kind")).unwrap_or("unknown").to_string();
        if !unprompted {
            self.associate_started_turn(ports, &agent_id, &lane_value, &turn_id, &mut snapshot)?;
        } else {
            let moved = match ports.call("mailbox.moveSteerToTurn", &[json!(agent_id), json!(turn_id)]) {
                Ok(v) => v.as_bool().unwrap_or(false),
                Err(failure) => {
                    call(ports, "hooks.emitError", &[json!("delivery_turn_association_failed"), json!({ "$error": failure.0 }), json!(agent_id)])?;
                    false
                }
            };
            if moved {
                sync_call(ports, "mailboxSync.syncDeliveryMessage", &mut snapshot, &[json!(turn_id)])?;
                sync_call(ports, "mailboxSync.syncMailboxMessages", &mut snapshot, &[])?;
            }
        }
        call(ports, "hooks.emit", &[json!({ "type": "turn-started", "agentId": agent_id, "threadId": public, "turnId": turn_id, "origin": origin })])?;
        self.emit_conversation(ports, &agent_id, &public, &snapshot, Some("turn.started"), Some(json!({ "turnId": turn_id })))?;
        let agent = call(ports, "store.get", &[json!(agent_id)])?;
        if let Some(workspace) = some_text(gs(&agent, "workspacePath")) {
            call(ports, "instructions.startTurn", &[json!(agent_id), json!(turn_id), json!(workspace)])?;
        }
        Ok(())
    }

    /// `#associateStartedTurn`: marks the starting deliveries of the lane as running.
    fn associate_started_turn(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, lane: &Value, turn_id: &str, snapshot: &mut Value) -> Res<()> {
        let Ok(found) = ports.call("mailbox.startingDeliveriesForAgent", &[json!(agent_id), lane.clone()]) else { return Ok(()) };
        let deliveries = found.as_array().cloned().unwrap_or_default();
        if deliveries.is_empty() {
            return Ok(());
        }
        let run = |ports: &mut dyn TurnPorts, snapshot: &mut Value| -> Result<(), super::PortError> {
            for context in &deliveries {
                let id = gs(context.get("delivery").unwrap_or(&Value::Null), "id").unwrap_or("").to_string();
                ports.call("mailbox.markRunning", &[json!(id), json!(turn_id)])?;
                let mut args = vec![snapshot.clone()];
                args.push(json!(id));
                let answer = ports.call("mailboxSync.syncDeliveryMessage", &args)?;
                if answer.is_object() {
                    *snapshot = answer;
                }
            }
            ports.call("mailboxSync.emitQueue", &[json!(agent_id)])?;
            Ok(())
        };
        if let Err(failure) = run(ports, snapshot) {
            call(ports, "hooks.emitError", &[json!("delivery_turn_association_failed"), json!({ "$error": failure.0 }), json!(agent_id)])?;
        }
        Ok(())
    }

    // ------------------------------------------------------------------ items

    fn item_event(&mut self, ports: &mut dyn TurnPorts, notification: &Notification, thread_id: Option<String>, agent_id: Option<String>, source: &SourceInfo) -> Res<()> {
        let params = &notification.params;
        let completed = notification.method == "item/completed";
        if let (Some(thread), None) = (&thread_id, &agent_id) {
            return self.apply_codex_child_item(ports, thread, gr(params, "item"));
        }
        let (Some(thread_id), Some(agent_id)) = (thread_id, agent_id) else { return Ok(()) };
        let turn_id = some_text(gs(params, "turnId"));
        let item = gr(params, "item");
        let (Some(turn_id), Some(item)) = (turn_id, item) else { return Ok(()) };
        let file_paths = ga(params, "filePaths");
        let item_id = gs(item, "id");
        let public = self.public_thread_id(ports, &agent_id, &thread_id)?;
        let mut paths: Vec<Value> = file_paths.to_vec();
        paths.extend(shell_read_paths(item, &self.home).into_iter().map(Value::String));
        let mut folders: Vec<Value> = ga(params, "folderPaths").to_vec();
        folders.extend(shell_work_folders(item, &self.home).into_iter().map(Value::String));
        call(ports, "fileHistory.record", &[json!(agent_id), json!(public), Value::Array(paths), Value::Array(folders)])?;
        if completed && source.provider == "codex" && codex_app_needs_auto_review(item) {
            let agent = call(ports, "store.get", &[json!(agent_id)])?;
            if !agent.is_null() && call(ports, "workspaceSandbox.codexSandboxMode", &[agent])?.as_str() == Some("danger-full-access") {
                call(ports, "hooks.emitError", &[json!("mcp_app_auto_review"), json!(source_text("error.backend.mcpAppAutoReview", &[])), json!(agent_id)])?;
            }
        }
        if let Some(id) = some_text(item_id) {
            self.item_turns.set(id, turn_id.to_string());
        }
        if item.get("failureReport") == Some(&json!(true)) {
            if let (Some(id), Some(running)) = (some_text(item_id), self.running_turns.get_mut(turn_id)) {
                if !running.failure_reports.iter().any(|r| r == id) {
                    running.failure_reports.push(id.to_string());
                }
            }
        }
        if item_type(item) == "userMessage" && carries_handoff(item) {
            if let Some(running) = self.running_turns.get_mut(turn_id) {
                running.carried_history = true;
            }
        }
        if item_type(item) != "userMessage" && (!completed || !is_empty_answer(item)) {
            let acted = is_repeated_work(item);
            self.mark_produced(turn_id, acted, acted, acted && is_user_reaction_call(item));
        }
        let narration_to_note = {
            let running = self.running_turns.get(turn_id);
            match running {
                Some(r) if r.narration.is_some() && !r.narration_step_known && !(item_id.is_some_and(|i| r.narration_open_tools.contains(i))) => r.narration.clone(),
                _ => None,
            }
        };
        if let Some(narration) = narration_to_note {
            let step = channel_note_step(item);
            if step == Some("result") {
                self.keep_channel_result_note(turn_id, &narration);
            }
            if step.is_some() {
                if let Some(running) = self.running_turns.get_mut(turn_id) {
                    running.narration_step_known = true;
                }
            }
        }
        let has_running = self.running_turns.has(turn_id);
        if has_running && item_type(item) == "agentMessage" && gs(item, "phase") == Some("commentary") {
            if completed && item_id.is_some_and(|id| is_narration_item_id(Some(id), Some(&source.provider))) && gs(item, "text").is_some_and(|t| !js_trim(t).is_empty()) {
                if let Some(running) = self.running_turns.get_mut(turn_id) {
                    running.narration = item_id.map(str::to_string);
                    running.narration_step_known = false;
                    running.narration_open_tools = running.open_tools.iter().cloned().collect();
                }
            }
        } else if has_running && is_repeated_work(item) && !keeps_narration(item, completed) {
            if let Some(running) = self.running_turns.get_mut(turn_id) {
                running.narration = None;
            }
        }
        if item_type(item) == "contextCompaction" {
            if let Some(running) = self.running_turns.get_mut(turn_id) {
                running.compacted = true;
            }
            if !client_is(ports, &thread_id, source)? {
                return Ok(());
            }
            if completed {
                self.observed_compactions.delete(&thread_id);
            } else {
                self.observed_compactions.set(&thread_id, turn_id.to_string());
            }
            let watched = !completed
                && source.context_compaction.as_deref() == Some("events")
                && self.running_turns.has(turn_id)
                && !call_bool(ports, "compaction.isCompactionTurn", &[json!(thread_id), json!(turn_id)])?;
            if watched {
                if call_bool(ports, "compaction.repeatsCompaction", &[json!(thread_id)])? {
                    self.stop_compaction_loop(ports, &agent_id, &thread_id, turn_id, source)?;
                } else {
                    self.arm_compaction_deadline(ports, &agent_id, &thread_id, turn_id, source)?;
                }
            } else {
                self.clear_compaction_deadline(ports, &thread_id)?;
            }
            if !call_bool(ports, "compaction.isCompactionTurn", &[json!(thread_id), json!(turn_id)])? {
                call(ports, "compaction.observeCompaction", &[json!(thread_id), json!(if completed { "completed" } else { "running" })])?;
            }
            if completed {
                call(ports, "compaction.markCompacted", &[json!(thread_id)])?;
            }
            return Ok(());
        }
        if call_bool(ports, "compaction.isCompactionTurn", &[json!(thread_id), json!(turn_id)])? {
            return Ok(());
        }
        if completed {
            if let Some(id) = some_text(item_id) {
                call(ports, "deltas.flush", &[json!(format!("{thread_id}:{turn_id}:{id}"))])?;
                let loads = skill_loads(item, file_paths);
                if !loads.is_empty() {
                    // A forked fiber: its failures do not reach this event.
                    let cwd = gs(item, "cwd").map(str::to_string);
                    let _ = self.record_skill_loads(ports, &agent_id, &thread_id, turn_id, id, cwd.as_deref(), &loads, source);
                }
            }
        }
        if item_type(item) == "collabAgentToolCall" {
            self.apply_codex_subagents(ports, &agent_id, &thread_id, turn_id, item)?;
        }
        if item_type(item) == "subAgentActivity" {
            self.apply_codex_subagent_activity(&agent_id, &thread_id, turn_id, item);
        }
        let thread_item = items::to_thread_item(item);
        if thread_item.is_null() {
            return Ok(());
        }
        self.apply_item(ports, &agent_id, &thread_id, turn_id, &thread_item, completed, file_paths)
    }

    fn keep_channel_result_note(&mut self, turn_id: &str, message_id: &str) {
        if let Some(notes) = self.channel_result_notes.get_mut(turn_id) {
            if !notes.iter().any(|n| n == message_id) {
                notes.push(message_id.to_string());
            }
            return;
        }
        self.channel_result_notes.set(turn_id, vec![message_id.to_string()]);
        if self.channel_result_notes.iter().count() > super::ENDED_TURN_LIMIT {
            let oldest = self.channel_result_notes.iter().next().map(|(k, _)| k.to_string());
            if let Some(k) = oldest {
                self.channel_result_notes.delete(&k);
            }
        }
    }

    /// `#applyItem`.
    #[allow(clippy::too_many_arguments)]
    fn apply_item(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, thread_id: &str, turn_id: &str, item: &Value, completed: bool, file_paths: &[Value]) -> Res<()> {
        if completed {
            let usage = items::tool_usage(item);
            if let Some(object) = usage.as_object() {
                let mut event = object.clone();
                event.insert("agentId".into(), json!(agent_id));
                event.insert("turnId".into(), json!(turn_id));
                call(ports, "hooks.emitToolUsage", &[Value::Object(event)])?;
            }
        }
        if call_bool(ports, "images.handleItem", &[json!(agent_id), json!(thread_id), json!(turn_id), item.clone(), json!(completed)])? {
            return Ok(());
        }
        let env = Env::new(&self.home, &self.redactor);
        let tool_progress = items::tool_progress_text(item, completed, &env);
        let item_id = gs(item, "id");
        let mut last_tool_closed = false;
        if let (Some(running), true, Some(id)) = (self.running_turns.get_mut(turn_id), items::is_tool_item(item), item_id) {
            if completed {
                let before = running.open_tools.len();
                running.open_tools.retain(|t| t != id);
                last_tool_closed = running.open_tools.len() < before && running.open_tools.is_empty();
            } else if !running.open_tools.iter().any(|t| t == id) {
                running.open_tools.push(id.to_string());
            }
        }
        let failure = if completed { items::tool_failure_text(item, &self.redactor) } else { None };
        self.observe_trace_step(turn_id, item, completed, tool_progress.as_deref(), failure.as_deref(), file_paths);
        self.capture_step_detail(ports, agent_id, thread_id, turn_id, item, completed, file_paths)?;
        if let Some(progress) = tool_progress {
            let activity = items::tool_activity(item, completed);
            let public = self.public_thread_id(ports, agent_id, thread_id)?;
            return self.emit_turn_progress(ports, agent_id, &public, turn_id, &progress, activity, failure.as_deref());
        }
        if last_tool_closed {
            let public = self.public_thread_id(ports, agent_id, thread_id)?;
            let text = source_text("status.agent.toolResultReviewing", &[]);
            return self.emit_turn_progress(ports, agent_id, &public, turn_id, &text, Some("reviewing"), None);
        }
        let Some(id) = item_id.filter(|_| item_type(item) == "agentMessage") else { return Ok(()) };
        let mut snapshot = self.ensure_snapshot(ports, agent_id, thread_id)?;
        let now_iso = iso(self.now);
        let at = match super::util::find_message(&snapshot, id) {
            Some(at) => at,
            None => {
                messages_mut(&mut snapshot).push(new_assistant_message(id, turn_id, &now_iso));
                messages(&snapshot).len() - 1
            }
        };
        {
            let message = &mut messages_mut(&mut snapshot)[at];
            if let Some(text) = gs(item, "text") {
                set(message, "text", json!(text));
            }
            if let Some(phase) = gs(item, "phase") {
                set(message, "itemType", json!(phase));
            }
            set(message, "status", json!(if completed { "completed" } else { "streaming" }));
        }
        self.item_turns.set(id, turn_id.to_string());
        self.emit_conversation(ports, agent_id, thread_id, &snapshot, None, None)
    }

    fn observe_trace_step(&mut self, turn_id: &str, item: &Value, completed: bool, tool_progress: Option<&str>, failure: Option<&str>, file_paths: &[Value]) {
        let Some(id) = gs(item, "id") else { return };
        let now_iso = iso(self.now);
        if items::is_tool_item(item) {
            if is_no_update_tool_call(item) {
                let mut steps = self.no_update_steps.get(turn_id).cloned().unwrap_or_default();
                if !steps.iter().any(|s| s == id) {
                    steps.push(id.to_string());
                }
                self.no_update_steps.set(turn_id, steps);
            }
            let failed = completed && items::tool_failed(item);
            let mut event = json!({ "completed": completed, "failed": failed, "text": tool_progress, "error": failure });
            let object = event.as_object_mut().expect("object");
            for part in [items::tool_trace_detail(item), items::trace_step_facts(item, file_paths, &self.redactor)] {
                if let Some(o) = part.as_object() {
                    for (k, v) in o {
                        object.insert(k.clone(), v.clone());
                    }
                }
            }
            if self.has_check_finish {
                object.insert("tool".into(), items::tool_call_name(item).map_or(Value::Null, Value::String));
                object.insert("result".into(), if completed { items::tool_result_text(item, &self.redactor).map_or(Value::Null, Value::String) } else { Value::Null });
            }
            let parsed: TraceEvent = serde_json::from_value(event).unwrap_or_default();
            self.traces.observe(turn_id, id, "tool", &parsed, &now_iso, &self.redactor);
        } else if item_type(item) == "agentMessage" {
            let kind = if gs(item, "phase") == Some("commentary") { "reasoning" } else { "message" };
            self.traces.observe(turn_id, id, kind, &TraceEvent { completed, ..TraceEvent::default() }, &now_iso, &self.redactor);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn capture_step_detail(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, thread_id: &str, turn_id: &str, item: &Value, completed: bool, file_paths: &[Value]) -> Res<()> {
        let Some(id) = gs(item, "id") else { return Ok(()) };
        if !self.has_step_detail || !items::is_tool_item(item) {
            return Ok(());
        }
        let facts = items::trace_step_facts(item, file_paths, &self.redactor);
        let activity = gs(&facts, "activity").unwrap_or("").to_string();
        if !completed {
            if !self.traces.has_step_input(turn_id, id) || item.get(super::STEP_DETAIL_CONTENT_KEY).is_some() {
                let parts = step_input_parts(item, &activity, file_paths, &self.redactor);
                self.traces.keep_step_input(turn_id, id, &parts);
            }
            return Ok(());
        }
        let Some((started, used)) = self.traces.take_step_input(turn_id, id) else { return Ok(()) };
        let found = step_detail(id, item, &activity, started.as_ref(), file_paths, &self.redactor);
        if found.is_null() {
            return Ok(());
        }
        let detail = within_turn_budget(&found, used);
        let bytes = step_detail_bytes(&detail);
        self.traces.add_detail_bytes(turn_id, bytes);
        let public = self.public_thread_id(ports, agent_id, thread_id)?;
        if ports.call("hooks.recordStepDetail", &[json!({ "agentId": agent_id, "threadId": public, "turnId": turn_id, "detail": detail, "bytes": bytes })]).is_err() {
            // `logger.warn("The details of a step could not be saved.")`: nothing else happens.
        }
        Ok(())
    }

    /// `#requeueUnreadSteers`.
    pub(crate) fn requeue_unread_steers(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, thread_id: &str, turn_id: &str, reported: &[String]) -> Res<()> {
        let mut delivery_ids = Vec::new();
        for id in reported {
            if call_bool(ports, "mailbox.steeredIntoOtherWork", &[json!(id)])? {
                delivery_ids.push(id.clone());
            }
        }
        if delivery_ids.is_empty() {
            return Ok(());
        }
        for id in &delivery_ids {
            if let Err(failure) = ports.call("mailbox.restoreUnsteered", &[json!(id), json!(turn_id)]) {
                call(ports, "hooks.emitError", &[json!("delivery_turn_association_failed"), json!({ "$error": failure.0 }), json!(agent_id)])?;
            }
        }
        let run = |this: &mut Self, ports: &mut dyn TurnPorts| -> Res<()> {
            let mut restored = HashSet::new();
            for id in &delivery_ids {
                let delivery = call(ports, "mailbox.getDelivery", &[json!(id)])?;
                if gs(delivery.get("delivery").unwrap_or(&Value::Null), "status") == Some("queued") {
                    restored.insert(id.clone());
                }
            }
            if restored.is_empty() {
                return Ok(());
            }
            let public = this.public_thread_id(ports, agent_id, thread_id)?;
            let mut snapshot = this.ensure_snapshot(ports, agent_id, &public)?;
            messages_mut(&mut snapshot).retain(|m| !restored.contains(gs(m, "id").unwrap_or("")));
            ports.put_snapshot(agent_id, &public, &snapshot);
            sync_call(ports, "mailboxSync.syncMailboxMessages", &mut snapshot, &[])?;
            ports.put_snapshot(agent_id, &public, &snapshot);
            call(ports, "mailboxSync.emitQueue", &[json!(agent_id)])?;
            Ok(())
        };
        if let Err(TurnError::Port(message)) = run(self, ports) {
            call(ports, "hooks.emitError", &[json!("turn_completion_failed"), json!({ "$error": message }), json!(agent_id)])?;
        }
        Ok(())
    }

    fn take_delivery_start(&mut self, delivery_id: &str) -> Option<DeliveryStart> {
        let entry = self.delivery_starts.get(delivery_id).cloned()?;
        let same: Vec<String> = self.delivery_starts.iter().filter(|(_, e)| e.token == entry.token).map(|(k, _)| k.to_string()).collect();
        for id in same {
            self.delivery_starts.delete(&id);
        }
        Some(entry.start)
    }
}

/// A snapshot-editing call: the answer is the edited snapshot when the dependency changed it, otherwise `null`.
pub(crate) fn sync_call(ports: &mut dyn TurnPorts, name: &str, snapshot: &mut Value, rest: &[Value]) -> Res<()> {
    let mut args = vec![snapshot.clone()];
    args.extend_from_slice(rest);
    let answer = call(ports, name, &args)?;
    if answer.is_object() {
        *snapshot = answer;
    }
    Ok(())
}

fn client_is(ports: &mut dyn TurnPorts, thread: &str, source: &SourceInfo) -> Res<bool> {
    Ok(client_id_of(&call(ports, "conversation.openClientFor", &[json!(thread)])?).as_deref() == Some(&source.id))
}

fn loaded_client_is(ports: &mut dyn TurnPorts, thread: &str, source: &SourceInfo) -> Res<bool> {
    Ok(client_id_of(&call(ports, "conversation.loadedClientFor", &[json!(thread)])?).as_deref() == Some(&source.id))
}

/// A client in an answer is `{"$client": id}`.
fn client_id_of(value: &Value) -> Option<String> {
    value.get("$client").and_then(Value::as_str).map(str::to_string)
}
