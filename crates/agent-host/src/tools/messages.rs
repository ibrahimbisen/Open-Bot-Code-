//! The tools on the messages of the chat: `react_to_user_message` (`#react`) and `pin_message` (`#pin`).
use super::call::param;
use super::dispatch::Cx;
use super::env::Res;
use codebot_runtime::tools::{ToolError, tool_failure, tool_result};
use serde_json::{Value, json};

/// `PIN_REFUSALS`.
fn pin_refusal(refused: &str) -> Option<&'static str> {
    Some(match refused {
        "not-found" => "That message cannot be pinned: it is still streaming, it is a status line, or it was deleted.",
        "limit" => "This chat has 50 pins, the most it keeps. Ask the user which pin to remove, or unpin one of yours.",
        "pinned-by-person" => "A person pinned that message. Only a person can unpin it; tell the user.",
        "not-pinnable-chat" => "This chat keeps no pins. Pins are only in your own chat and its side threads.",
        _ => return None,
    })
}

/// The text of a pin in the answer: `text.slice(0, 160)` (a surrogate pair that the cut splits becomes U+FFFD; the TS
/// keeps the lone half).
const PIN_TEXT_UNITS: usize = 160;

fn js_slice(text: &str, units: usize) -> String {
    let code: Vec<u16> = text.encode_utf16().take(units).collect();
    String::from_utf16_lossy(&code)
}

/// The ids of the user messages of the turn, in order.
fn user_deliveries(cx: &Cx<'_>, sender: &str, turn_id: &str) -> Res<Vec<String>> {
    Ok(cx
        .env
        .find_deliveries_by_turn(sender, turn_id)?
        .iter()
        .filter(|context| context.pointer("/delivery/sender/kind").and_then(Value::as_str) == Some("user"))
        .map(|context| context.pointer("/delivery/id").and_then(Value::as_str).unwrap_or_default().to_string())
        .collect())
}

/// `#react(params, senderAgentId)`.
pub async fn react(cx: &Cx<'_>, params: &Value, sender: &str) -> Res<Value> {
    let env = cx.env;
    let emoji = params.get("arguments").filter(|args| args.is_object()).and_then(|args| args.get("emoji"));
    if !codebot_db::validators::is_message_reaction(emoji) {
        return Err(ToolError::failed("emoji must be exactly one complete Unicode emoji."));
    }
    let emoji = emoji.and_then(Value::as_str).unwrap_or_default();
    let thread_id = param(params, "threadId");
    if env.is_execution_thread(&env.public_thread_id(sender, thread_id)?)? {
        return Ok(tool_failure(
            "Reactions show only in your own chat, not in this thread. Do not react here; answer in text if needed.",
        ));
    }
    let Some(delivery) = user_deliveries(cx, sender, param(params, "turnId"))?.pop() else {
        return Err(ToolError::failed("Only the current user message can receive an agent reaction."));
    };
    env.set_reaction(sender, &delivery, &json!({ "kind": "agent", "agentId": sender }), emoji).await?;
    let snapshot = env.ensure_snapshot(sender, thread_id)?;
    let snapshot = env.sync_mailbox_messages(&snapshot)?;
    env.emit_conversation(&snapshot)?;
    Ok(tool_result(&json!({ "status": "reacted", "messageId": delivery, "emoji": emoji })))
}

/// `#pin(params, senderAgentId)`.
pub async fn pin(cx: &Cx<'_>, params: &Value, sender: &str) -> Res<Value> {
    let env = cx.env;
    let args = params.get("arguments").filter(|args| args.is_object());
    let quote = args
        .and_then(|args| args.get("quote"))
        .and_then(Value::as_str)
        .map(|quote| super::schema::js_trim(quote).to_string())
        .unwrap_or_default();
    let pinned = args.and_then(|args| args.get("pinned")) != Some(&Value::Bool(false));
    let thread_id = env.public_thread_id(sender, param(params, "threadId"))?;
    let turn_messages = user_deliveries(cx, sender, param(params, "turnId"))?;
    let target = if quote.is_empty() {
        turn_messages.last().cloned()
    } else {
        env.pins_find_by_quote(sender, &thread_id, &quote, &turn_messages, pinned)?
            .and_then(|message| message.get("id").and_then(Value::as_str).map(str::to_string))
    };
    let Some(target) = target.filter(|target| !target.is_empty()) else {
        return Ok(tool_failure(&if quote.is_empty() {
            "This turn has no user message. Pass quote with a short exact part of the message to pin.".to_string()
        } else {
            format!(
                "No {} message of this chat contains that quote. Copy a short exact part of the message text and call this again.",
                if pinned { "finished" } else { "pinned" }
            )
        }));
    };
    let result = env
        .pins_set_by_agent(&json!({ "agentId": sender, "threadId": thread_id, "messageId": target, "pinned": pinned }))
        .await?;
    if let Some(refused) = result.get("refused").and_then(Value::as_str).filter(|refused| !refused.is_empty()) {
        return Ok(match pin_refusal(refused) {
            Some(message) => tool_failure(message),
            None => json!({ "success": false, "contentItems": [{ "type": "inputText", "text": "{}" }] }),
        });
    }
    let task_id = env.task_for_thread(&thread_id)?;
    let pins: Vec<Value> = result
        .pointer("/snapshot/pins")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|pin| match (pin.get("taskId"), &task_id) {
            (Some(Value::Null), None) => true,
            (Some(Value::String(pin_task)), Some(task)) => pin_task == task,
            _ => false,
        })
        .map(|pin| {
            let by = pin.get("pinnedBy").unwrap_or(&Value::Null);
            let pinned_by = if by.get("kind").and_then(Value::as_str) == Some("agent") {
                if by.get("agentId").and_then(Value::as_str) == Some(sender) { "you" } else { "agent" }
            } else {
                "person"
            };
            json!({
                "text": js_slice(pin.get("text").and_then(Value::as_str).unwrap_or_default(), PIN_TEXT_UNITS),
                "pinnedBy": pinned_by,
            })
        })
        .collect();
    Ok(tool_result(&json!({
        "status": if pinned { "pinned" } else { "unpinned" },
        "messageId": target,
        "pinsInThisChat": pins,
    })))
}
