//! Subagent cards of ACP agents: the client state of `subagent-updates.ts` (`SubagentState`, `subagentChange`,
//! `startSubagent`, `dropSubagent`, `endSubagentTurn`, `stopSubagents`) and the folds of `acp-subagent-updates.ts`
//! (`foldAcpSubagentTool` for agents with `subagentTools`, and `noteOpenCodeLaunch`, `markOpenCodeBackground`,
//! `foldOpenCodeChildUpdate` for OpenCode `childSessionUpdates`). [`Subagents`] is the per-client part of
//! `AcpAgentClient` (`#subagents`, `#subagentThreads`, `#openCodeLaunches`, `#emitSubagents`).
//! Subagents stay JSON, shaped as `ConversationSubagent`. Claude task ids (`taskId`, the finished-turn list) do not
//! occur in ACP folds and are not kept.
use crate::acp_turn::Notification;
use codebot_runtime::js_text::{js_trim, utf16_len};
use codebot_runtime::turn_lifecycle::subagents::{
    clamp_conversation_subagents, end_subagent, push_subagent_report, push_subagent_step,
};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

/// `SUBAGENTS_UPDATED_METHOD`.
pub const SUBAGENTS_UPDATED_METHOD: &str = "turn/subagents/updated";
/// `OPENCODE_CHILD_UPDATE_METHOD`.
pub const OPENCODE_CHILD_UPDATE_METHOD: &str = "opencode/session/child_update";
/// `OPENCODE_CHILD_SESSION_UPDATES`: the `clientCapabilities._meta` key that asks OpenCode for child updates.
pub const OPENCODE_CHILD_SESSION_UPDATES: &str = "opencode/child-session-updates";
const OPENCODE_LAUNCH_LIMIT: usize = 24;
const OPENCODE_STREAM_LIMIT: usize = 2_000;

#[derive(Debug, Default)]
struct SubagentTurn {
    subagents: Vec<Value>,
    ended: bool,
}

/// `SubagentState` (insertion ordered like the TS maps).
#[derive(Debug, Default)]
pub struct SubagentState {
    turns: Vec<(String, SubagentTurn)>,
    turn_of: HashMap<String, String>,
    aliases: Vec<(String, String)>,
    streams: HashMap<String, Vec<(String, String)>>,
}

/// `SubagentChange`.
#[derive(Debug, Clone, PartialEq)]
pub struct SubagentChange {
    pub turn_id: String,
    pub subagents: Vec<Value>,
}

/// The fields of a tool call that the folds read (`AcpSubagentToolCall`): `rawInput`, `rawOutput` and `status`
/// are the merged values of the tool item, `content` is the update's own.
#[derive(Debug, Clone, Copy)]
pub struct ToolCall<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub status: Option<&'a str>,
    pub raw_input: Option<&'a Value>,
    pub raw_output: Option<&'a Value>,
    pub content: Option<&'a Value>,
}

fn text_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn is_running(subagent: &Value) -> bool {
    text_of(subagent, "status") == Some("running")
}

impl SubagentState {
    fn turn_at(&self, turn_id: &str) -> Option<usize> {
        self.turns.iter().position(|(id, _)| id == turn_id)
    }

    pub fn has_turn(&self, turn_id: &str) -> bool {
        self.turn_at(turn_id).is_some()
    }

    /// `subagentFor`.
    fn subagent_for(&mut self, id: &str) -> Option<&mut Value> {
        let turn_id = self.turn_of.get(id).filter(|turn| !turn.is_empty())?.clone();
        let at = self.turn_at(&turn_id)?;
        self.turns[at].1.subagents.iter_mut().find(|subagent| text_of(subagent, "id") == Some(id))
    }

    fn turn_of_id(&self, id: &str) -> Option<String> {
        self.turn_of.get(id).cloned()
    }

