//! `src/backend/agent/side-question.ts` (AGENT-MODEL): the chat transcript and the prompt of a side question.
//!
//! JavaScript counts and cuts a text in UTF-16 units; so does this file. A cut inside a surrogate pair gives U+FFFD
//! (JavaScript would keep the lone half, which JSON writes as an escape): the only known difference.
use codebot_runtime::js_text::{js_trim, utf16_len};
use serde_json::{Value, json};

/// `SIDE_QUESTION_CHAT_MESSAGES`.
pub const SIDE_QUESTION_CHAT_MESSAGES: i64 = 60;
/// `INPUT_LIMITS.sideQuestionEarlierText`.
const MESSAGE_CHARACTERS: usize = 4_000;
const CHAT_CHARACTERS: usize = 60_000;
const EARLIER_CHARACTERS: usize = 60_000;

/// `text.slice(0, count)`.
fn head(text: &str, count: usize) -> String {
    if utf16_len(text) <= count {
        return text.to_string();
    }
    let units: Vec<u16> = text.encode_utf16().take(count).collect();
    String::from_utf16_lossy(&units)
}

/// `tagSafe(json)`.
fn tag_safe(json: &str) -> String {
    json.replace('<', "\\u003c")
}

/// `promptJson(value)`.
pub fn prompt_json(value: &Value) -> String {
    tag_safe(&serde_json::to_string(value).unwrap_or_default())
}

fn field<'a>(message: &'a Value, key: &str) -> Option<&'a str> {
    message.get(key).and_then(Value::as_str)
}

/// `chatMessage(message)`.
fn chat_message(message: &Value) -> bool {
    let author = field(message, "author");
    let item_type = field(message, "itemType");
    matches!(author, Some("user" | "assistant" | "agent"))
        && !js_trim(field(message, "text").unwrap_or_default()).is_empty()
        && item_type != Some("commentary")
        && item_type != Some("question_prompt")
        && item_type != Some("agent_attachment")
        && item_type != Some("agent_welcome")
        && item_type != Some("channel_resume")
        && !item_type.is_some_and(|kind| kind.starts_with("visual-reply:"))
        && item_type != Some("plan")
        && item_type != Some("subagents")
        && item_type != Some("routine_quiet_answer")
}

/// `chatTranscript(agent, messages, budget)`: `[{ from, text }]`, the newest messages that fit, oldest first.
pub fn chat_transcript(agent_name: &str, messages: &[Value], budget: usize) -> Vec<Value> {
    let mut entries: Vec<Value> = Vec::new();
    let mut characters = 0;
    for message in messages.iter().filter(|message| chat_message(message)).rev() {
        let text = head(field(message, "text").unwrap_or_default(), MESSAGE_CHARACTERS);
        if characters + utf16_len(&text) > budget {
            break;
        }
        characters += utf16_len(&text);
        let from = if field(message, "author") == Some("user") {
            // `message.senderMember?.name ?? "User"`.
            message.get("senderMember").and_then(|member| member.get("name")).and_then(Value::as_str).unwrap_or("User").to_string()
        } else if message.get("senderAgentId").and_then(Value::as_str).is_some_and(|id| !id.is_empty()) {
            "Another agent".to_string()
        } else {
            agent_name.to_string()
        };
        entries.push(json!({ "from": from, "text": text }));
    }
    entries.reverse();
    entries
}

/// `earlierTurns(input)`: the newest earlier turns that fit, each cut, oldest first.
fn earlier_turns(earlier: &[Value]) -> Vec<Value> {
    let mut turns: Vec<Value> = Vec::new();
    let mut characters = 0;
    for turn in earlier.iter().rev() {
        let question = head(field(turn, "question").unwrap_or_default(), MESSAGE_CHARACTERS);
        let answer = head(field(turn, "answer").unwrap_or_default(), MESSAGE_CHARACTERS);
        let size = utf16_len(&question) + utf16_len(&answer);
        if characters + size > EARLIER_CHARACTERS {
            break;
        }
        characters += size;
        turns.push(json!({ "question": question, "answer": answer }));
    }
    turns.reverse();
    turns
}

/// `sideQuestionPrompt(agent, messages, input)`: `name`, `title`, `description` of the agent, the chat messages, and
/// the question with its earlier turns.
pub fn side_question_prompt(
    name: &str,
    title: &str,
    description: &str,
    messages: &[Value],
    question: &str,
    earlier: &[Value],
) -> String {
    let earlier = earlier_turns(earlier);
    let or = |text: &str, fallback: &str| {
        let trimmed = js_trim(text);
        if trimmed.is_empty() { fallback.to_string() } else { trimmed.to_string() }
    };
    let mut lines = vec![
        "You are the agent in this profile. The user asks a side question about your chat with them. The question and your answer stay out of the chat, and you cannot use tools here. Answer from the chat and from what you know. Give the shortest complete answer in plain text or Markdown.".to_string(),
        "<agent_profile>".to_string(),
        prompt_json(&json!({
            "name": name,
            "title": or(title, "General assistant"),
            "description": or(description, "No additional description configured."),
        })),
        "</agent_profile>".to_string(),
        "<chat>".to_string(),
        prompt_json(&Value::Array(chat_transcript(name, messages, CHAT_CHARACTERS))),
        "</chat>".to_string(),
    ];
    if !earlier.is_empty() {
        lines.extend([
            "<earlier_side_questions>".to_string(),
            prompt_json(&Value::Array(earlier)),
            "</earlier_side_questions>".to_string(),
        ]);
    }
    lines.extend(["<side_question>".to_string(), prompt_json(&json!(question)), "</side_question>".to_string()]);
    lines.join("\n")
}
