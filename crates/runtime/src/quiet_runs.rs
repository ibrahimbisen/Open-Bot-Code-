//! `routine-quiet-runs.ts`: which turns of a routine / channel / teammate run stay silent, and how their answers are
//! settled in the conversation snapshot. Messages and snapshots are JSON (`ConversationMessage` fields: id, turnId,
//! author, itemType, text, attachments, imageGeneration, videoGeneration). Callbacks of the TS API (`followsUpOwnAnswer`,
//! `answered`) are passed as booleans (their answers). The snapshot functions edit `snapshot["messages"]` in place like TS.
//! Replayed against recorded results of the real functions (`tests/quiet_runs.rs`).
use crate::js_text::{js_regex, js_trim};
use crate::step_labels::bridged_tool_name;
use fancy_regex::Regex;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::OnceLock;

pub const ROUTINE_NO_UPDATE_MARKER: &str = "[[no-update]]";
const HERMES_SILENT_MARKER: &str = "[silent]";
pub const ROUTINE_NO_UPDATE_TOOL: &str = "routine_no_update";
pub const ROUTINE_QUIET_ANSWER_ITEM_TYPE: &str = "routine_quiet_answer";

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// JS truthiness of an optional JSON field.
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(t)) => !t.is_empty(),
        Some(_) => true,
    }
}

fn has_items(v: Option<&Value>) -> bool {
    v.and_then(Value::as_array).is_some_and(|a| !a.is_empty())
}

/// `isNoUpdateToolCall(item)`.
pub fn is_no_update_tool_call(item: &Value) -> bool {
    if bridged_tool_name(item).as_deref() == Some("codebot.routine_no_update") {
        return true;
    }
    let kind = s(item, "type").unwrap_or("");
    if kind == "toolCall" {
        return s(item, "name") == Some("mcp__codebot__routine_no_update");
    }
    (kind == "dynamicToolCall" || kind == "mcpToolCall") && s(item, "tool") == Some(ROUTINE_NO_UPDATE_TOOL)
}

/// `quietRoutineRun`: `kind` and `source` of the run.
pub fn quiet_routine_run(kind: Option<&str>, source: Option<&str>) -> bool {
    kind == Some("scheduled") || source == Some("script") || source == Some("webhook")
}

fn sender_is_other_agent(delivery: &Value) -> bool {
    let sender = &delivery["sender"];
    s(sender, "kind") == Some("agent") && sender.get("agentId") != delivery.get("recipientAgentId")
}

fn expects_reply_false(delivery: &Value) -> bool {
    delivery.get("expectsReply") == Some(&Value::Bool(false))
}

/// `quietTeammateDelivery(delivery, followsUpOwnAnswer)`.
pub fn quiet_teammate_delivery(delivery: &Value, follows_up_own_answer: bool) -> bool {
    sender_is_other_agent(delivery) && expects_reply_false(delivery) && (!truthy(delivery.get("replyToMessageId")) || follows_up_own_answer)
}

/// `answeredRequestId`.
pub fn answered_request_id(delivery: &Value) -> Option<String> {
    if s(&delivery["sender"], "kind") == Some("agent") && expects_reply_false(delivery) && truthy(delivery.get("replyToMessageId")) {
        return s(delivery, "replyToMessageId").map(str::to_string);
    }
    None
}

/// `teammateRequest`.
pub fn teammate_request(delivery: &Value) -> bool {
    sender_is_other_agent(delivery) && delivery.get("expectsReply") != Some(&Value::Bool(false)) && !truthy(delivery.get("replyToMessageId"))
}

/// `quietTeammateTurnDelivery(delivery, answered, followsUpOwnAnswer)`.
pub fn quiet_teammate_turn_delivery(delivery: &Value, answered: bool, follows_up_own_answer: bool) -> bool {
    quiet_teammate_delivery(delivery, follows_up_own_answer) || (teammate_request(delivery) && answered)
}

/// `isNoUpdateAnswer`.
pub fn is_no_update_answer(text: &str) -> bool {
    let answer = js_trim(text);
    answer == ROUTINE_NO_UPDATE_MARKER || answer.to_lowercase() == HERMES_SILENT_MARKER
}

pub fn is_work_note(message: &Value) -> bool {
    matches!(s(message, "itemType"), Some("commentary") | Some("plan") | Some("subagents"))
}