    /// `subagentChange`: the card of the turn; an ended turn whose subagents all stopped is forgotten.
    fn change(&mut self, turn_id: Option<&str>) -> Option<SubagentChange> {
        let turn_id = turn_id.filter(|turn| !turn.is_empty())?;
        let at = self.turn_at(turn_id)?;
        let turn = &self.turns[at].1;
        let subagents = clamp_conversation_subagents(&turn.subagents).unwrap_or_default();
        if turn.ended && turn.subagents.iter().all(|subagent| !is_running(subagent)) {
            let (_, turn) = self.turns.remove(at);
            for subagent in &turn.subagents {
                if let Some(id) = text_of(subagent, "id") {
                    self.turn_of.remove(id);
                    self.streams.remove(id);
                }
            }
            let turn_of = &self.turn_of;
            self.aliases.retain(|(_, id)| turn_of.contains_key(id));
        }
        Some(SubagentChange { turn_id: turn_id.to_string(), subagents })
    }

    /// `startSubagent`.
    fn start(&mut self, turn_id: &str, subagent: Value) -> Option<SubagentChange> {
        let id = text_of(&subagent, "id").unwrap_or("").to_string();
        match self.turn_at(turn_id) {
            Some(at) => self.turns[at].1.subagents.push(subagent),
            None => self.turns.push((turn_id.to_string(), SubagentTurn { subagents: vec![subagent], ended: false })),
        }
        self.turn_of.insert(id, turn_id.to_string());
        self.change(Some(turn_id))
    }

    /// `dropSubagent`.
    fn drop_subagent(&mut self, id: &str) -> Option<SubagentChange> {
        let turn_id = self.turn_of.get(id).filter(|turn| !turn.is_empty())?.clone();
        let at = self.turn_at(&turn_id)?;
        self.turns[at].1.subagents.retain(|subagent| text_of(subagent, "id") != Some(id));
        self.turn_of.remove(id);
        self.streams.remove(id);
        self.change(Some(&turn_id))
    }

    /// `endSubagentTurn`: the turn ended; its subagents stop, except the ones that run in the background.
    pub fn end_turn(&mut self, turn_id: &str, now: &str) -> Option<SubagentChange> {
        let at = self.turn_at(turn_id)?;
        let turn = &mut self.turns[at].1;
        turn.ended = true;
        let mut changed = false;
        for subagent in &mut turn.subagents {
            if subagent.get("background") != Some(&json!(true)) {
                changed = end_subagent(subagent, "stopped", now, None) || changed;
            }
        }
        let update = self.change(Some(turn_id));
        if changed { update } else { None }
    }

    /// `stopSubagents`: every running subagent (of `turn_ids` when given) stops.
    pub fn stop(&mut self, now: &str, turn_ids: Option<&HashSet<String>>) -> Vec<SubagentChange> {
        let ids: Vec<String> = self.turns.iter().map(|(id, _)| id.clone()).collect();
        let mut changes = Vec::new();
        for turn_id in ids {
            if turn_ids.is_some_and(|wanted| !wanted.contains(&turn_id)) {
                continue;
            }
            let Some(at) = self.turn_at(&turn_id) else { continue };
            let turn = &mut self.turns[at].1;
            turn.ended = true;
            let mut changed = false;
            for subagent in &mut turn.subagents {
                changed = end_subagent(subagent, "stopped", now, None) || changed;
            }
            let update = self.change(Some(&turn_id));
            if changed && let Some(update) = update {
                changes.push(update);
            }
        }
        changes
    }

    /// The running subagents of `turn_id` that run in the background.
    fn running_background(&self, turn_id: &str) -> impl Iterator<Item = &Value> {
        self.turn_at(turn_id)
            .map(|at| self.turns[at].1.subagents.as_slice())
            .unwrap_or(&[])
            .iter()
            .filter(|subagent| subagent.get("background") == Some(&json!(true)) && is_running(subagent))
    }
}

