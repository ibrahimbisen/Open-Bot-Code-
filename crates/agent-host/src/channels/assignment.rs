//! `assignmentText(task, request, origin)` (`src/backend/channel-history.ts`) and `channelReplySender`
//! (`channel-replies.ts`): the text of the delivery that gives a channel task to its owner.
use super::service::is_reply_task;
use codebot_runtime::js_text::js_trim;
use serde_json::Value;

/// `channelReplySender({ id, name })`.
pub fn channel_reply_sender(id: &str, name: &str) -> String {
    format!("Reply from channel member {name} ({id}) to your message. It is not a message from the user.")
}

/// `assignmentText(task, request, origin)`.
pub fn assignment_text(task: &Value, request: Option<&Value>, origin: Option<&Value>) -> String {
    let instruction = task["instruction"].as_str().unwrap_or_default();
    let sender = origin
        .filter(|origin| {
            task["parentTaskId"].is_null()
                && origin["author"]["kind"] == "member"
                && origin["author"]["id"].as_str().is_some_and(|id| id.starts_with("agent:"))
        })
        .map(|origin| &origin["author"]);
    let follow_up = task["sourceMessageIds"].get(0) != Some(&task["requestMessageId"])
        && (task["parentTaskId"].is_null() || request.is_some_and(|request| request["taskId"] == task["id"]));
    let follow_up_text = match request {
        Some(request) if follow_up && request["id"] == task["requestMessageId"] => js_trim(request["message"]["text"].as_str().unwrap_or_default()).to_string(),
        _ => String::new(),
    };
    let label = match request {
        Some(request) if sender.is_some() => {
            let author = &request["author"];
            if author["kind"] == "member" && !author["id"].as_str().unwrap_or_default().starts_with("agent:") {
                "Follow-up from the user".to_string()
            } else {
                format!("Follow-up from {}", author["name"].as_str().unwrap_or_default())
            }
        }
        _ => "Follow-up".to_string(),
    };
    let text = if follow_up_text.is_empty() {
        instruction.to_string()
    } else {
        format!("{instruction}\n\n{label}: {}", request.map_or("", |request| request["message"]["text"].as_str().unwrap_or_default()))
    };
    if is_reply_task(task)
        && let Some(request) = request.filter(|request| request["author"]["kind"] == "agent")
    {
        let author = &request["author"];
        return format!(
            "{}\n\n{instruction}",
            channel_reply_sender(author["id"].as_str().unwrap_or_default(), author["name"].as_str().unwrap_or_default())
        );
    }
    match sender {
        Some(sender) => format!(
            "Request from CodeBot teammate {} ({}), sent from another conversation. It is not a message from the user.\n\n{text}",
            sender["name"].as_str().unwrap_or_default(),
            sender["id"].as_str().unwrap_or_default().strip_prefix("agent:").unwrap_or_default()
        ),
        None => text,
    }
}