pub fn is_text_answer(message: &Value) -> bool {
    !is_work_note(message)
        && s(message, "itemType") != Some("question_prompt")
        && !has_items(message.get("attachments"))
        && !truthy(message.get("imageGeneration"))
        && !truthy(message.get("videoGeneration"))
}

fn text_of(message: &Value) -> &str {
    s(message, "text").unwrap_or("")
}

pub fn kept_quiet_answer(message: &Value) -> bool {
    is_text_answer(message) && !js_trim(text_of(message)).is_empty() && !is_no_update_answer(text_of(message))
}

fn carries_content(message: &Value) -> bool {
    s(message, "itemType") == Some("question_prompt")
        || !js_trim(text_of(message)).is_empty()
        || has_items(message.get("attachments"))
        || truthy(message.get("imageGeneration"))
        || truthy(message.get("videoGeneration"))
}

/// `isNarrationItemId(id, provider)`.
pub fn is_narration_item_id(id: Option<&str>, provider: Option<&str>) -> bool {
    static NARRATION: OnceLock<Regex> = OnceLock::new();
    static CODEX: OnceLock<Regex> = OnceLock::new();
    let Some(id) = id else { return false };
    if NARRATION.get_or_init(|| js_regex(r":(?:narration:\d+|assistant(?::\d+)?|text:\d+)$", true, false)).is_match(id).unwrap_or(false) {
        return true;
    }
    provider == Some("codex") && CODEX.get_or_init(|| js_regex(r"^msg_[0-9a-f]+$", true, false)).is_match(id).unwrap_or(false)
}

/// `showsNarration(text, shown)`.
pub fn shows_narration(text: &str, shown: &mut HashSet<String>) -> bool {
    static SPACES: OnceLock<Regex> = OnceLock::new();
    static CONTENT: OnceLock<Regex> = OnceLock::new();
    let collapsed = SPACES.get_or_init(|| js_regex(r"\s+", true, false)).replace_all(text, " ").into_owned();
    let key = js_trim(&collapsed).to_string();
    let content = CONTENT.get_or_init(|| js_regex(r"[\p{L}\p{N}]", true, false)).find_iter(&key).flatten().count();
    if content < 2 || shown.contains(&key) {
        return false;
    }
    shown.insert(key);
    true
}

/// `quietNarration(provider)`: the returned closure keeps the set of narrations already shown.
pub struct QuietNarration<'a> {
    provider: Option<&'a str>,
    shown: HashSet<String>,
}

impl<'a> QuietNarration<'a> {
    pub fn new(provider: Option<&'a str>) -> Self {
        QuietNarration { provider, shown: HashSet::new() }
    }

    pub fn is_narration(&mut self, message: &Value) -> bool {
        s(message, "author") == Some("assistant")
            && s(message, "itemType") == Some("commentary")
            && is_narration_item_id(s(message, "id"), self.provider)
            && !is_no_update_answer(text_of(message))
            && shows_narration(text_of(message), &mut self.shown)
    }
}

fn messages_mut(snapshot: &mut Value) -> &mut Vec<Value> {
    if !snapshot.get("messages").is_some_and(Value::is_array) {
        snapshot["messages"] = json!([]);
    }
    snapshot["messages"].as_array_mut().expect("array")
}

/// `settleQuietRoutineTurn(snapshot, turnId, noUpdateCalled, provider)`.
pub fn settle_quiet_routine_turn(snapshot: &mut Value, turn_id: &str, no_update_called: bool, provider: Option<&str>) -> bool {
    let messages = messages_mut(snapshot);
    let turn: Vec<usize> = (0..messages.len()).filter(|&i| s(&messages[i], "author") == Some("assistant") && s(&messages[i], "turnId") == Some(turn_id)).collect();
    let markers: HashSet<usize> = turn.iter().copied().filter(|&i| is_text_answer(&messages[i]) && (no_update_called || is_no_update_answer(text_of(&messages[i])))).collect();
    if markers.is_empty() && !no_update_called {
        return false;
    }
    let reported = turn.iter().any(|&i| !markers.contains(&i) && !is_work_note(&messages[i]) && carries_content(&messages[i]));
    let mut narration = QuietNarration::new(provider);
    let dropped: HashSet<usize> = if reported {
        markers
    } else {
        turn.iter().copied().filter(|&i| !kept_quiet_answer(&messages[i]) && !narration.is_narration(&messages[i])).collect()
    };
    for index in (0..messages.len()).rev() {
        if dropped.contains(&index) {
            messages.remove(index);
        } else if !reported && s(&messages[index], "turnId") == Some(turn_id) && s(&messages[index], "author") == Some("assistant") {
            messages[index]["itemType"] = json!(ROUTINE_QUIET_ANSWER_ITEM_TYPE);
        }
    }
    !reported
}