fn content_text(content: Option<&Value>) -> String {
    let Some(parts) = content.and_then(Value::as_array) else { return String::new() };
    parts
        .iter()
        .filter_map(|part| part.get("content").filter(|c| c.is_object()).and_then(|c| c.get("text")).and_then(Value::as_str))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn json_record(text: &str) -> Option<Map<String, Value>> {
    if !js_trim(text).starts_with('{') {
        return None;
    }
    match codebot_line_json::parse_value(text.as_bytes()) {
        Ok(Value::Object(record)) => Some(record),
        _ => None,
    }
}

/// `firstString`: the first field of `keys` that is a text with more than white space.
fn first_string(record: Option<&Map<String, Value>>, keys: &[&str]) -> Option<String> {
    let record = record?;
    keys.iter()
        .filter_map(|key| record.get(*key).and_then(Value::as_str))
        .find(|value| !js_trim(value).is_empty())
        .map(str::to_string)
}

fn subagent_tool_title(names: &[String], name: &str) -> Option<String> {
    for tool in names {
        if name == tool {
            return Some(String::new());
        }
        if let Some(rest) = name.strip_prefix(&format!("{tool}: ")) {
            return Some(js_trim(rest).to_string());
        }
    }
    None
}

fn result_text(raw_output: Option<&Value>, content: Option<&Value>) -> String {
    if let Some(Value::String(text)) = raw_output {
        return text.clone();
    }
    let field = match raw_output {
        Some(Value::Object(record)) => first_string(Some(record), &["output", "result", "text", "error", "message"]),
        _ => None,
    };
    field.unwrap_or_else(|| content_text(content))
}

/// `foldAcpSubagentTool`: a call of one of the flavor's `subagentTools` (`Agent`, `Agent: <title>`) starts, updates and
/// ends a subagent card. Calls that run in the background are not shown.
pub fn fold_acp_subagent_tool(state: &mut SubagentState, turn_id: &str, names: &[String], call: &ToolCall, now: &str) -> Option<SubagentChange> {
    let title = subagent_tool_title(names, call.name);
    let existing = state.subagent_for(call.id).is_some();
    let ended = matches!(call.status, Some("completed" | "failed"));
    if !existing && (title.is_none() || ended) {
        return None;
    }
    let input = match call.raw_input {
        Some(Value::Object(record)) => Some(record.clone()),
        _ if ended => None,
        _ => json_record(&content_text(call.content)),
    };
    let flag = |key: &str| input.as_ref().and_then(|record| record.get(key)) == Some(&json!(true));
    if flag("run_in_background") || flag("background") {
        return if existing { state.drop_subagent(call.id) } else { None };
    }
    let description = title
        .filter(|title| !title.is_empty())
        .or_else(|| first_string(input.as_ref(), &["description", "title"]))
        .unwrap_or_default();
    let prompt = first_string(input.as_ref(), &["prompt", "task", "goal"]);
    let agent_type = first_string(input.as_ref(), &["subagent_type", "agent", "role"]);
    if !existing {
        return state.start(
            turn_id,
            json!({
                "id": call.id,
                "title": description,
                "agentType": agent_type,
                "prompt": prompt,
                "status": "running",
                "startedAt": now,
                "endedAt": null,
                "steps": [],
                "error": null,
            }),
        );
    }
    let subagent = state.subagent_for(call.id)?;
    let mut changed = false;
    if is_running(subagent) {
        if !description.is_empty() && text_of(subagent, "title") != Some(description.as_str()) {
            subagent["title"] = json!(description);
            changed = true;
        }
        if let Some(prompt) = &prompt
            && text_of(subagent, "prompt") != Some(prompt.as_str())
        {
            subagent["prompt"] = json!(prompt);
            changed = true;
        }
        if let Some(agent_type) = &agent_type
            && text_of(subagent, "agentType") != Some(agent_type.as_str())
        {
            subagent["agentType"] = json!(agent_type);
            changed = true;
        }
    }
    match call.status {
        Some("completed") => {
            push_subagent_report(subagent, &result_text(call.raw_output, call.content));
            changed = end_subagent(subagent, "completed", now, None) || changed;
        }
        Some("failed") => {
            let text = result_text(call.raw_output, call.content);
            changed = end_subagent(subagent, "failed", now, Some(text.as_str()).filter(|t| !t.is_empty())) || changed;
        }
        _ => {}
    }
    if !changed {
        return None;
    }
    let turn = state.turn_of_id(call.id);
    state.change(turn.as_deref())
}

/// One OpenCode `task` call that will start a child session (`OpenCodeLaunch`).
#[derive(Debug, Clone, PartialEq)]
pub struct OpenCodeLaunch {
    title: String,
    prompt: Option<String>,
    agent_type: Option<String>,
    background: bool,
}

/// `noteOpenCodeLaunch`: remember the title, prompt and agent of a `task` call for the child session it starts.
pub fn note_open_code_launch(launches: &mut Vec<(String, OpenCodeLaunch)>, call: &ToolCall) {
    let input = match call.raw_input {
        Some(Value::Object(record)) => Some(record),
        _ => None,
    };
    let (Some(title), Some(prompt)) = (first_string(input, &["description"]), first_string(input, &["prompt"])) else { return };
    if input.and_then(|record| record.get("sessionID")).is_some_and(Value::is_string) {
        return;
    }
    let launch = OpenCodeLaunch {
        title,
        prompt: Some(prompt),
        agent_type: first_string(input, &["agent", "subagent_type"]),
        background: input.and_then(|record| record.get("background")) == Some(&json!(true)),
    };
    match launches.iter_mut().find(|(id, _)| id == call.id) {
        Some(entry) => entry.1 = launch,
        None => launches.push((call.id.to_string(), launch)),
    }
    while launches.len() > OPENCODE_LAUNCH_LIMIT {
        launches.remove(0);
    }
}

/// `markOpenCodeBackground`: a `task` call that returned while its child session still runs moves the card to the
/// background.
pub fn mark_open_code_background(state: &mut SubagentState, raw_output: Option<&Value>) -> Option<SubagentChange> {
    let metadata = raw_output.filter(|output| output.is_object())?.get("metadata").filter(|m| m.is_object())?;
    if text_of(metadata, "status") != Some("running") {
        return None;
    }
    let session = text_of(metadata, "sessionID")?;
    let subagent = state.subagent_for(session)?;
    if subagent.get("background").is_some_and(|b| b != &json!(false) && !b.is_null()) || !is_running(subagent) {
        return None;
    }
    subagent["background"] = json!(true);
    let id = text_of(subagent, "id").unwrap_or("").to_string();
    let turn = state.turn_of_id(&id);
    state.change(turn.as_deref())
}

fn acp_step_kind(kind: Option<&Value>) -> &'static str {
    match kind.and_then(Value::as_str) {
        Some("read") => "read",
        Some("search") => "search",
        Some("edit" | "delete" | "move") => "edit",
        Some("execute") => "command",
        Some("fetch") => "web",
        Some("think") => "thinking",
        _ => "tool",
    }
}

