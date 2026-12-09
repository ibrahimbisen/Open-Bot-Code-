//! The pure helpers of `agent-tasks/agent-tasks.ts` (exported from there for the recorder, no logic change):
//! `branchTitle`, `taskReportText`, `cutAnswer`, `taskTitle`, `startedTaskResult`, `messagedTaskResult`, `publicHold`,
//! `isStartedTask`, `runPages`, `branchFiles`. The store, mailbox and conversation stay with the caller.
//! Tool answers are `{ success, contentItems: [{ type, text }] }` with `text` = `JSON.stringify` (keys in TS order).
use crate::js_text::{js_regex, js_trim, utf16_len};
use crate::service::{INVALID_PARAMS, ServiceError};
use fancy_regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::OnceLock;

pub const TASK_REPORT_ANSWER_LIMIT: usize = 6000;
pub const TASK_REPORT_ERROR_LIMIT: usize = 500;
pub const BRANCH_NUMBER_ROOM: usize = 6;
/// `INPUT_LIMITS.agentTaskTitle`.
pub const AGENT_TASK_TITLE_LIMIT: usize = 120;
/// `TASK_REPORT_CUT_MARK` of delivery-content.
pub const TASK_REPORT_CUT_MARK: &str = "[…]";
const CHAT_VISUAL_ITEM_TYPE_PREFIX: &str = "visual-reply:";

/// `s.slice(0, n)` in UTF-16 units (a cut surrogate pair becomes U+FFFD).
fn slice_units(s: &str, n: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().take(n).collect();
    String::from_utf16_lossy(&units)
}

/// `fitAgentTaskTitle`.
pub fn fit_agent_task_title(title: &str) -> String {
    if utf16_len(title) > AGENT_TASK_TITLE_LIMIT {
        format!("{}…", slice_units(title, AGENT_TASK_TITLE_LIMIT - 1))
    } else {
        title.to_string()
    }
}

/// `branchTitle`.
pub fn branch_title(source_title: &str, titles: &[String]) -> String {
    let room = AGENT_TASK_TITLE_LIMIT - BRANCH_NUMBER_ROOM;
    let root = if utf16_len(source_title) > room { format!("{}…", slice_units(source_title, room - 1)) } else { source_title.to_string() };
    let prefix = format!("{root} #");
    let mut last: u64 = 1;
    for title in titles {
        let number = title.strip_prefix(&prefix).unwrap_or("");
        if (1..=4).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit()) {
            last = last.max(number.parse().unwrap_or(0));
        }
    }
    format!("{prefix}{}", last + 1)
}

/// `cutAnswer`.
pub fn cut_answer(answer: &str) -> String {
    if utf16_len(answer) <= TASK_REPORT_ANSWER_LIMIT {
        return answer.to_string();
    }
    format!("{}\n{TASK_REPORT_CUT_MARK}", slice_units(answer, TASK_REPORT_ANSWER_LIMIT))
}

/// `taskReportText`: `error` is `task.error`.
pub fn task_report_text(title: &str, error: Option<&str>, status: &str, answer: Option<&str>) -> String {
    if let Some(trimmed) = answer.map(js_trim).filter(|a| !a.is_empty()) {
        return cut_answer(trimmed);
    }
    if status == "failed" {
        if let Some(error) = error.filter(|e| !e.is_empty()) {
            return slice_units(error, TASK_REPORT_ERROR_LIMIT);
        }
    }
    title.to_string()
}

fn attachment_reference() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| js_regex(r"@\[([^\]\r\n]+)\]\(attachment:([^)\r\n]+)\)", true, false))
}

/// `expandAttachmentReferences(text)` without a resolver: the marker becomes its name.
pub fn expand_attachment_references(text: &str) -> String {
    attachment_reference().replace_all(text, "$1").into_owned()
}

/// `taskTitle`.
pub fn task_title(text: &str) -> String {
    let expanded = expand_attachment_references(text);
    let line = expanded.split('\n').map(js_trim).find(|part| !part.is_empty()).unwrap_or("");
    fit_agent_task_title(line)
}

/// `publicHold`.
pub fn public_hold(reason: Option<&str>) -> Option<&'static str> {
    match reason {
        None | Some("providers-not-ready") | Some("provider-start") => None,
        Some("task-limit") => Some("task-limit"),
        Some("agent-client-changing") | Some("provider-cli-replaced") | Some("endpoint-reload") => Some("agent-restarting"),
        Some("usage-limit") => Some("usage-limit"),
        Some("machine") => Some("server-busy"),
        Some("one-turn") => Some("one-turn"),
        Some("sign-in") => Some("sign-in"),
        Some(_) => Some("agent-busy"),
    }
}

/// `isStartedTask`: `origin === "agent" && routineId === null && branch === null`.
pub fn is_started_task(origin: &str, routine_id: Option<&str>, has_branch: bool) -> bool {
    origin == "agent" && routine_id.is_none() && !has_branch
}

fn tool_result(text: String) -> Value {
    json!({ "success": true, "contentItems": [{ "type": "inputText", "text": text }] })
}

#[derive(Serialize)]
struct Started<'a> {
    #[serde(rename = "taskId")]
    task_id: &'a str,
    title: &'a str,
    note: String,
}

