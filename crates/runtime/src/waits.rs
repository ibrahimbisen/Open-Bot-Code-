//! The pure parts of `agent-waits/agent-waits.ts`: the prompt text of woken waits, which waits a routine run wakes,
//! and the JSON text of the `await_event`, `list_waits` and `close_wait` tool answers.
//!
//! The store and the mailbox stay with the caller. It passes what it read (is the wake delivery still pending, does the
//! request message exist, which task it came from, whether that task is a side thread) and applies the result.
//! Tool answers are `{ success, text }`; `text` is `JSON.stringify` of the TS object, keys in the same order.
use crate::service::{INVALID_PARAMS, ServiceError};
use serde_json::{Value, json};

pub const AWAIT_EVENT_TOOL: &str = "await_event";
pub const CLOSE_WAIT_TOOL: &str = "close_wait";
pub const LIST_WAITS_TOOL: &str = "list_waits";
const NEAR_LIMIT_MARGIN: i64 = 3;
/// `sourceText("error.backend.agentWaitGone")`.
pub const AGENT_WAIT_GONE: &str = "This wait is not open. The agent closed it, or someone cancelled it.";

fn text<'a>(wait: &'a Value, key: &str) -> &'a str {
    wait.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `wokenWaitsPromptText`.
pub fn woken_waits_prompt_text(waits: &[Value]) -> Option<String> {
    if waits.is_empty() {
        return None;
    }
    let mut lines = vec![
        "--- open waits that this run wakes ---".to_string(),
        format!(
            "You opened these waits with codebot.{AWAIT_EVENT_TOOL}. Continue each request with what this run brings. When a request is done, or can no longer be done, tell the user and call codebot.{CLOSE_WAIT_TOOL} with its wait id. To wait for the next run again, leave the wait open."
        ),
    ];
    for wait in waits {
        lines.push(String::new());
        lines.push(format!("Wait ID: {}", text(wait, "id")));
        lines.push(format!("Opened: {}", text(wait, "createdAt")));
        lines.push(format!("Your note: {}", text(wait, "note")));
        lines.push("The request it continues:".to_string());
        lines.push(text(wait, "requestText").to_string());
    }
    lines.push("--- end of open waits ---".to_string());
    Some(lines.join("\n"))
}

/// What the caller read for one candidate wait.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: String,
    /// The wait has a wake delivery and that delivery is queued, starting or running.
    pub wake_pending: bool,
    /// The request message still exists.
    pub request_known: bool,
    /// `mailbox.taskIdForDelivery(requestMessageId)`.
    pub task_id: Option<String>,
    /// `hooks.isSideThread(agentId, taskId)` for that task.
    pub task_is_side: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Woken {
    /// Waits woken in this run (`markWoken` with the delivery id).
    pub in_run: Vec<String>,
    /// Waits that belong to another request chat, grouped by chat (`None` = the main chat), in first-seen order.
    pub in_request_chats: Vec<(Option<String>, Vec<String>)>,
}

/// `AgentWaits.wakeForRun` without the store: `candidates` are the waits the TS code would loop over
/// (the named wait if `wait_id` is set and found, else the waits of the routine run).
pub fn wake_for_run(candidates: &[Candidate], run_task_id: Option<&str>) -> Woken {
    let mut woken = Woken::default();
    for wait in candidates {
        if wait.wake_pending {
            continue;
        }
        // `#requestChatOf`: undefined when the request is gone or its task is not a side thread, null for the main chat.
        let chat: Option<Option<&str>> = if !wait.request_known {
            None
        } else {
            match wait.task_id.as_deref() {
                None => Some(None),
                Some(task) if wait.task_is_side => Some(Some(task)),
                Some(_) => None,
            }
        };
        match chat {
            None => woken.in_run.push(wait.id.clone()),
            Some(chat) if chat == run_task_id => woken.in_run.push(wait.id.clone()),
            Some(chat) => {
                let key = chat.map(str::to_string);
                match woken.in_request_chats.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, ids)) => ids.push(wait.id.clone()),
                    None => woken.in_request_chats.push((key, vec![wait.id.clone()])),
                }
            }
        }
    }
    woken
}

/// `JSON.stringify` of an object whose keys keep this order.
fn ordered(pairs: Vec<(&str, Value)>) -> String {
    let parts: Vec<String> = pairs.into_iter().map(|(k, v)| format!("{}:{}", Value::String(k.to_string()), v_to_string(&v))).collect();
    format!("{{{}}}", parts.join(","))
}

fn v_to_string(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// `waitSummary` as the text of one JSON object.
fn wait_summary(wait: &Value) -> String {
    let get = |k: &str| wait.get(k).cloned().unwrap_or(Value::Null);
    ordered(vec![("waitId", get("id")), ("note", get("note")), ("openedAt", get("createdAt")), ("routineId", get("routineId")), ("wokenAt", get("wokenAt"))])
}

fn summaries(waits: &[Value]) -> String {
    format!("[{}]", waits.iter().map(wait_summary).collect::<Vec<_>>().join(","))
}

/// A tool answer: `contentItems[0].text` and `success`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolAnswer {
    pub success: bool,
    pub text: String,
}

