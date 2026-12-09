//! Discord API objects to the normalized shapes of the relay contract (`discord-api.ts`).
use super::api::*;
use crate::js::{prefix_utf16, utf16_len};
use serde_json::Value;

const QUOTE_TEXT_LIMIT: usize = 8_000;
const EMBED_TEXT_LIMIT: usize = 16_000;

fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn non_empty<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a str> {
    value.and_then(|v| string(v, key)).filter(|s| !s.is_empty())
}

/// The name people see: the server nickname, the display name, the user name.
pub fn display_name(author: &Value, member: Option<&Value>) -> String {
    non_empty(member, "nick")
        .or_else(|| non_empty(Some(author), "global_name"))
        .or_else(|| non_empty(Some(author), "username"))
        .unwrap_or("unknown")
        .to_string()
}

pub fn clip(text: &str, limit: usize) -> String {
    if utf16_len(text) > limit {
        prefix_utf16(text, limit).to_string()
    } else {
        text.to_string()
    }
}

pub fn attachments(value: Option<&Value>) -> Vec<DiscordInboundAttachment> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let url = string(item, "url")?;
            if !url.starts_with("https://") {
                return None;
            }
            Some(DiscordInboundAttachment {
                id: string(item, "id")?.to_string(),
                filename: string(item, "filename")?.to_string(),
                content_type: string(item, "content_type").map(str::to_string),
                size: item.get("size").and_then(Value::as_u64).unwrap_or(0),
                url: url.to_string(),
            })
        })
        .take(DISCORD_ATTACHMENTS_LIMIT)
        .collect()
}

/// An embed as plain text: author, title, description, fields, footer, one per line.
pub fn embed_text(embed: &Value) -> String {
    let mut lines: Vec<String> = Vec::new();
    for (parent, key) in [("author", "name"), ("", "title"), ("", "description")] {
        let source = if parent.is_empty() {
            Some(embed)
        } else {
            embed.get(parent)
        };
        if let Some(text) = non_empty(source, key) {
            lines.push(text.to_string());
        }
    }
    for field in embed
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let (Some(name), Some(value)) = (string(field, "name"), string(field, "value")) {
            lines.push(format!("{name}: {value}"));
        }
    }
    if let Some(text) = non_empty(embed.get("footer"), "text") {
        lines.push(text.to_string());
    }
    clip(&lines.join("\n"), EMBED_TEXT_LIMIT)
}

pub fn embeds(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(embed_text)
        .filter(|text| !text.is_empty())
        .take(DISCORD_EMBEDS_LIMIT)
        .collect()
}

/// Where the text and files of a message are: the message, or the snapshot of a forwarded one.
fn content_source(message: &Value) -> (&Value, bool) {
    let forwarded = message
        .get("message_reference")
        .and_then(|r| r.get("type"))
        .and_then(Value::as_u64)
        == Some(1);
    if forwarded {
        if let Some(snapshot) = message
            .get("message_snapshots")
            .and_then(Value::as_array)
            .and_then(|s| s.first())
            && let Some(inner) = snapshot.get("message")
        {
            return (inner, true);
        }
        return (message, true);
    }
    (message, false)
}

/// The message this one replies to (a plain reply, not a forward).
fn reply_id(message: &Value) -> Option<String> {
    let reference = message.get("message_reference")?;
    if reference
        .get("type")
        .and_then(Value::as_u64)
        .is_some_and(|t| t != 0)
    {
        return None;
    }
    string(reference, "message_id").map(str::to_string)
}

pub fn is_bot(author: &Value) -> bool {
    author.get("bot").and_then(Value::as_bool).unwrap_or(false)
}

/// One entry of `listMessages`. `None` for a message the contract cannot describe.
pub fn history_message(message: &Value) -> Option<DiscordHistoryMessage> {
    let author = message.get("author")?;
    let (source, forwarded) = content_source(message);
    Some(DiscordHistoryMessage {
        id: string(message, "id")?.to_string(),
        author_id: string(author, "id")?.to_string(),
        author_name: display_name(author, message.get("member")),
        author_is_bot: is_bot(author),
        content: clip(string(source, "content").unwrap_or(""), QUOTE_TEXT_LIMIT),
        reply_to_id: reply_id(message),
        sent_at: string(message, "timestamp")?.to_string(),
        attachments: attachments(source.get("attachments")),
        embeds: embeds(source.get("embeds")),
        forwarded,
    })
}

fn quote_of(referenced: &Value) -> Option<DiscordInboundQuote> {
    let author = referenced.get("author")?;
    let (source, forwarded) = content_source(referenced);
    Some(DiscordInboundQuote {
        author_id: string(author, "id")?.to_string(),
        author_name: display_name(author, referenced.get("member")),
        content: clip(string(source, "content").unwrap_or(""), QUOTE_TEXT_LIMIT),
        sent_at: string(referenced, "timestamp")?.to_string(),
        attachments: attachments(source.get("attachments")),
        embeds: embeds(source.get("embeds")),
        forwarded,
    })
}

