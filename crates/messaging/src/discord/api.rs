//! The Discord relay contract (`packages/contracts/src/signal-protocol/discord-api.ts`): the requests the
//! adapter sends, the normalized answers it decodes, and the inbound deliveries.
use crate::types::AdapterResult;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DISCORD_CUSTOM_ID_PREFIX: &str = "codebot:";
pub const DISCORD_MESSAGE_TEXT_LIMIT: usize = 2_000;
pub const DISCORD_LIST_MESSAGES_LIMIT: usize = 100;
pub const DISCORD_LIST_CHANNELS_LIMIT: usize = 500;
pub const DISCORD_UPLOAD_BYTES_LIMIT: u64 = 10 * 1024 * 1024;
pub const DISCORD_ATTACHMENTS_LIMIT: usize = 10;
pub const DISCORD_ROLES_LIMIT: usize = 250;
pub const DISCORD_EMBEDS_LIMIT: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordInboundAttachment {
    pub id: String,
    pub filename: String,
    pub content_type: Option<String>,
    pub size: u64,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordInboundQuote {
    pub author_id: String,
    pub author_name: String,
    pub content: String,
    pub sent_at: String,
    pub attachments: Vec<DiscordInboundAttachment>,
    pub embeds: Vec<String>,
    pub forwarded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordReplyTo {
    pub message_id: String,
    pub author_is_bot: bool,
    pub root_id: Option<String>,
    pub quote: Option<DiscordInboundQuote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordInboundMessage {
    pub id: String,
    pub channel_id: String,
    pub author_id: String,
    pub author_name: String,
    pub author_role_ids: Option<Vec<String>>,
    pub content: String,
    pub reply_to: Option<DiscordReplyTo>,
    pub attachments: Vec<DiscordInboundAttachment>,
    pub sent_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordInboundInteraction {
    pub id: String,
    pub channel_id: String,
    pub message_id: String,
    pub reply_to_id: Option<String>,
    pub user_id: String,
    pub custom_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
#[allow(clippy::large_enum_variant)]
pub enum DiscordDelivery {
    Message {
        message: DiscordInboundMessage,
    },
    Interaction {
        interaction: DiscordInboundInteraction,
    },
    Removed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiscordButtonStyle {
    Primary,
    Secondary,
    Success,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordButton {
    pub custom_id: String,
    pub label: String,
    pub style: DiscordButtonStyle,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DiscordEmbed {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<EmbedAuthor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<EmbedFooter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<EmbedImage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<EmbedImage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<EmbedField>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedAuthor {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedFooter {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedImage {
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbedField {
    pub name: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum DiscordApiRequest {
    #[serde(rename_all = "camelCase")]
    CreateMessage {
        guild_id: String,
        channel_id: String,
        content: String,
        reply_to: Option<String>,
        buttons: Vec<DiscordButton>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        embeds: Option<Vec<DiscordEmbed>>,
    },
    #[serde(rename_all = "camelCase")]
    EditMessage {
        guild_id: String,
        channel_id: String,
        message_id: String,
        content: String,
        buttons: Vec<DiscordButton>,
    },
    #[serde(rename_all = "camelCase")]
    DeleteMessage {
        guild_id: String,
        channel_id: String,
        message_id: String,
    },
    #[serde(rename_all = "camelCase")]
    React {
        guild_id: String,
        channel_id: String,
        message_id: String,
        emoji: String,
        on: bool,
    },
    #[serde(rename_all = "camelCase")]
    ListMessages {
        guild_id: String,
        channel_id: String,
        after: String,
        limit: usize,
    },
    #[serde(rename_all = "camelCase")]
    Member { guild_id: String, user_id: String },
    #[serde(rename_all = "camelCase")]
    Channel {
        guild_id: String,
        channel_id: String,
    },
    #[serde(rename_all = "camelCase")]
    ListChannels { guild_id: String },
    #[serde(rename_all = "camelCase")]
    ListRoles { guild_id: String },
    #[serde(rename_all = "camelCase")]
    InteractionReply {
        guild_id: String,
        interaction_id: String,
        content: String,
    },
    #[serde(rename_all = "camelCase")]
    Upload {
        guild_id: String,
        channel_id: String,
        reply_to: Option<String>,
        filename: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<String>,
    },
}

impl DiscordApiRequest {
    /// The `op` name, used in error texts.
    pub fn op(&self) -> &'static str {
        match self {
            Self::CreateMessage { .. } => "createMessage",
            Self::EditMessage { .. } => "editMessage",
            Self::DeleteMessage { .. } => "deleteMessage",
            Self::React { .. } => "react",
            Self::ListMessages { .. } => "listMessages",
            Self::Member { .. } => "member",
            Self::Channel { .. } => "channel",
            Self::ListChannels { .. } => "listChannels",
            Self::ListRoles { .. } => "listRoles",
            Self::InteractionReply { .. } => "interactionReply",
            Self::Upload { .. } => "upload",
        }
    }

    pub fn guild_id(&self) -> &str {
        match self {
            Self::CreateMessage { guild_id, .. }
            | Self::EditMessage { guild_id, .. }
            | Self::DeleteMessage { guild_id, .. }
            | Self::React { guild_id, .. }
            | Self::ListMessages { guild_id, .. }
            | Self::Member { guild_id, .. }
            | Self::Channel { guild_id, .. }
            | Self::ListChannels { guild_id }
            | Self::ListRoles { guild_id }
            | Self::InteractionReply { guild_id, .. }
            | Self::Upload { guild_id, .. } => guild_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordHistoryMessage {
    pub id: String,
    pub author_id: String,
    pub author_name: String,
    pub author_is_bot: bool,
    pub content: String,
    pub reply_to_id: Option<String>,
    pub sent_at: String,
    pub attachments: Vec<DiscordInboundAttachment>,
    pub embeds: Vec<String>,
    pub forwarded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordChannelSummary {
    pub id: String,
    pub name: String,
    pub kind: DiscordChannelKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiscordChannelKind {
    Channel,
    Thread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordChannelList {
    pub channels: Vec<DiscordChannelSummary>,
    pub omitted: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordUploadFile {
    pub bytes: Vec<u8>,
    pub mime_type: String,
}

pub const DISCORD_API_ERROR_CODES: [&str; 8] = [
    "unauthorized",
    "invalid_request",
    "unknown_guild",
    "forbidden",
    "not_found",
    "rate_limited",
    "discord_failed",
    "unavailable",
];

/// What the adapter calls: one relay-style request. The answer is the normalized JSON the decoders below read.
#[async_trait]
pub trait DiscordApi: Send + Sync {
    async fn call(
        &self,
        request: DiscordApiRequest,
        file: Option<DiscordUploadFile>,
    ) -> AdapterResult<Value>;
}

/// The decoders raise this on a shape the contract does not allow (`invalid()` in the TypeScript).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidDiscordValue;

type Decoded<T> = Result<T, InvalidDiscordValue>;

fn text(value: Option<&Value>) -> Decoded<String> {
    value
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or(InvalidDiscordValue)
}

fn snowflake(value: Option<&Value>) -> Decoded<String> {
    let candidate = text(value)?;
    if !candidate.is_empty()
        && candidate.len() <= 24
        && candidate.bytes().all(|b| b.is_ascii_digit())
    {
        Ok(candidate)
    } else {
        Err(InvalidDiscordValue)
    }
}

fn nullable_snowflake(value: Option<&Value>) -> Decoded<Option<String>> {
    match value {
        Some(Value::Null) => Ok(None),
        other => snowflake(other).map(Some),
    }
}

fn object(value: Option<&Value>) -> Decoded<&serde_json::Map<String, Value>> {
    value.and_then(Value::as_object).ok_or(InvalidDiscordValue)
}

fn attachment(value: &Value) -> Decoded<DiscordInboundAttachment> {
    let item = object(Some(value))?;
    let size = item
        .get("size")
        .and_then(Value::as_f64)
        .filter(|n| n.fract() == 0.0 && *n >= 0.0)
        .ok_or(InvalidDiscordValue)?;
    let url = text(item.get("url"))?;
    if !url.starts_with("https://") || url::Url::parse(&url).is_err() {
        return Err(InvalidDiscordValue);
    }
    Ok(DiscordInboundAttachment {
        id: snowflake(item.get("id"))?,
        filename: text(item.get("filename"))?,
        content_type: match item.get("contentType") {
            Some(Value::Null) => None,
            other => Some(text(other)?),
        },
        size: size as u64,
        url,
    })
}

fn attachments(value: Option<&Value>) -> Decoded<Vec<DiscordInboundAttachment>> {
    match value {
        None => Ok(Vec::new()),
        Some(Value::Array(list)) if list.len() <= DISCORD_ATTACHMENTS_LIMIT => {
            list.iter().map(attachment).collect()
        }
        _ => Err(InvalidDiscordValue),
    }
}

fn embeds(value: Option<&Value>) -> Decoded<Vec<String>> {
    match value {
        None => Ok(Vec::new()),
        Some(Value::Array(list)) if list.len() <= DISCORD_EMBEDS_LIMIT => list
            .iter()
            .map(|entry| {
                let embed = text(Some(entry))?;
                if crate::js::utf16_len(&embed) > 16_000 {
                    Err(InvalidDiscordValue)
                } else {
                    Ok(embed)
                }
            })
            .collect(),
        _ => Err(InvalidDiscordValue),
    }
}

fn forwarded(value: Option<&Value>) -> Decoded<bool> {
    match value {
        None => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        _ => Err(InvalidDiscordValue),
    }
}

fn quote(value: Option<&Value>) -> Decoded<Option<DiscordInboundQuote>> {
    let item = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(other) => object(Some(other))?,
    };
    let content = text(item.get("content"))?;
    if crate::js::utf16_len(&content) > 8_000 {
        return Err(InvalidDiscordValue);
    }
    Ok(Some(DiscordInboundQuote {
        author_id: snowflake(item.get("authorId"))?,
        author_name: text(item.get("authorName"))?,
        content,
        sent_at: text(item.get("sentAt"))?,
        attachments: attachments(item.get("attachments"))?,
        embeds: embeds(item.get("embeds"))?,
        forwarded: forwarded(item.get("forwarded"))?,
    }))
}

fn role_ids(value: Option<&Value>) -> Decoded<Option<Vec<String>>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(list)) if list.len() <= DISCORD_ROLES_LIMIT => list
            .iter()
            .map(|v| snowflake(Some(v)))
            .collect::<Decoded<Vec<_>>>()
            .map(Some),
        _ => Err(InvalidDiscordValue),
    }
}

fn inbound_message(value: &Value) -> Decoded<DiscordInboundMessage> {
    let item = object(Some(value))?;
    let reply_to = match item.get("replyTo") {
        Some(Value::Null) => None,
        other => {
            let reply = object(other)?;
            let Some(Value::Bool(author_is_bot)) = reply.get("authorIsBot") else {
                return Err(InvalidDiscordValue);
            };
            Some(DiscordReplyTo {
                message_id: snowflake(reply.get("messageId"))?,
                author_is_bot: *author_is_bot,
                root_id: nullable_snowflake(reply.get("rootId"))?,
                quote: quote(reply.get("quote"))?,
            })
        }
    };
    let list = match item.get("attachments") {
        Some(Value::Array(list)) if list.len() <= DISCORD_ATTACHMENTS_LIMIT => list,
        _ => return Err(InvalidDiscordValue),
    };
    Ok(DiscordInboundMessage {
        id: snowflake(item.get("id"))?,
        channel_id: snowflake(item.get("channelId"))?,
        author_id: snowflake(item.get("authorId"))?,
        author_name: text(item.get("authorName"))?,
        author_role_ids: role_ids(item.get("authorRoleIds"))?,
        content: text(item.get("content"))?,
        reply_to,
        attachments: list.iter().map(attachment).collect::<Decoded<_>>()?,
        sent_at: text(item.get("sentAt"))?,
    })
}

fn inbound_interaction(value: &Value) -> Decoded<DiscordInboundInteraction> {
    let item = object(Some(value))?;
    Ok(DiscordInboundInteraction {
        id: snowflake(item.get("id"))?,
        channel_id: snowflake(item.get("channelId"))?,
        message_id: snowflake(item.get("messageId"))?,
        reply_to_id: nullable_snowflake(item.get("replyToId"))?,
        user_id: snowflake(item.get("userId"))?,
        custom_id: text(item.get("customId"))?,
    })
}

/// The refusal body of the relay's Discord API (`decodeDiscordApiError`): `{error: {code, retryAfterMs?}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordApiRefusal {
    pub code: String,
    pub retry_after_ms: Option<u64>,
}

pub fn decode_discord_api_error(value: &Value) -> Option<DiscordApiRefusal> {
    let error = value.get("error")?.as_object()?;
    let code = error.get("code")?.as_str()?;
    if !DISCORD_API_ERROR_CODES.contains(&code) {
        return None;
    }
    let retry_after_ms = error
        .get("retryAfterMs")
        .and_then(Value::as_f64)
        .filter(|ms| *ms >= 0.0)
        .map(|ms| ms as u64);
    Some(DiscordApiRefusal {
        code: code.to_string(),
        retry_after_ms,
    })
}

pub fn decode_discord_delivery(value: &Value) -> Decoded<DiscordDelivery> {
    let item = object(Some(value))?;
    match item.get("kind").and_then(Value::as_str) {
        Some("message") => Ok(DiscordDelivery::Message {
            message: inbound_message(item.get("message").ok_or(InvalidDiscordValue)?)?,
        }),
        Some("interaction") => Ok(DiscordDelivery::Interaction {
            interaction: inbound_interaction(item.get("interaction").ok_or(InvalidDiscordValue)?)?,
        }),
        Some("removed") => Ok(DiscordDelivery::Removed),
        _ => Err(InvalidDiscordValue),
    }
}

pub fn decode_message_id(value: &Value) -> Decoded<String> {
    snowflake(object(Some(value))?.get("messageId"))
}

pub fn decode_name(value: &Value) -> Decoded<String> {
    text(object(Some(value))?.get("name"))
}

pub fn decode_history(value: &Value) -> Decoded<Vec<DiscordHistoryMessage>> {
    let Some(Value::Array(messages)) = object(Some(value))?.get("messages") else {
        return Err(InvalidDiscordValue);
    };
    if messages.len() > DISCORD_LIST_MESSAGES_LIMIT {
        return Err(InvalidDiscordValue);
    }
    messages
        .iter()
        .map(|entry| {
            let item = object(Some(entry))?;
            let Some(Value::Bool(author_is_bot)) = item.get("authorIsBot") else {
                return Err(InvalidDiscordValue);
            };
            Ok(DiscordHistoryMessage {
                id: snowflake(item.get("id"))?,
                author_id: snowflake(item.get("authorId"))?,
                author_name: text(item.get("authorName"))?,
                author_is_bot: *author_is_bot,
                content: text(item.get("content"))?,
                reply_to_id: nullable_snowflake(item.get("replyToId"))?,
                sent_at: text(item.get("sentAt"))?,
                attachments: attachments(item.get("attachments"))?,
                embeds: embeds(item.get("embeds"))?,
                forwarded: forwarded(item.get("forwarded"))?,
            })
        })
        .collect()
}

pub fn decode_channels(value: &Value) -> Decoded<DiscordChannelList> {
    let record = object(Some(value))?;
    let Some(Value::Array(channels)) = record.get("channels") else {
        return Err(InvalidDiscordValue);
    };
    if channels.len() > DISCORD_LIST_CHANNELS_LIMIT {
        return Err(InvalidDiscordValue);
    }
    let omitted = match record.get("omitted") {
        None => 0.0,
        Some(other) => other
            .as_f64()
            .filter(|n| n.fract() == 0.0 && *n >= 0.0)
            .ok_or(InvalidDiscordValue)?,
    };
    let channels = channels
        .iter()
        .map(|entry| {
            let item = object(Some(entry))?;
            let kind = match item.get("kind").and_then(Value::as_str) {
                Some("channel") => DiscordChannelKind::Channel,
                Some("thread") => DiscordChannelKind::Thread,
                _ => return Err(InvalidDiscordValue),
            };
            Ok(DiscordChannelSummary {
                id: snowflake(item.get("id"))?,
                name: text(item.get("name"))?,
                kind,
            })
        })
        .collect::<Decoded<Vec<_>>>()?;
    Ok(DiscordChannelList {
        channels,
        omitted: omitted as u64,
    })
}

pub fn decode_roles(value: &Value) -> Decoded<Vec<crate::types::RoleSummary>> {
    let Some(Value::Array(roles)) = object(Some(value))?.get("roles") else {
        return Err(InvalidDiscordValue);
    };
    if roles.len() > DISCORD_ROLES_LIMIT {
        return Err(InvalidDiscordValue);
    }
    roles
        .iter()
        .map(|entry| {
            let item = object(Some(entry))?;
            Ok(crate::types::RoleSummary {
                id: snowflake(item.get("id"))?,
                name: text(item.get("name"))?,
            })
        })
        .collect()
}

/// `{ error: { code, retryAfterMs? } }` from the relay.
pub fn decode_api_error(value: &Value) -> Option<(String, Option<u64>)> {
    let error = value.get("error")?.as_object()?;
    let code = error.get("code")?.as_str()?;
    if !DISCORD_API_ERROR_CODES.contains(&code) {
        return None;
    }
    let retry = error
        .get("retryAfterMs")
        .and_then(Value::as_f64)
        .filter(|n| *n >= 0.0)
        .map(|n| n as u64);
    Some((code.to_string(), retry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_serializes_like_the_contract() {
        let request = DiscordApiRequest::CreateMessage {
            guild_id: "1".into(),
            channel_id: "2".into(),
            content: "hi".into(),
            reply_to: None,
            buttons: vec![],
            embeds: None,
        };
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({"op": "createMessage", "guildId": "1", "channelId": "2", "content": "hi", "replyTo": null, "buttons": []})
        );
        assert_eq!(request.op(), "createMessage");
    }

    #[test]
    fn decoders_check_shapes() {
        assert_eq!(
            decode_message_id(&json!({"messageId": "123"})),
            Ok("123".into())
        );
        assert_eq!(
            decode_message_id(&json!({"messageId": "12a"})),
            Err(InvalidDiscordValue)
        );
        assert_eq!(decode_name(&json!({"name": "Ana"})), Ok("Ana".into()));
        let history = json!({"messages": [{"id": "5", "authorId": "6", "authorName": "A", "authorIsBot": false,
            "content": "x", "replyToId": null, "sentAt": "2026-01-01T00:00:00.000Z"}]});
        assert_eq!(decode_history(&history).unwrap().len(), 1);
        let channels = decode_channels(
            &json!({"channels": [{"id": "1", "name": "general", "kind": "channel"}]}),
        )
        .unwrap();
        assert_eq!(channels.omitted, 0);
        assert!(
            decode_channels(&json!({"channels": [{"id": "1", "name": "x", "kind": "voice"}]}))
                .is_err()
        );
        assert_eq!(
            decode_api_error(&json!({"error": {"code": "rate_limited", "retryAfterMs": 1500}})),
            Some(("rate_limited".into(), Some(1500)))
        );
        assert_eq!(decode_api_error(&json!({"error": {"code": "weird"}})), None);
    }

    #[test]
    fn delivery_decodes() {
        let message = json!({"kind": "message", "message": {"id": "1", "channelId": "2", "authorId": "3", "authorName": "A",
            "authorRoleIds": null, "content": "hello", "replyTo": null, "attachments": [], "sentAt": "2026-01-01T00:00:00.000Z"}});
        let Ok(DiscordDelivery::Message { message }) = decode_discord_delivery(&message) else {
            panic!("message")
        };
        assert_eq!(message.content, "hello");
        assert_eq!(
            decode_discord_delivery(&json!({"kind": "removed"})),
            Ok(DiscordDelivery::Removed)
        );
        assert!(decode_discord_delivery(&json!({"kind": "other"})).is_err());
    }
}