fn take_launch(launches: &mut Vec<(String, OpenCodeLaunch)>, title: &str) -> Option<OpenCodeLaunch> {
    let at = launches.iter().position(|(_, launch)| launch.title == title)?;
    Some(launches.remove(at).1)
}

/// `foldOpenCodeChildUpdate`: the status, tool calls and text of an OpenCode child session on its subagent card.
pub fn fold_open_code_child_update(
    state: &mut SubagentState,
    launches: &mut Vec<(String, OpenCodeLaunch)>,
    turn_id: Option<&str>,
    params: &Value,
    now: &str,
) -> Option<SubagentChange> {
    if !params.is_object() {
        return None;
    }
    let child_id = text_of(params, "childSessionId")?.to_string();
    let nested = params.get("depth").and_then(Value::as_f64).is_some_and(|depth| depth > 1.0);
    let alias_of = |state: &SubagentState, id: &str| state.aliases.iter().find(|(alias, _)| alias == id).map(|(_, top)| top.clone());
    if nested
        && let Some(parent) = text_of(params, "parentSessionId")
        && alias_of(state, &child_id).is_none()
    {
        let top = alias_of(state, parent).unwrap_or_else(|| parent.to_string());
        if state.turn_of.contains_key(&top) {
            state.aliases.push((child_id.clone(), top));
        }
    }
    let id = alias_of(state, &child_id).unwrap_or(child_id);
    let child_title = text_of(params, "title").unwrap_or("").to_string();
    let known = state.subagent_for(&id).is_some();
    if text_of(params, "type") == Some("status") {
        if nested {
            return None;
        }
        let status = text_of(params, "status");
        if matches!(status, Some("created" | "running")) {
            if known {
                let subagent = state.subagent_for(&id)?;
                if is_running(subagent) {
                    return None;
                }
                subagent["status"] = json!("running");
                subagent["endedAt"] = Value::Null;
                subagent["error"] = Value::Null;
                let turn = state.turn_of_id(&id);
                return state.change(turn.as_deref());
            }
            let turn_id = turn_id.filter(|turn| !turn.is_empty())?;
            let launch = take_launch(launches, &child_title);
            let mut subagent = json!({
                "id": id,
                "title": child_title,
                "agentType": launch.as_ref().and_then(|l| l.agent_type.clone()),
                "prompt": launch.as_ref().and_then(|l| l.prompt.clone()),
                "status": "running",
                "startedAt": now,
                "endedAt": null,
                "steps": [],
                "error": null,
            });
            if launch.as_ref().is_some_and(|l| l.background) {
                subagent["background"] = json!(true);
            }
            return state.start(turn_id, subagent);
        }
        if !known {
            return None;
        }
        state.streams.remove(&id);
        let error = params.get("error").filter(|e| e.is_object()).and_then(|e| text_of(e, "message")).map(str::to_string);
        let subagent = state.subagent_for(&id)?;
        let ended = match status {
            Some("completed") => end_subagent(subagent, "completed", now, None),
            Some("failed") => end_subagent(subagent, "failed", now, error.as_deref()),
            Some("interrupted") => end_subagent(subagent, "stopped", now, None),
            _ => false,
        };
        if !ended {
            return None;
        }
        let turn = state.turn_of_id(&id);
        return state.change(turn.as_deref());
    }
    let update = params.get("update").filter(|u| u.is_object())?;
    if text_of(params, "type") != Some("update") || !known || !state.subagent_for(&id).is_some_and(|s| is_running(s)) {
        return None;
    }
    let session_update = text_of(update, "sessionUpdate");
    if matches!(session_update, Some("tool_call" | "tool_call_update")) {
        let tool_call = text_of(update, "toolCallId")?.to_string();
        let subagent = state.subagent_for(&id)?;
        let previous = subagent
            .get("steps")
            .and_then(Value::as_array)
            .and_then(|steps| steps.iter().find(|step| text_of(step, "id") == Some(tool_call.as_str())))
            .cloned();
        let input = update.get("rawInput").and_then(Value::as_object);
        let title = text_of(update, "title").unwrap_or("");
        let target = first_string(input, &["command", "cmd", "filePath", "path", "pattern", "query", "url"]).unwrap_or_else(|| {
            match title.strip_prefix(&format!("{child_title}: ")).filter(|_| !child_title.is_empty()) {
                Some(rest) => rest.to_string(),
                None => title.to_string(),
            }
        });
        let kind = match (&previous, update.get("kind")) {
            (Some(previous), None) => text_of(previous, "kind").unwrap_or("").to_string(),
            (_, kind) => acp_step_kind(kind).to_string(),
        };
        let text = if !target.is_empty() {
            target
        } else {
            previous.as_ref().and_then(|p| text_of(p, "text")).unwrap_or("").to_string()
        };
        if let Some(previous) = &previous
            && text_of(previous, "kind") == Some(kind.as_str())
            && text_of(previous, "text") == Some(js_trim(&text))
        {
            return None;
        }
        if let Some(streams) = state.streams.get_mut(&id) {
            streams.clear();
        }
        let subagent = state.subagent_for(&id)?;
        if !push_subagent_step(subagent, &tool_call, &kind, &text) {
            return None;
        }
        let turn = state.turn_of_id(&id);
        return state.change(turn.as_deref());
    }
    let kind = match session_update {
        Some("agent_message_chunk") => "text",
        Some("agent_thought_chunk") => "thinking",
        _ => return None,
    };
    let chunk = update.get("content").filter(|c| c.is_object()).and_then(|c| text_of(c, "text")).unwrap_or("");
    if chunk.is_empty() {
        return None;
    }
    let streams = state.streams.entry(id.clone()).or_default();
    let prefix = format!("{id}:{kind}:");
    let step_id = match text_of(update, "messageId") {
        Some(message) => format!("{prefix}{message}"),
        None => streams.iter().map(|(key, _)| key.clone()).find(|key| key.starts_with(&prefix)).unwrap_or_else(|| format!("{prefix}{now}")),
    };
    let previous = streams.iter().find(|(key, _)| *key == step_id).map(|(_, text)| text.clone()).unwrap_or_default();
    if utf16_len(&previous) >= OPENCODE_STREAM_LIMIT {
        return None;
    }
    let joined = format!("{previous}{chunk}");
    match streams.iter_mut().find(|(key, _)| *key == step_id) {
        Some(entry) => entry.1 = joined.clone(),
        None => streams.push((step_id.clone(), joined.clone())),
    }
    let subagent = state.subagent_for(&id)?;
    let started = !subagent.get("steps").and_then(Value::as_array).is_some_and(|steps| steps.iter().any(|s| text_of(s, "id") == Some(step_id.as_str())));
    let pushed = push_subagent_step(subagent, &step_id, kind, &joined);
    if !(pushed && started) {
        return None;
    }
    let turn = state.turn_of_id(&id);
    state.change(turn.as_deref())
}

