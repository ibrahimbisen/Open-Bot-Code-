//! Discord deliveries to inbound events (`discord-events.ts`).
use super::api::{
    DISCORD_CUSTOM_ID_PREFIX, DiscordInboundAttachment, DiscordInboundInteraction,
    DiscordInboundMessage,
};
use crate::js::js_trim;
use crate::types::{
    ActionBase, Decision, InboundAction, InboundFile, InboundMessage, InboundQuote, MessageTarget,
};
use regex::Regex;
use std::sync::LazyLock;

static USER_MENTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<@!?([0-9]+)>").unwrap());
static ROLE_MENTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<@&([0-9]+)>").unwrap());
static CHANNEL_MENTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<#([0-9]+)>").unwrap());
static EMOJI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<a?:([A-Za-z0-9_]+):[0-9]+>").unwrap());

pub fn discord_inbound_message(message: &DiscordInboundMessage) -> InboundMessage {
    let reply = message.reply_to.as_ref();
    let thread_key = match reply {
        Some(reply) if reply.author_is_bot => reply
            .root_id
            .clone()
            .unwrap_or_else(|| reply.message_id.clone()),
        _ => message.id.clone(),
    };
    let quote = reply.and_then(|r| r.quote.as_ref());
    let files = message
        .attachments
        .iter()
        .chain(quote.map(|q| q.attachments.iter()).into_iter().flatten())
        .map(inbound_file)
        .collect();
    InboundMessage {
        dedup_key: format!("{}:{}", message.channel_id, message.id),
        platform_channel_id: message.channel_id.clone(),
        thread_key: thread_key.clone(),
        target: MessageTarget {
            platform_channel_id: message.channel_id.clone(),
            reply_thread_id: Some(thread_key),
        },
        platform_message_id: message.id.clone(),
        is_direct: false,
        requires_link: false,
        author_id: message.author_id.clone(),
        text: discord_plain_text(&message.content),
        mentioned_user_ids: discord_mention_ids(&message.content),
        files,
        author_role_ids: message.author_role_ids.clone(),
        reply_to: quote.map(|quote| InboundQuote {
            author_name: quote.author_name.clone(),
            text: discord_context_text(
                &discord_plain_text(&quote.content),
                &quote.attachments,
                &quote.embeds,
                quote.forwarded,
            ),
            mentioned_user_ids: discord_mention_ids(
                &[quote.content.as_str()]
                    .into_iter()
                    .chain(quote.embeds.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            sent_at: quote.sent_at.clone(),
            message_id: None,
            files: None,
        }),
    }
}

pub fn discord_context_text(
    text: &str,
    attachments: &[DiscordInboundAttachment],
    embeds: &[String],
    forwarded: bool,
) -> String {
    let files = if attachments.is_empty() {
        String::new()
    } else {
        format!(
            "(Attached files: {})",
            attachments
                .iter()
                .map(|f| f.filename.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let embed_texts: Vec<String> = embeds
        .iter()
        .map(|e| format!("(Embed)\n{}", discord_plain_text(e)))
        .collect();
    let forward = if !forwarded {
        String::new()
    } else if !text.is_empty() || !files.is_empty() || !embeds.is_empty() {
        "(Forwarded message)".to_string()
    } else {
        "(Forwarded message: Discord did not give its text or files)".to_string()
    };
    let mut parts = vec![forward, text.to_string(), files];
    parts.extend(embed_texts);
    parts.retain(|p| !p.is_empty());
    parts.join("\n")
}

pub fn inbound_file(attachment: &DiscordInboundAttachment) -> InboundFile {
    InboundFile {
        id: attachment.id.clone(),
        name: attachment.filename.clone(),
        mime_type: attachment
            .content_type
            .clone()
            .unwrap_or_else(|| "application/octet-stream".to_string()),
        size: attachment.size,
        url: attachment.url.clone(),
        path: None,
    }
}

pub fn discord_inbound_action(interaction: &DiscordInboundInteraction) -> Option<InboundAction> {
    let rest = interaction
        .custom_id
        .strip_prefix(DISCORD_CUSTOM_ID_PREFIX)?;
    let mut parts = rest.split(':');
    let (action, token, extra) = (parts.next(), parts.next(), parts.next());
    let token = token.filter(|t| !t.is_empty())?;
    if extra.is_some() {
        return None;
    }
    let base = ActionBase {
        token: token.to_string(),
        actor_id: interaction.user_id.clone(),
        target: MessageTarget {
            platform_channel_id: interaction.channel_id.clone(),
            reply_thread_id: interaction.reply_to_id.clone(),
        },
        platform_message_id: interaction.message_id.clone(),
        reply_handle: Some(interaction.id.clone()),
    };
    match action? {
        "stop" => Some(InboundAction::Stop { base }),
        "accept" => Some(InboundAction::Approval {
            decision: Decision::Accept,
            base,
        }),
        "decline" => Some(InboundAction::Approval {
            decision: Decision::Decline,
            base,
        }),
        _ => None,
    }
}

pub fn discord_custom_id(action: &str, token: &str) -> String {
    format!("{DISCORD_CUSTOM_ID_PREFIX}{action}:{token}")
}

pub fn discord_mention_ids(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for caps in USER_MENTION.captures_iter(text) {
        let id = caps[1].to_string();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

pub fn discord_plain_text(text: &str) -> String {
    let text = USER_MENTION.replace_all(text, "@$1");
    let text = ROLE_MENTION.replace_all(&text, "@role:$1");
    let text = CHANNEL_MENTION.replace_all(&text, "#$1");
    let text = EMOJI.replace_all(&text, ":$1:");
    js_trim(&text).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_turns_markup_into_names() {
        assert_eq!(
            discord_plain_text("<@!12> <@&34> <#56> <a:wave:78> "),
            "@12 @role:34 #56 :wave:"
        );
        assert_eq!(discord_mention_ids("<@1> <@!2> <@1>"), vec!["1", "2"]);
    }

    #[test]
    fn context_text_lists_files_embeds_and_forwards() {
        let file = DiscordInboundAttachment {
            id: "1".into(),
            filename: "a.png".into(),
            content_type: None,
            size: 1,
            url: "https://x".into(),
        };
        assert_eq!(
            discord_context_text(
                "hi",
                std::slice::from_ref(&file),
                &["<@5>".to_string()],
                true
            ),
            "(Forwarded message)\nhi\n(Attached files: a.png)\n(Embed)\n@5"
        );
        assert_eq!(
            discord_context_text("", &[], &[], true),
            "(Forwarded message: Discord did not give its text or files)"
        );
    }

    #[test]
    fn button_ids_round_trip() {
        let interaction = |custom: &str| DiscordInboundInteraction {
            id: "9".into(),
            channel_id: "2".into(),
            message_id: "3".into(),
            reply_to_id: Some("4".into()),
            user_id: "5".into(),
            custom_id: custom.into(),
        };
        let id = discord_custom_id("accept", "tok");
        assert_eq!(id, "codebot:accept:tok");
        assert!(matches!(
            discord_inbound_action(&interaction(&id)),
            Some(InboundAction::Approval {
                decision: Decision::Accept,
                ..
            })
        ));
        assert_eq!(
            discord_inbound_action(&interaction("codebot:accept:tok:x")),
            None
        );
        assert_eq!(
            discord_inbound_action(&interaction("other:accept:tok")),
            None
        );
        assert_eq!(
            discord_inbound_action(&interaction("codebot:nope:tok")),
            None
        );
    }
}