/// `startedTaskResult`.
pub fn started_task_result(task_id: &str, title: &str, waiting: &[String]) -> Value {
    let note = "The task runs in its own conversation beside this chat, and the user can follow it in its tab. When its turn ends, CodeBot sends its final answer to your main chat as a task report. Start the other independent tasks now, do the quick parts yourself, tell the user in one sentence what runs, and end your turn. Do not wait for the task or read it to check progress.";
    let note = if waiting.is_empty() {
        note.to_string()
    } else {
        format!("{note} {} still wait for the result of their request: CodeBot sends them your answer to the task report as your reply. Do not send them a status or a result now.", waiting.join(", "))
    };
    tool_result(serde_json::to_string(&Started { task_id, title, note }).unwrap_or_default())
}

#[derive(Serialize)]
struct Messaged<'a> {
    #[serde(rename = "taskId")]
    task_id: &'a str,
    title: &'a str,
    state: &'a str,
    note: &'a str,
}

/// `messagedTaskResult`.
pub fn messaged_task_result(task_id: &str, title: &str, running: bool) -> Value {
    let state = if running { "queued after the current turn of the task" } else { "sent" };
    let note = "The task answers in its own conversation, and CodeBot sends that answer to your main chat as a task report. Continue with other work or end your turn.";
    tool_result(serde_json::to_string(&Messaged { task_id, title, state, note }).unwrap_or_default())
}

fn is_chat_visual_mime(mime: &str) -> bool {
    js_trim(mime.split(';').next().unwrap_or("")).to_lowercase() == "text/html"
}

/// `chatVisualReply(message) !== null`.
fn is_visual_reply(message: &Value) -> bool {
    let item_type = message.get("itemType").and_then(Value::as_str).unwrap_or("");
    if !item_type.starts_with(CHAT_VISUAL_ITEM_TYPE_PREFIX) {
        return false;
    }
    match message.get("attachments").and_then(Value::as_array).map(Vec::as_slice) {
        Some([only]) => only.get("mimeType").and_then(Value::as_str).is_some_and(is_chat_visual_mime),
        _ => false,
    }
}

/// `runPages`: the visual replies after the last user/agent message, one per distinct text (last one wins, first position).
pub fn run_pages(messages: &[Value]) -> Vec<Value> {
    let start = messages
        .iter()
        .rposition(|m| matches!(m.get("author").and_then(Value::as_str), Some("user") | Some("agent")))
        .map_or(0, |i| i + 1);
    let mut pages: Vec<(String, Value)> = Vec::new();
    for message in messages[start..].iter().filter(|m| is_visual_reply(m)) {
        let key = message.get("text").and_then(Value::as_str).unwrap_or("").to_string();
        match pages.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = message.clone(),
            None => pages.push((key, message.clone())),
        }
    }
    pages.into_iter().map(|(_, m)| m).collect()
}

/// `branchFiles`: attachments of every message plus its voice recording.
pub fn branch_files(messages: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for message in messages {
        if let Some(list) = message.get("attachments").and_then(Value::as_array) {
            out.extend(list.iter().cloned());
        }
        if let Some(voice) = message.get("voiceRecording").filter(|v| !v.is_null()) {
            out.push(voice.clone());
        }
    }
    out
}

fn bad(message: &str) -> ServiceError {
    ServiceError { code: INVALID_PARAMS, message: message.to_string() }
}

fn str_of<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str)
}

fn strings(p: &Value, key: &str) -> Vec<String> {
    p.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

fn messages(p: &Value) -> Result<&Vec<Value>, ServiceError> {
    p.get("messages").and_then(Value::as_array).ok_or_else(|| bad("Missing messages."))
}

pub fn call(name: &str, p: &Value) -> Option<Result<Value, ServiceError>> {
    Some(match name {
        "branchTitle" => Ok(Value::String(branch_title(str_of(p, "sourceTitle").unwrap_or(""), &strings(p, "titles")))),
        "taskReportText" => {
            let task = p.get("task").cloned().unwrap_or(Value::Null);
            Ok(Value::String(task_report_text(str_of(&task, "title").unwrap_or(""), str_of(&task, "error"), str_of(p, "status").unwrap_or(""), str_of(p, "answer"))))
        }
        "cutAnswer" => Ok(Value::String(cut_answer(str_of(p, "answer").unwrap_or("")))),
        "taskTitle" => Ok(Value::String(task_title(str_of(p, "text").unwrap_or("")))),
        "startedTaskResult" => {
            let task = p.get("task").cloned().unwrap_or(Value::Null);
            Ok(started_task_result(str_of(&task, "taskId").unwrap_or(""), str_of(&task, "title").unwrap_or(""), &strings(p, "waiting")))
        }
        "messagedTaskResult" => {
            let task = p.get("task").cloned().unwrap_or(Value::Null);
            Ok(messaged_task_result(str_of(&task, "taskId").unwrap_or(""), str_of(&task, "title").unwrap_or(""), p.get("running").and_then(Value::as_bool).unwrap_or(false)))
        }
        "publicHold" => Ok(public_hold(str_of(p, "reason")).map_or(Value::Null, |h| Value::String(h.to_string()))),
        "isStartedTask" => {
            let task = p.get("task").cloned().unwrap_or(Value::Null);
            let branch = task.get("branch").is_some_and(|b| !b.is_null());
            Ok(Value::Bool(is_started_task(str_of(&task, "origin").unwrap_or(""), str_of(&task, "routineId"), branch)))
        }
        "runPages" => messages(p).map(|m| Value::Array(run_pages(m))),
        "branchFiles" => messages(p).map(|m| Value::Array(branch_files(m))),
        _ => return None,
    })
}