/// The answer of `await_event` after the wait was opened (`open_waits` = the count after opening).
pub fn await_event_result(wait: &Value, open_waits: i64, limit: i64) -> ToolAnswer {
    let id = text(wait, "id");
    let routine = text(wait, "routineId");
    let mut pairs = vec![("waitId", json!(id)), ("openWaits", json!(open_waits)), ("limit", json!(limit))];
    if open_waits >= limit - NEAR_LIMIT_MARGIN {
        pairs.push((
            "nearLimit",
            json!(format!("You are close to the limit of open waits. Call codebot.{LIST_WAITS_TOOL} and close the waits whose request is done.")),
        ));
    }
    pairs.push((
        "wakes",
        if routine.is_empty() {
            json!("The next run of any of your routines wakes this wait, or a script event that names it.")
        } else {
            json!(format!("The next run of routine {routine} wakes this wait, or a script event that names it."))
        },
    ));
    pairs.push(("scriptEvent", json!(format!("A local script names the wait with \"waitId\": \"{id}\" next to \"payload\" in the body of its routine run request."))));
    pairs.push(("next", json!(format!("Say in one short sentence what you wait for, then end your turn. The run that wakes the wait repeats the request and your note in the chat where you opened the wait. Close the wait with codebot.close_wait when the request is done."))));
    ToolAnswer { success: true, text: ordered(pairs) }
}

/// `await_event` when the agent has too many open waits (`AgentWaitLimitError`).
pub fn await_limit_failure(message: &str, waits: &[Value]) -> ToolAnswer {
    let text = format!("{{\"error\":{},\"waits\":{}}}", Value::String(message.to_string()), summaries(waits));
    ToolAnswer { success: false, text }
}

pub fn list_waits_result(agent_id: &str, limit: i64, waits: &[Value]) -> ToolAnswer {
    let text = format!("{{\"agentId\":{},\"limit\":{limit},\"waits\":{}}}", Value::String(agent_id.to_string()), summaries(waits));
    ToolAnswer { success: true, text }
}

/// `close_wait`: `closed` = the store deleted the wait.
pub fn close_wait_result(wait_id: &str, closed: bool) -> ToolAnswer {
    if closed {
        ToolAnswer { success: true, text: format!("{{\"closed\":{}}}", Value::String(wait_id.to_string())) }
    } else {
        ToolAnswer { success: false, text: format!("{{\"error\":{}}}", Value::String(AGENT_WAIT_GONE.to_string())) }
    }
}

fn bad(message: impl Into<String>) -> ServiceError {
    ServiceError { code: INVALID_PARAMS, message: message.into() }
}

fn answer(a: ToolAnswer) -> Value {
    json!({ "success": a.success, "text": a.text })
}

fn waits_of(p: &Value) -> Vec<Value> {
    p.get("waits").and_then(Value::as_array).cloned().unwrap_or_default()
}

/// `runtime:waits.<name>`; `None` when the name is unknown.
pub fn call(name: &str, p: &Value) -> Option<Result<Value, ServiceError>> {
    Some(match name {
        "wokenPromptText" => Ok(woken_waits_prompt_text(&waits_of(p)).map_or(Value::Null, Value::String)),
        "wakeForRun" => (|| {
            let list = p.get("candidates").and_then(Value::as_array).ok_or_else(|| bad("Missing candidates."))?;
            let sides = p.get("taskIsSide").cloned().unwrap_or(Value::Null);
            let all: Vec<Candidate> = list
                .iter()
                .map(|c| {
                    let task_id = c.get("taskId").and_then(Value::as_str).map(str::to_string);
                    Candidate {
                        id: text(c, "id").to_string(),
                        wake_pending: c.get("wakePending").and_then(Value::as_bool).unwrap_or(false),
                        request_known: c.get("requestKnown").and_then(Value::as_bool).unwrap_or(false),
                        task_is_side: task_id.as_deref().is_some_and(|t| sides.get(t).and_then(Value::as_bool).unwrap_or(false)),
                        task_id,
                    }
                })
                .collect();
            let chosen: Vec<Candidate> = match p.get("waitId").and_then(Value::as_str) {
                Some(id) => all.into_iter().filter(|c| c.id == id).take(1).collect(),
                None => all,
            };
            let woken = wake_for_run(&chosen, p.get("runTaskId").and_then(Value::as_str));
            Ok(json!({ "inRun": woken.in_run, "inRequestChats": woken.in_request_chats }))
        })(),
        "awaitEventResult" => {
            let wait = p.get("wait").cloned().unwrap_or(Value::Null);
            let limit = p.get("limit").and_then(Value::as_i64).unwrap_or(0);
            Ok(match p.get("limitError").and_then(Value::as_str) {
                Some(message) => answer(await_limit_failure(message, &waits_of(p))),
                None => answer(await_event_result(&wait, p.get("openWaits").and_then(Value::as_i64).unwrap_or(0), limit)),
            })
        }
        "listResult" => Ok(answer(list_waits_result(text(p, "agentId"), p.get("limit").and_then(Value::as_i64).unwrap_or(0), &waits_of(p)))),
        "closeResult" => Ok(answer(close_wait_result(text(p, "waitId"), p.get("closed").and_then(Value::as_bool).unwrap_or(false)))),
        _ => return None,
    })
}
