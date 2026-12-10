//! `src/backend/pi-messages.ts`: Pi messages as thread items, and the prompt of a `turn/start` or `turn/steer`.

use super::PiFailure;
use crate::acp_history::without_turn_context;
use base64::Engine;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

/// `INPUT_LIMITS.messageText`.
pub const MESSAGE_TEXT_LIMIT: usize = 100_000;

/// `piText(content)`: a string, or the text blocks of a content list joined by newlines.
pub fn pi_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// `getString(record, key)`.
pub fn get_string<'a>(record: Option<&'a Value>, key: &str) -> Option<&'a str> {
    record.filter(|value| value.is_object()).and_then(|value| value.get(key)).and_then(Value::as_str)
}

fn record_of(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

/// `text.slice(0, limit)` (UTF-16 units).
fn slice_units(text: &str, limit: usize) -> String {
    super::rpc::utf16_slice(text, limit)
}

/// `piShellCommand(tool, args)`: the `command` of a `bash` or `powershell` call, cut to the message limit.
pub fn pi_shell_command(tool: Option<&str>, args: Option<&Value>) -> Option<String> {
    let shell = matches!(tool, Some("bash" | "powershell"));
    let command = if shell { get_string(args, "command") } else { None };
    command.filter(|command| !command.is_empty()).map(|command| slice_units(command, MESSAGE_TEXT_LIMIT))
}

fn tool_value(tool: Option<&str>) -> Value {
    tool.map_or(Value::Null, |tool| Value::String(tool.to_string()))
}

/// `piMessageItems(message, id)`.
pub fn pi_message_items(message: &Value, id: &str) -> Vec<Value> {
    let role = get_string(Some(message), "role");
    let record = record_of(Some(message));
    match role {
        Some("user") => {
            let text = without_turn_context(&pi_text(record.and_then(|record| record.get("content"))));
            vec![json!({ "id": id, "type": "userMessage", "content": [{ "type": "text", "text": text }] })]
        }
        Some("toolResult") => {
            let failed = record.and_then(|record| record.get("isError")).is_some_and(js_truthy);
            vec![json!({
                "id": get_string(Some(message), "toolCallId").unwrap_or(id),
                "type": "dynamicToolCall",
                "tool": tool_value(get_string(Some(message), "toolName")),
                "status": if failed { "failed" } else { "completed" },
                "contentItems": [{ "type": "inputText", "text": pi_text(record.and_then(|record| record.get("content"))) }],
            })]
        }
        Some("assistant") => {
            let content: &[Value] =
                record.and_then(|record| record.get("content")).and_then(Value::as_array).map_or(&[], Vec::as_slice);
            let step = get_string(Some(message), "stopReason") == Some("toolUse")
                || content.iter().any(|block| block.is_object() && block.get("type").and_then(Value::as_str) == Some("toolCall"));
            let mut items = Vec::new();
            for (index, block) in content.iter().enumerate() {
                let Some(fields) = block.as_object() else { continue };
                let kind = fields.get("type").and_then(Value::as_str);
                if kind == Some("text")
                    && let Some(text) = fields.get("text").and_then(Value::as_str)
                {
                    items.push(json!({
                        "id": format!("{id}:text:{index}"),
                        "type": "agentMessage",
                        "text": text,
                        "phase": if step { "commentary" } else { "final_answer" },
                    }));
                }
                if kind == Some("thinking")
                    && let Some(thinking) = fields.get("thinking").and_then(Value::as_str)
                {
                    items.push(json!({
                        "id": format!("{id}:thinking:{index}"),
                        "type": "reasoning",
                        "text": thinking,
                        "summary": [thinking],
                    }));
                }
                if kind == Some("toolCall") {
                    let tool = get_string(Some(block), "name");
                    let mut item = Map::new();
                    item.insert(
                        "id".into(),
                        Value::String(get_string(Some(block), "id").map_or_else(|| format!("{id}:tool:{index}"), str::to_string)),
                    );
                    item.insert("type".into(), json!("dynamicToolCall"));
                    item.insert("tool".into(), tool_value(tool));
                    if let Some(arguments) = fields.get("arguments") {
                        item.insert("arguments".into(), arguments.clone());
                    }
                    if let Some(command) = pi_shell_command(tool, fields.get("arguments")) {
                        item.insert("command".into(), Value::String(command));
                    }
                    item.insert("status".into(), json!("inProgress"));
                    items.push(Value::Object(item));
                }
            }
            items
        }
        _ => Vec::new(),
    }
}

/// JS truthiness of a JSON value.
pub fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// What `piPrompt(params)` gives: the text and the inline images.
#[derive(Debug, Clone, PartialEq)]
pub struct PiPrompt {
    pub message: String,
    pub images: Vec<Value>,
}

impl PiPrompt {
    /// `{ type, ...prompt, message }` of a command: `message` keeps its place, `images` only when there are some.
    pub fn command(&self, kind: &str, message: &str) -> Map<String, Value> {
        let mut command = Map::new();
        command.insert("type".into(), Value::String(kind.to_string()));
        command.insert("message".into(), Value::String(message.to_string()));
        if !self.images.is_empty() {
            command.insert("images".into(), Value::Array(self.images.clone()));
        }
        command
    }
}

fn data_url() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"^data:(image/[a-zA-Z0-9.+-]+);base64,([a-zA-Z0-9+/=\r\n]+)$").expect("data URL"))
}

