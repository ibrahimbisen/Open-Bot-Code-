//! Direct mode: the Discord REST API with the bot token on this computer, no relay.
//!
//! [`DiscordRest`] answers the relay-style [`DiscordApiRequest`]s of the adapter with REST calls and normalizes
//! the answers. Every call that names a channel first checks that the channel belongs to the connection's
//! guild, because the relay did this for the shipped app: an agent must not post in a server it was not linked to.
//! Before that, the ids of a request are checked as the relay checks them (snowflakes: digits only), so no id can
//! change the REST route (`/`, `..`, `?`) after the channel check; the path segments are percent-encoded as well.
use super::api::*;
use super::normalize::{display_name, history_message};
use crate::http::{
    HttpBody, HttpClient, HttpError, HttpRequest, HttpResponse, Method, MultipartFile, multipart,
};
use crate::types::{AdapterError, AdapterResult};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

pub const DISCORD_API_BASE: &str = "https://discord.com/api/v10";
/// Verified (channel, guild) pairs plus their insertion order.
type Verified = (HashSet<(String, String)>, VecDeque<(String, String)>);

const CALL_TIMEOUT: Duration = Duration::from_secs(20);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const VERIFIED_LIMIT: usize = 2_048;
const INTERACTION_LIMIT: usize = 512;
const BUTTONS_PER_ROW: usize = 5;
const TEXT_CHANNEL: u64 = 0;
const ANNOUNCEMENT_CHANNEL: u64 = 5;

fn error(op: &str, code: &str) -> AdapterError {
    AdapterError::Discord {
        op: op.to_string(),
        code: code.to_string(),
        retry_after_ms: None,
    }
}

pub struct DiscordRest {
    base: String,
    token: String,
    application_id: String,
    http: HttpClient,
    verified: Mutex<Verified>,
    interactions: Mutex<VecDeque<(String, String)>>,
}

/// A Discord id as the relay takes it (`snowflakeSchema` of `remote/api/src/discord-api.ts`: 1 to 20 digits).
pub fn is_snowflake(id: &str) -> bool {
    (1..=20).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_digit())
}

/// The longest reaction the relay takes (`emoji: z.string().min(1).max(64)`, UTF-16 units).
const EMOJI_LIMIT: usize = 64;
/// The longest file name the relay takes (`filename: /^[^/\\\p{Cc}]{1,200}$/u`, characters).
const FILENAME_LIMIT: usize = 200;

/// A path segment of its own would be a dot segment, which a URL parser on the way may resolve (`..` drops the
/// segment before it).
fn dot_segment(text: &str) -> bool {
    matches!(text, "." | "..")
}

/// The relay's check of a request (`discordApiRequestSchema` of `remote/api/src/discord-api.ts`) for what goes into
/// the route or the form: `invalid_request` before any call when an id is not a snowflake, a reaction is empty, too
/// long or a dot segment, a page size is out of range, or a file name is empty, too long or has `/`, `\` or a
/// control character. The texts are checked by Discord itself.
fn check_request(request: &DiscordApiRequest) -> AdapterResult<()> {
    let ids: Vec<&String> = match request {
        DiscordApiRequest::CreateMessage {
            guild_id,
            channel_id,
            reply_to,
            ..
        }
        | DiscordApiRequest::Upload {
            guild_id,
            channel_id,
            reply_to,
            ..
        } => [guild_id, channel_id].into_iter().chain(reply_to).collect(),
        DiscordApiRequest::EditMessage {
            guild_id,
            channel_id,
            message_id,
            ..
        }
        | DiscordApiRequest::DeleteMessage {
            guild_id,
            channel_id,
            message_id,
        }
        | DiscordApiRequest::React {
            guild_id,
            channel_id,
            message_id,
            ..
        } => vec![guild_id, channel_id, message_id],
        DiscordApiRequest::ListMessages {
            guild_id,
            channel_id,
            after,
            ..
        } => vec![guild_id, channel_id, after],
        DiscordApiRequest::Member { guild_id, user_id } => vec![guild_id, user_id],
        DiscordApiRequest::Channel {
            guild_id,
            channel_id,
        } => vec![guild_id, channel_id],
        DiscordApiRequest::ListChannels { guild_id }
        | DiscordApiRequest::ListRoles { guild_id } => {
            vec![guild_id]
        }
        DiscordApiRequest::InteractionReply {
            guild_id,
            interaction_id,
            ..
        } => vec![guild_id, interaction_id],
    };
    let fits = match request {
        DiscordApiRequest::React { emoji, .. } => {
            (1..=EMOJI_LIMIT).contains(&emoji.encode_utf16().count()) && !dot_segment(emoji)
        }
        DiscordApiRequest::ListMessages { limit, .. } => {
            (1..=DISCORD_LIST_MESSAGES_LIMIT).contains(limit)
        }
        DiscordApiRequest::Upload { filename, .. } => {
            (1..=FILENAME_LIMIT).contains(&filename.chars().count())
                && !filename
                    .chars()
                    .any(|c| c == '/' || c == '\\' || c.is_control())
        }
        _ => true,
    };
    if fits && ids.into_iter().all(|id| is_snowflake(id)) {
        Ok(())
    } else {
        Err(error(request.op(), "invalid_request"))
    }
}