/// `quietRunStepsMessage(turnId, trace, noUpdateSteps)`.
pub fn quiet_run_steps_message(turn_id: &str, trace: &Value, no_update_steps: &HashSet<String>) -> Option<Value> {
    let steps = trace.get("steps").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let any = steps.iter().any(|step| {
        s(step, "kind") == Some("tool") && !js_trim(s(step, "text").unwrap_or("")).is_empty() && !s(step, "id").is_some_and(|id| no_update_steps.contains(id))
    });
    if !any {
        return None;
    }
    Some(json!({
        "id": format!("{turn_id}:quiet-steps"), "turnId": turn_id, "author": "assistant", "itemType": "commentary",
        "text": "", "createdAt": trace.get("startedAt").cloned().unwrap_or(Value::Null), "status": "completed"
    }))
}

/// `settleQuietChannelTurn(snapshot, turnId)`.
pub fn settle_quiet_channel_turn(snapshot: &mut Value, turn_id: &str) -> bool {
    let messages = messages_mut(snapshot);
    let answers: Vec<usize> = (0..messages.len())
        .filter(|&i| s(&messages[i], "author") == Some("assistant") && s(&messages[i], "turnId") == Some(turn_id) && !is_work_note(&messages[i]))
        .collect();
    if answers.iter().any(|&i| !is_text_answer(&messages[i])) {
        return false;
    }
    for i in answers {
        messages[i]["itemType"] = json!(ROUTINE_QUIET_ANSWER_ITEM_TYPE);
    }
    true
}

/// `writesNoAnswer(snapshot, turnId)`.
pub fn writes_no_answer(snapshot: &Value, turn_id: &str) -> bool {
    snapshot.get("messages").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]).iter().all(|m| {
        s(m, "author") != Some("assistant") || s(m, "turnId") != Some(turn_id) || is_work_note(m) || (is_text_answer(m) && !kept_quiet_answer(m))
    })
}

pub fn call(name: &str, p: &Value) -> Option<Result<Value, crate::service::ServiceError>> {
    let flag = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);
    let delivery = p.get("delivery").unwrap_or(&Value::Null);
    let turn = s(p, "turnId").unwrap_or("");
    Some(Ok(match name {
        "isNoUpdateToolCall" => json!(is_no_update_tool_call(p.get("item").unwrap_or(&Value::Null))),
        "quietRoutineRun" => json!(quiet_routine_run(s(p, "kind"), s(p, "source"))),
        "quietTeammateDelivery" => json!(quiet_teammate_delivery(delivery, flag("followsUpOwnAnswer"))),
        "answeredRequestId" => answered_request_id(delivery).map_or(Value::Null, Value::String),
        "teammateRequest" => json!(teammate_request(delivery)),
        "quietTeammateTurnDelivery" => json!(quiet_teammate_turn_delivery(delivery, flag("answered"), flag("followsUpOwnAnswer"))),
        "isNoUpdateAnswer" => json!(is_no_update_answer(s(p, "text").unwrap_or(""))),
        "isTextAnswer" => json!(is_text_answer(p.get("message").unwrap_or(&Value::Null))),
        "keptQuietAnswer" => json!(kept_quiet_answer(p.get("message").unwrap_or(&Value::Null))),
        "settleQuietRoutineTurn" => {
            let mut snapshot = p.get("snapshot").cloned().unwrap_or(Value::Null);
            let settled = settle_quiet_routine_turn(&mut snapshot, turn, flag("noUpdateCalled"), s(p, "provider"));
            json!({ "result": settled, "snapshot": snapshot })
        }
        "settleQuietChannelTurn" => {
            let mut snapshot = p.get("snapshot").cloned().unwrap_or(Value::Null);
            let settled = settle_quiet_channel_turn(&mut snapshot, turn);
            json!({ "result": settled, "snapshot": snapshot })
        }
        "writesNoAnswer" => json!(writes_no_answer(p.get("snapshot").unwrap_or(&Value::Null), turn)),
        "quietRunStepsMessage" => {
            let skip: HashSet<String> = p.get("noUpdateSteps").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
            quiet_run_steps_message(turn, p.get("trace").unwrap_or(&Value::Null), &skip).unwrap_or(Value::Null)
        }
        _ => return None,
    }))
}