/// A `MESSAGE_CREATE` event as the relay would deliver it. `None` for system messages and forwards.
pub fn inbound_message(event: &Value) -> Option<DiscordInboundMessage> {
    let kind = event.get("type").and_then(Value::as_u64).unwrap_or(0);
    if kind != 0 && kind != 19 {
        return None;
    }
    if event
        .get("message_reference")
        .and_then(|r| r.get("type"))
        .and_then(Value::as_u64)
        == Some(1)
    {
        return None;
    }
    let author = event.get("author")?;
    let reply_to = match event.get("referenced_message") {
        Some(referenced) if referenced.is_object() => {
            let referenced_author = referenced.get("author");
            let author_is_bot = referenced_author.is_some_and(is_bot);
            Some(DiscordReplyTo {
                message_id: string(referenced, "id")?.to_string(),
                author_is_bot,
                root_id: if author_is_bot {
                    reply_id(referenced)
                } else {
                    None
                },
                quote: quote_of(referenced),
            })
        }
        _ => None,
    };
    Some(DiscordInboundMessage {
        id: string(event, "id")?.to_string(),
        channel_id: string(event, "channel_id")?.to_string(),
        author_id: string(author, "id")?.to_string(),
        author_name: display_name(author, event.get("member")),
        author_role_ids: event
            .get("member")
            .and_then(|m| m.get("roles"))
            .and_then(Value::as_array)
            .map(|roles| {
                roles
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .take(DISCORD_ROLES_LIMIT)
                    .collect()
            }),
        content: clip(string(event, "content").unwrap_or(""), 8_000),
        reply_to,
        attachments: attachments(event.get("attachments")),
        sent_at: string(event, "timestamp")?.to_string(),
    })
}

/// A button click (`INTERACTION_CREATE`, type 3) as the relay would deliver it.
pub fn inbound_interaction(event: &Value) -> Option<DiscordInboundInteraction> {
    if event.get("type").and_then(Value::as_u64) != Some(3) {
        return None;
    }
    let message = event.get("message")?;
    let user = event
        .get("member")
        .and_then(|m| m.get("user"))
        .or_else(|| event.get("user"))?;
    Some(DiscordInboundInteraction {
        id: string(event, "id")?.to_string(),
        channel_id: string(event, "channel_id")?.to_string(),
        message_id: string(message, "id")?.to_string(),
        reply_to_id: reply_id(message),
        user_id: string(user, "id")?.to_string(),
        custom_id: string(event.get("data")?, "custom_id")?.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_prefer_nickname_then_display_name() {
        let author = json!({"id": "1", "username": "ann_x", "global_name": "Ann"});
        assert_eq!(
            display_name(&author, Some(&json!({"nick": "Annie"}))),
            "Annie"
        );
        assert_eq!(display_name(&author, None), "Ann");
        assert_eq!(
            display_name(&json!({"id": "1", "username": "u"}), None),
            "u"
        );
    }

    #[test]
    fn a_reply_to_a_bot_post_carries_the_root_and_a_quote() {
        let event = json!({
            "id": "30", "channel_id": "5", "type": 19, "content": "<@9> more", "timestamp": "2026-01-01T00:00:00.000000+00:00",
            "author": {"id": "2", "username": "bob"}, "member": {"roles": ["7"]},
            "message_reference": {"message_id": "20"},
            "referenced_message": {"id": "20", "author": {"id": "9", "username": "bot", "bot": true}, "content": "answer",
                "timestamp": "2026-01-01T00:00:00.000000+00:00", "message_reference": {"message_id": "10"}}
        });
        let message = inbound_message(&event).unwrap();
        let reply = message.reply_to.unwrap();
        assert!(reply.author_is_bot);
        assert_eq!(reply.root_id.as_deref(), Some("10"));
        assert_eq!(reply.quote.unwrap().content, "answer");
        assert_eq!(message.author_role_ids, Some(vec!["7".to_string()]));
    }

    #[test]
    fn forwards_and_system_messages_are_not_inbound() {
        let base = json!({"id": "1", "channel_id": "2", "author": {"id": "3"}, "timestamp": "t", "content": ""});
        let mut system = base.clone();
        system["type"] = json!(7);
        assert!(inbound_message(&system).is_none());
        let mut forward = base.clone();
        forward["message_reference"] = json!({"type": 1, "message_id": "9"});
        assert!(inbound_message(&forward).is_none());
        let history = history_message(&json!({
            "id": "1", "author": {"id": "3", "username": "x"}, "timestamp": "t", "content": "",
            "message_reference": {"type": 1, "message_id": "9"},
            "message_snapshots": [{"message": {"content": "inner", "attachments": [], "embeds": [{"title": "T", "description": "D"}]}}]
        }))
        .unwrap();
        assert!(history.forwarded);
        assert_eq!(
            (history.content.as_str(), history.embeds.as_slice()),
            ("inner", &["T\nD".to_string()][..])
        );
        assert_eq!(history.reply_to_id, None);
    }

    #[test]
    fn button_clicks_become_interactions() {
        let click = inbound_interaction(&json!({
            "id": "1", "type": 3, "channel_id": "2", "token": "secret",
            "member": {"user": {"id": "3"}}, "data": {"custom_id": "codebot:stop:tok"},
            "message": {"id": "4", "message_reference": {"message_id": "5"}}
        }))
        .unwrap();
        assert_eq!(
            (
                click.message_id.as_str(),
                click.reply_to_id.as_deref(),
                click.user_id.as_str()
            ),
            ("4", Some("5"), "3")
        );
        assert!(inbound_interaction(&json!({"type": 2})).is_none());
    }
}