/// The subagent part of one ACP client: the cards, the thread of each turn with cards (`#subagentThreads`) and the
/// OpenCode launches. Each method returns the `turn/subagents/updated` notifications to emit, in order.
#[derive(Debug, Default)]
pub struct Subagents {
    state: SubagentState,
    threads: Vec<(String, String)>,
    launches: Vec<(String, OpenCodeLaunch)>,
}

impl Subagents {
    fn set_thread(&mut self, turn_id: &str, thread_id: &str) {
        match self.threads.iter_mut().find(|(turn, _)| turn == turn_id) {
            Some(entry) => entry.1 = thread_id.to_string(),
            None => self.threads.push((turn_id.to_string(), thread_id.to_string())),
        }
    }

    fn forget_thread_of(&mut self, turn_id: &str) {
        self.threads.retain(|(turn, _)| turn != turn_id);
    }

    /// `#emitSubagents`.
    fn emit(&mut self, change: Option<SubagentChange>) -> Option<Notification> {
        let change = change?;
        let thread = self.threads.iter().find(|(turn, _)| *turn == change.turn_id).map(|(_, thread)| thread.clone());
        if !self.state.has_turn(&change.turn_id) {
            self.forget_thread_of(&change.turn_id);
        }
        let thread = thread?;
        Some(Notification {
            method: SUBAGENTS_UPDATED_METHOD.into(),
            params: json!({"threadId": thread, "turnId": change.turn_id, "subagents": change.subagents}),
        })
    }