/// `piPrompt(params)`: text inputs joined by newlines; data URL images and local image files become inline images.
pub async fn pi_prompt(params: &Value) -> Result<PiPrompt, PiFailure> {
    let mut texts = Vec::new();
    let mut images = Vec::new();
    let inputs: &[Value] = params.get("input").and_then(Value::as_array).map_or(&[], Vec::as_slice);
    for input in inputs {
        if !input.is_object() {
            continue;
        }
        match input.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(text) = input.get("text").and_then(Value::as_str) {
                    texts.push(text.to_string());
                }
            }
            Some("image") => {
                let url = get_string(Some(input), "url").or_else(|| get_string(Some(input), "imageUrl")).unwrap_or("");
                let Some(caps) = data_url().captures(url) else {
                    return Err(PiFailure::Other("Pi requires an inline image.".into()));
                };
                let (Some(mime), Some(data)) = (caps.get(1), caps.get(2)) else {
                    return Err(PiFailure::Other("Pi requires an inline image.".into()));
                };
                images.push(json!({ "type": "image", "mimeType": mime.as_str(), "data": data.as_str() }));
            }
            Some("localImage") => {
                let Some(path) = get_string(Some(input), "path").filter(|path| !path.is_empty()) else {
                    return Err(PiFailure::Other("Pi image has no path.".into()));
                };
                let bytes = tokio::fs::read(path).await.map_err(|error| PiFailure::Other(node_fs_error(&error, "open", path)))?;
                let mime = crate::acp_prompt::mime_type_for_name(path);
                images.push(json!({
                    "type": "image",
                    "mimeType": mime,
                    "data": base64::engine::general_purpose::STANDARD.encode(bytes),
                }));
            }
            _ => {}
        }
    }
    Ok(PiPrompt { message: texts.join("\n"), images })
}

/// The text of a Node `fs` error: `ENOENT: no such file or directory, open '<path>'`.
pub fn node_fs_error(error: &std::io::Error, syscall: &str, path: &str) -> String {
    let (code, text) = match error.kind() {
        std::io::ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        std::io::ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        std::io::ErrorKind::AlreadyExists => ("EEXIST", "file already exists"),
        std::io::ErrorKind::IsADirectory => ("EISDIR", "illegal operation on a directory"),
        _ => return format!("{error}, {syscall} '{path}'"),
    };
    format!("{code}: {text}, {syscall} '{path}'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assistant_steps_are_commentary_and_tools_keep_their_ids() {
        let message = json!({
            "role": "assistant",
            "stopReason": "toolUse",
            "content": [
                { "type": "thinking", "thinking": "plan" },
                { "type": "text", "text": "running" },
                { "type": "toolCall", "id": "call-1", "name": "bash", "arguments": { "command": "ls" } },
                { "type": "toolCall", "name": "read" },
            ],
        });
        assert_eq!(
            pi_message_items(&message, "t:message:0"),
            vec![
                json!({ "id": "t:message:0:thinking:0", "type": "reasoning", "text": "plan", "summary": ["plan"] }),
                json!({ "id": "t:message:0:text:1", "type": "agentMessage", "text": "running", "phase": "commentary" }),
                json!({ "id": "call-1", "type": "dynamicToolCall", "tool": "bash", "arguments": { "command": "ls" }, "command": "ls", "status": "inProgress" }),
                json!({ "id": "t:message:0:tool:3", "type": "dynamicToolCall", "tool": "read", "status": "inProgress" }),
            ]
        );
    }

    #[test]
    fn tool_results_and_users_are_items() {
        let result = json!({ "role": "toolResult", "toolCallId": "c", "isError": true, "content": [{ "type": "text", "text": "a" }, { "type": "image" }, { "type": "text", "text": "b" }] });
        assert_eq!(
            pi_message_items(&result, "x"),
            vec![json!({ "id": "c", "type": "dynamicToolCall", "tool": null, "status": "failed", "contentItems": [{ "type": "inputText", "text": "a\nb" }] })]
        );
        let user = json!({ "role": "user", "content": "<codebot_steer>\nnote\n</codebot_steer>\nhello" });
        assert_eq!(pi_message_items(&user, "u")[0]["content"][0]["text"], json!("hello"));
    }
}
