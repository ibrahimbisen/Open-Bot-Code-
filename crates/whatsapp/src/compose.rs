//! Message contents CodeBot sends (`generateWAMessageContent` and `generateWAMessageFromContent` of Baileys
//! for text, edits, deletes, reactions, images and documents).
use crate::binary::jid::jid_normalized_user;
use crate::crypto::random_bytes;
use crate::message::{normalize_message_content, should_include_reporting_token, MessageKey};
use crate::proto;
use crate::proto::message::{protocol_message, ExtendedTextMessage, ProtocolMessage, ReactionMessage};

/// A message being quoted (`quoted` of `MiscMessageGenerationOptions`).
#[derive(Debug, Clone)]
pub struct Quoted {
    pub key: MessageKey,
    pub text: String,
}

fn key_proto(key: &MessageKey) -> proto::MessageKey {
    proto::MessageKey {
        remote_jid: Some(key.remote_jid.clone()),
        from_me: Some(key.from_me),
        id: Some(key.id.clone()),
        participant: key.participant.clone(),
    }
}

/// `{ text, mentions? }`.
pub fn text(text: &str, mentions: &[String]) -> proto::Message {
    let context_info = (!mentions.is_empty()).then(|| {
        Box::new(proto::ContextInfo {
            mentioned_jid: mentions.to_vec(),
            ..Default::default()
        })
    });
    proto::Message {
        extended_text_message: Some(Box::new(ExtendedTextMessage {
            text: Some(text.to_string()),
            context_info,
            ..Default::default()
        })),
        ..Default::default()
    }
}

/// `{ text, edit: key }`.
pub fn edit(key: &MessageKey, text: &str, now_ms: i64) -> proto::Message {
    proto::Message {
        protocol_message: Some(Box::new(ProtocolMessage {
            key: Some(key_proto(key)),
            r#type: Some(protocol_message::Type::MessageEdit as i32),
            edited_message: Some(Box::new(proto::Message {
                conversation: Some(text.to_string()),
                ..Default::default()
            })),
            timestamp_ms: Some(now_ms),
            ..Default::default()
        })),
        ..Default::default()
    }
}

/// `{ delete: key }`.
pub fn delete(key: &MessageKey) -> proto::Message {
    proto::Message {
        protocol_message: Some(Box::new(ProtocolMessage {
            key: Some(key_proto(key)),
            r#type: Some(protocol_message::Type::Revoke as i32),
            ..Default::default()
        })),
        ..Default::default()
    }
}

/// `{ react: { key, text } }`; an empty text takes the reaction away.
pub fn react(key: &MessageKey, emoji: &str, now_ms: i64) -> proto::Message {
    proto::Message {
        reaction_message: Some(ReactionMessage {
            key: Some(key_proto(key)),
            text: Some(emoji.to_string()),
            sender_timestamp_ms: Some(now_ms),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// Puts the mentions and the caption on a media message.
pub fn with_caption_mentions(mut message: proto::Message, mentions: &[String]) -> proto::Message {
    if mentions.is_empty() {
        return message;
    }
    let info = Box::new(proto::ContextInfo {
        mentioned_jid: mentions.to_vec(),
        ..Default::default()
    });
    if let Some(image) = message.image_message.as_mut() {
        image.context_info = Some(info);
    } else if let Some(document) = message.document_message.as_mut() {
        document.context_info = Some(info);
    }
    message
}

/// The context info of the main content, made when missing (`innerMessage[key].contextInfo`).
fn context_info(message: &mut proto::Message) -> Option<&mut Box<proto::ContextInfo>> {
    if let Some(m) = message.extended_text_message.as_mut() {
        return Some(m.context_info.get_or_insert_with(Default::default));
    }
    if let Some(m) = message.image_message.as_mut() {
        return Some(m.context_info.get_or_insert_with(Default::default));
    }
    if let Some(m) = message.document_message.as_mut() {
        return Some(m.context_info.get_or_insert_with(Default::default));
    }
    None
}

/// `generateWAMessageFromContent`: the quote and the message secret. `me_id` is the account JID.
pub fn finish(mut message: proto::Message, jid: &str, quoted: Option<&Quoted>, me_id: &str) -> proto::Message {
    if let Some(quoted) = quoted {
        let participant = if quoted.key.from_me {
            me_id.to_string()
        } else {
            quoted
                .key
                .participant
                .clone()
                .unwrap_or_else(|| quoted.key.remote_jid.clone())
        };
        let jid = jid.to_string();
        if let Some(info) = context_info(&mut message) {
            info.participant = Some(jid_normalized_user(&participant));
            info.stanza_id = Some(quoted.key.id.clone());
            info.quoted_message = Some(Box::new(proto::Message {
                conversation: Some(quoted.text.clone()),
                ..Default::default()
            }));
            if jid != quoted.key.remote_jid {
                info.remote_jid = Some(quoted.key.remote_jid.clone());
            }
        }
    }
    if should_include_reporting_token(&message) {
        let info = message.message_context_info.get_or_insert_with(Default::default);
        if info.message_secret.is_none() {
            info.message_secret = Some(random_bytes::<32>().to_vec());
        }
    }
    message
}

/// The key of a protocol or reaction message (for moving it to another address of the same chat).
pub fn target_key_mut(message: &mut proto::Message) -> Option<&mut proto::MessageKey> {
    if let Some(protocol) = message.protocol_message.as_mut() {
        return protocol.key.as_mut();
    }
    if let Some(reaction) = message.reaction_message.as_mut() {
        return reaction.key.as_mut();
    }
    None
}

/// The id of the post an edit or a delete is about (`#postChat`).
pub fn edited_or_deleted_id(message: &proto::Message) -> Option<String> {
    let normalized = normalize_message_content(message);
    normalized
        .protocol_message
        .as_ref()
        .and_then(|p| p.key.as_ref())
        .and_then(|k| k.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_text_and_secret() {
        let key = MessageKey {
            remote_jid: "1@s.whatsapp.net".into(),
            id: "Q1".into(),
            ..Default::default()
        };
        let message = finish(
            text("hi @155", &["155@s.whatsapp.net".into()]),
            "1@s.whatsapp.net",
            Some(&Quoted { key, text: "question".into() }),
            "9:4@s.whatsapp.net",
        );
        let info = message.extended_text_message.as_ref().unwrap().context_info.as_ref().unwrap();
        assert_eq!(info.mentioned_jid, vec!["155@s.whatsapp.net".to_string()]);
        assert_eq!(info.stanza_id.as_deref(), Some("Q1"));
        assert_eq!(info.participant.as_deref(), Some("1@s.whatsapp.net"));
        assert_eq!(info.remote_jid, None);
        assert_eq!(message.message_context_info.unwrap().message_secret.unwrap().len(), 32);
        let reaction = finish(react(&MessageKey::default(), "x", 1), "1@s.whatsapp.net", None, "9@s.whatsapp.net");
        assert!(reaction.message_context_info.is_none(), "reactions carry no secret");
    }
}