    /// `#foldSubagentTool`: a tool call update of `turn_id` in `thread_id`.
    pub fn fold_tool(&mut self, tools: Option<&[String]>, child_sessions: bool, thread_id: &str, turn_id: &str, call: &ToolCall, now: &str) -> Vec<Notification> {
        let mut out = Vec::new();
        if let Some(names) = tools {
            self.set_thread(turn_id, thread_id);
            let change = fold_acp_subagent_tool(&mut self.state, turn_id, names, call, now);
            out.extend(self.emit(change));
        }
        if child_sessions {
            note_open_code_launch(&mut self.launches, call);
            if call.status == Some("completed") {
                let change = mark_open_code_background(&mut self.state, call.raw_output);
                out.extend(self.emit(change));
            }
        }
        out
    }

    /// The end of a turn (`#completeTurn`): its subagents stop, except the background ones.
    pub fn end_turn(&mut self, turn_id: &str, now: &str) -> Vec<Notification> {
        let change = self.state.end_turn(turn_id, now);
        let out: Vec<Notification> = self.emit(change).into_iter().collect();
        if !self.state.has_turn(turn_id) {
            self.forget_thread_of(turn_id);
        }
        out
    }

    /// `#stopSubagents`: the client stopped or its agent ended.
    pub fn stop_all(&mut self, now: &str) -> Vec<Notification> {
        let changes = self.state.stop(now, None);
        let out = changes.into_iter().filter_map(|change| self.emit(Some(change))).collect();
        self.launches.clear();
        out
    }