/// A path segment: percent-encoded, so a value can never add a `/`, `..` or a query to the route.
fn segment(text: &str) -> String {
    percent_encode(text)
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn component_rows(buttons: &[DiscordButton]) -> Value {
    let style = |button: &DiscordButton| match button.style {
        DiscordButtonStyle::Primary => 1,
        DiscordButtonStyle::Secondary => 2,
        DiscordButtonStyle::Success => 3,
        DiscordButtonStyle::Danger => 4,
    };
    Value::Array(
        buttons
            .chunks(BUTTONS_PER_ROW)
            .map(|row| {
                json!({
                    "type": 1,
                    "components": row.iter().map(|b| json!({
                        "type": 2, "style": style(b), "label": b.label, "custom_id": b.custom_id
                    })).collect::<Vec<_>>()
                })
            })
            .collect(),
    )
}

fn allowed_mentions() -> Value {
    json!({ "parse": ["users"], "replied_user": false })
}

impl DiscordRest {
    pub fn new(base: &str, token: &str, application_id: &str) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
            application_id: application_id.to_string(),
            http: HttpClient::new(),
            verified: Mutex::default(),
            interactions: Mutex::default(),
        }
    }

    /// Keeps the token of a button click so that a private reply can follow.
    pub fn remember_interaction(&self, id: &str, token: &str) {
        let mut list = self.interactions.lock().unwrap();
        list.push_back((id.to_string(), token.to_string()));
        if list.len() > INTERACTION_LIMIT {
            list.pop_front();
        }
    }

    fn interaction_token(&self, id: &str) -> Option<String> {
        self.interactions
            .lock()
            .unwrap()
            .iter()
            .find(|(known, _)| known == id)
            .map(|(_, token)| token.clone())
    }

    /// Answers a button click with "no visible change", so Discord does not show "interaction failed".
    pub async fn acknowledge(&self, id: &str, token: &str) -> AdapterResult<()> {
        if !is_snowflake(id) || token.is_empty() || dot_segment(token) {
            return Err(error("interactionAck", "invalid_request"));
        }
        self.send(
            "interactionAck",
            Method::Post,
            &format!("/interactions/{}/{}/callback", segment(id), segment(token)),
            HttpBody::Json(json!({"type": 6})),
            false,
        )
        .await
        .map(|_| ())
    }

    async fn send(
        &self,
        op: &str,
        method: Method,
        path: &str,
        body: HttpBody,
        auth: bool,
    ) -> AdapterResult<Value> {
        let mut request = HttpRequest::new(method, format!("{}{path}", self.base))
            .timeout(CALL_TIMEOUT)
            .body(body);
        if auth {
            request = request.header("Authorization", format!("Bot {}", self.token));
        }
        request = request.header("User-Agent", "DiscordBot (https://codebot.app, 1)");
        let timeout = matches!(request.body, HttpBody::Bytes { .. });
        if timeout {
            request = request.timeout(UPLOAD_TIMEOUT);
        }
        let response = self.http.send(request).await.map_err(|e| match e {
            HttpError::Timeout | HttpError::Transport(_) => error(op, "unreachable"),
        })?;
        self.answer(op, response)
    }

    fn answer(&self, op: &str, response: HttpResponse) -> AdapterResult<Value> {
        let json = response.json().unwrap_or(Value::Null);
        match response.status {
            200..=299 => Ok(json),
            401 => Err(error(op, "unauthorized")),
            400 | 422 => Err(error(op, "invalid_request")),
            403 => Err(error(op, "forbidden")),
            404 if json.get("code").and_then(Value::as_u64) == Some(10004) => {
                Err(error(op, "unknown_guild"))
            }
            404 => Err(error(op, "not_found")),
            429 => {
                let seconds = json
                    .get("retry_after")
                    .and_then(Value::as_f64)
                    .or_else(|| {
                        response
                            .header("retry-after")
                            .and_then(|v| v.parse::<f64>().ok())
                    })
                    .unwrap_or(1.0);
                Err(AdapterError::Discord {
                    op: op.to_string(),
                    code: "rate_limited".to_string(),
                    retry_after_ms: Some((seconds.max(0.0) * 1000.0).ceil() as u64),
                })
            }
            _ => Err(error(op, "discord_failed")),
        }
    }

    async fn get(&self, op: &str, path: &str) -> AdapterResult<Value> {
        self.send(op, Method::Get, path, HttpBody::Empty, true)
            .await
    }

    /// `Err(forbidden)` unless the channel (or thread) is in the guild.
    async fn check_channel(&self, op: &str, guild_id: &str, channel_id: &str) -> AdapterResult<()> {
        let key = (guild_id.to_string(), channel_id.to_string());
        if self.verified.lock().unwrap().0.contains(&key) {
            return Ok(());
        }
        let channel = self
            .get(op, &format!("/channels/{}", segment(channel_id)))
            .await?;
        if channel.get("guild_id").and_then(Value::as_str) != Some(guild_id) {
            return Err(error(op, "forbidden"));
        }
        let mut verified = self.verified.lock().unwrap();
        if verified.1.len() >= VERIFIED_LIMIT
            && let Some(oldest) = verified.1.pop_front()
        {
            verified.0.remove(&oldest);
        }
        verified.0.insert(key.clone());
        verified.1.push_back(key);
        Ok(())
    }

    async fn list_channels(&self, guild_id: &str) -> AdapterResult<Value> {
        let op = "listChannels";
        let all = self
            .get(op, &format!("/guilds/{}/channels", segment(guild_id)))
            .await?;
        let mut channels: Vec<&Value> = all
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| {
                matches!(
                    c.get("type").and_then(Value::as_u64),
                    Some(TEXT_CHANNEL | ANNOUNCEMENT_CHANNEL)
                )
            })
            .collect();
        channels.sort_by_key(|c| c.get("position").and_then(Value::as_i64).unwrap_or(0));
        let active = self
            .get(op, &format!("/guilds/{}/threads/active", segment(guild_id)))
            .await?;
        let mut threads: Vec<&Value> = active
            .get("threads")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .collect();
        threads.sort_by_key(|t| {
            std::cmp::Reverse(
                t.get("id")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<u128>().ok())
                    .unwrap_or(0),
            )
        });
        let summary = |item: &Value, kind: &str| {
            Some(
                json!({"id": item.get("id")?.as_str()?, "name": item.get("name")?.as_str()?, "kind": kind}),
            )
        };
        let mut list: Vec<Value> = channels
            .iter()
            .filter_map(|c| summary(c, "channel"))
            .collect();
        list.truncate(DISCORD_LIST_CHANNELS_LIMIT);
        let room = DISCORD_LIST_CHANNELS_LIMIT - list.len();
        let thread_summaries: Vec<Value> = threads
            .iter()
            .filter_map(|t| summary(t, "thread"))
            .collect();
        let omitted = thread_summaries.len().saturating_sub(room);
        list.extend(thread_summaries.into_iter().take(room));
        Ok(json!({"channels": list, "omitted": omitted}))
    }

    async fn upload(
        &self,
        guild_id: &str,
        request: &DiscordApiRequest,
        file: Option<DiscordUploadFile>,
    ) -> AdapterResult<Value> {
        let DiscordApiRequest::Upload {
            channel_id,
            reply_to,
            filename,
            content,
            ..
        } = request
        else {
            return Err(error("upload", "invalid_request"));
        };
        let file = file.ok_or_else(|| error("upload", "invalid_request"))?;
        if file.bytes.is_empty() || file.bytes.len() as u64 > DISCORD_UPLOAD_BYTES_LIMIT {
            return Err(error("upload", "invalid_request"));
        }
        self.check_channel("upload", guild_id, channel_id).await?;
        let mut payload = json!({
            "attachments": [{"id": 0, "filename": filename}],
            "allowed_mentions": allowed_mentions(),
        });
        if let Some(text) = content.as_ref().filter(|c| !c.is_empty()) {
            payload["content"] = json!(text);
        }
        if let Some(reply) = reply_to {
            payload["message_reference"] =
                json!({"message_id": reply, "fail_if_not_exists": false});
        }
        let payload = payload.to_string();
        let (content_type, bytes) = multipart(
            &[("payload_json", payload.as_str())],
            Some(MultipartFile {
                field: "files[0]",
                name: filename,
                mime_type: &file.mime_type,
                bytes: &file.bytes,
            }),
        );
        let answer = self
            .send(
                "upload",
                Method::Post,
                &format!("/channels/{}/messages", segment(channel_id)),
                HttpBody::Bytes {
                    data: bytes,
                    content_type,
                },
                true,
            )
            .await?;
        message_id(&answer, "upload")
    }
}