    /// `#stopThreadSubagents`: the thread's session closed.
    pub fn stop_thread(&mut self, thread_id: &str, now: &str) -> Vec<Notification> {
        let turns: HashSet<String> = self.threads.iter().filter(|(_, owner)| owner == thread_id).map(|(turn, _)| turn.clone()).collect();
        if turns.is_empty() {
            return Vec::new();
        }
        let changes = self.state.stop(now, Some(&turns));
        let out = changes.into_iter().filter_map(|change| self.emit(Some(change))).collect();
        for turn in &turns {
            if !self.state.has_turn(turn) {
                self.forget_thread_of(turn);
            }
        }
        out
    }

    /// An `opencode/session/child_update` notification; `turn` is the running turn of the root session's thread.
    pub fn child_update(&mut self, thread_id: Option<&str>, turn_id: Option<&str>, params: &Value, now: &str) -> Vec<Notification> {
        if let (Some(thread), Some(turn)) = (thread_id, turn_id) {
            self.set_thread(turn, thread);
        }
        let change = fold_open_code_child_update(&mut self.state, &mut self.launches, turn_id, params, now);
        self.emit(change).into_iter().collect()
    }

    /// `#runningBackgroundSubagents`: the start times of the running background subagents of the thread.
    pub fn running_background_starts(&self, thread_id: &str) -> Vec<String> {
        self.threads
            .iter()
            .filter(|(_, owner)| owner == thread_id)
            .flat_map(|(turn, _)| self.state.running_background(turn).filter_map(|s| text_of(s, "startedAt").map(str::to_string)).collect::<Vec<_>>())
            .collect()
    }
}

/// `new Date().toISOString()`.
pub fn now_iso() -> String {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0);
    codebot_runtime::routine_timer::iso_ms(ms)
}

/// What a turn of a flavor with subagent cards needs: the client's [`Subagents`], the flavor's `subagentTools` and
/// its `childSessionUpdates` flag.
#[derive(Debug, Clone)]
pub struct SubagentHook {
    pub book: std::sync::Arc<std::sync::Mutex<Subagents>>,
    pub tools: Option<Vec<String>>,
    pub child_sessions: bool,
}

impl SubagentHook {
    pub fn fold_tool(&self, thread_id: &str, turn_id: &str, call: &ToolCall) -> Vec<Notification> {
        let now = now_iso();
        self.book.lock().unwrap().fold_tool(self.tools.as_deref(), self.child_sessions, thread_id, turn_id, call, &now)
    }

    pub fn end_turn(&self, turn_id: &str) -> Vec<Notification> {
        let now = now_iso();
        self.book.lock().unwrap().end_turn(turn_id, &now)
    }
}