fn message_id(answer: &Value, op: &str) -> AdapterResult<Value> {
    match answer.get("id").and_then(Value::as_str) {
        Some(id) => Ok(json!({"messageId": id})),
        None => Err(error(op, "discord_failed")),
    }
}

#[async_trait]
impl DiscordApi for DiscordRest {
    async fn call(
        &self,
        request: DiscordApiRequest,
        file: Option<DiscordUploadFile>,
    ) -> AdapterResult<Value> {
        let op = request.op();
        check_request(&request)?;
        let guild_id = request.guild_id().to_string();
        match &request {
            DiscordApiRequest::CreateMessage {
                channel_id,
                content,
                reply_to,
                buttons,
                embeds,
                ..
            } => {
                self.check_channel(op, &guild_id, channel_id).await?;
                let mut body = json!({"content": content, "allowed_mentions": allowed_mentions()});
                if let Some(reply) = reply_to {
                    body["message_reference"] =
                        json!({"message_id": reply, "fail_if_not_exists": false});
                }
                if !buttons.is_empty() {
                    body["components"] = component_rows(buttons);
                }
                if let Some(embeds) = embeds.as_ref().filter(|e| !e.is_empty()) {
                    body["embeds"] =
                        serde_json::to_value(embeds).map_err(|_| error(op, "invalid_request"))?;
                }
                let answer = self
                    .send(
                        op,
                        Method::Post,
                        &format!("/channels/{}/messages", segment(channel_id)),
                        HttpBody::Json(body),
                        true,
                    )
                    .await?;
                message_id(&answer, op)
            }
            DiscordApiRequest::EditMessage {
                channel_id,
                message_id: id,
                content,
                buttons,
                ..
            } => {
                self.check_channel(op, &guild_id, channel_id).await?;
                let body = json!({"content": content, "components": component_rows(buttons), "allowed_mentions": allowed_mentions()});
                self.send(
                    op,
                    Method::Patch,
                    &format!("/channels/{}/messages/{}", segment(channel_id), segment(id)),
                    HttpBody::Json(body),
                    true,
                )
                .await?;
                Ok(json!({}))
            }
            DiscordApiRequest::DeleteMessage {
                channel_id,
                message_id: id,
                ..
            } => {
                self.check_channel(op, &guild_id, channel_id).await?;
                self.send(
                    op,
                    Method::Delete,
                    &format!("/channels/{}/messages/{}", segment(channel_id), segment(id)),
                    HttpBody::Empty,
                    true,
                )
                .await?;
                Ok(json!({}))
            }
            DiscordApiRequest::React {
                channel_id,
                message_id: id,
                emoji,
                on,
                ..
            } => {
                self.check_channel(op, &guild_id, channel_id).await?;
                let path = format!(
                    "/channels/{}/messages/{}/reactions/{}/@me",
                    segment(channel_id),
                    segment(id),
                    segment(emoji)
                );
                let method = if *on { Method::Put } else { Method::Delete };
                self.send(op, method, &path, HttpBody::Empty, true).await?;
                Ok(json!({}))
            }
            DiscordApiRequest::ListMessages {
                channel_id,
                after,
                limit,
                ..
            } => {
                self.check_channel(op, &guild_id, channel_id).await?;
                let limit = (*limit).clamp(1, DISCORD_LIST_MESSAGES_LIMIT);
                let path = format!(
                    "/channels/{}/messages?after={}&limit={limit}",
                    segment(channel_id),
                    percent_encode(after)
                );
                let answer = self.get(op, &path).await?;
                let mut messages: Vec<DiscordHistoryMessage> = answer
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(history_message)
                    .collect();
                messages.sort_by_key(|m| m.id.parse::<u128>().unwrap_or(0));
                serde_json::to_value(json!({"messages": messages}))
                    .map_err(|_| error(op, "discord_failed"))
            }
            DiscordApiRequest::Member { user_id, .. } => {
                let member = self
                    .get(
                        op,
                        &format!(
                            "/guilds/{}/members/{}",
                            segment(&guild_id),
                            segment(user_id)
                        ),
                    )
                    .await;
                let (author, member) = match member {
                    Ok(member) => (
                        member.get("user").cloned().unwrap_or(Value::Null),
                        Some(member),
                    ),
                    Err(AdapterError::Discord { code, .. }) if code == "not_found" => (
                        self.get(op, &format!("/users/{}", segment(user_id)))
                            .await?,
                        None,
                    ),
                    Err(other) => return Err(other),
                };
                Ok(json!({"name": display_name(&author, member.as_ref())}))
            }
            DiscordApiRequest::Channel { channel_id, .. } => {
                let channel = self
                    .get(op, &format!("/channels/{}", segment(channel_id)))
                    .await?;
                if channel.get("guild_id").and_then(Value::as_str) != Some(guild_id.as_str()) {
                    return Err(error(op, "forbidden"));
                }
                match channel.get("name").and_then(Value::as_str) {
                    Some(name) => Ok(json!({"name": name})),
                    None => Err(error(op, "not_found")),
                }
            }
            DiscordApiRequest::ListChannels { .. } => self.list_channels(&guild_id).await,
            DiscordApiRequest::ListRoles { .. } => {
                let roles = self
                    .get(op, &format!("/guilds/{}/roles", segment(&guild_id)))
                    .await?;
                let mut roles: Vec<&Value> = roles
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|r| r.get("id").and_then(Value::as_str) != Some(guild_id.as_str()))
                    .collect();
                roles.sort_by_key(|r| {
                    std::cmp::Reverse(r.get("position").and_then(Value::as_i64).unwrap_or(0))
                });
                let list: Vec<Value> = roles
                    .iter()
                    .filter_map(|r| {
                        Some(
                            json!({"id": r.get("id")?.as_str()?, "name": r.get("name")?.as_str()?}),
                        )
                    })
                    .take(DISCORD_ROLES_LIMIT)
                    .collect();
                Ok(json!({"roles": list}))
            }
            DiscordApiRequest::InteractionReply {
                interaction_id,
                content,
                ..
            } => {
                let token = self
                    .interaction_token(interaction_id)
                    .ok_or_else(|| error(op, "not_found"))?;
                if !is_snowflake(&self.application_id) || token.is_empty() || dot_segment(&token) {
                    return Err(error(op, "invalid_request"));
                }
                let path = format!(
                    "/webhooks/{}/{}",
                    segment(&self.application_id),
                    segment(&token)
                );
                let body =
                    json!({"content": content, "flags": 64, "allowed_mentions": {"parse": []}});
                self.send(op, Method::Post, &path, HttpBody::Json(body), false)
                    .await?;
                Ok(json!({}))
            }
            DiscordApiRequest::Upload { .. } => self.upload(&guild_id, &request, file).await,
        }
    }
}
