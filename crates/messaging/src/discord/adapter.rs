//! The Discord adapter (`DiscordAdapter` in `discord-driver.ts`). Every call is one relay-style
//! [`DiscordApiRequest`] sent through a [`DiscordApi`].
use super::api::*;
use super::events::{
    discord_context_text, discord_custom_id, discord_mention_ids, discord_plain_text, inbound_file,
};
use crate::chunks::chunk_markdown;
use crate::http::{FileFetch, HttpClient};
use crate::ingress::Ingress;
use crate::js::{is_js_space, now_ms, prefix_utf16, utf16_len};
use crate::mentions::{NameCache, mention_names, with_mention_names};
use crate::types::*;
use async_trait::async_trait;
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const CHUNK_CHARACTERS: usize = DISCORD_MESSAGE_TEXT_LIMIT - 40;
const HISTORY_PAGES: usize = 3;
const PRECEDING_MESSAGES: usize = 10;
const PRECEDING_WINDOW_MS: i128 = 15 * 60_000;
const RECENT_WINDOWS_MS: [i128; 3] = [3_600_000, 86_400_000, 604_800_000];
const NO_RECENT_MESSAGES: &str = "This Discord channel has no messages from the last 7 days. CodeBot reads only the last 7 days of a Discord channel.";
const RECENT_CALLS: usize = 6;
const CLOCK_MARGIN_MS: i128 = 60_000;
const DISCORD_EPOCH_MS: i128 = 1_420_070_400_000;
const RATE_LIMIT_NOTICE_MS: u64 = 5_000;
const RATE_LIMIT_RETRIES: u32 = 3;
const RATE_LIMIT_WAIT_LIMIT_MS: u64 = 60_000;
const REDIRECT_LIMIT: usize = 3;
const POSSIBLY_POSTED_CODES: [&str; 3] = ["unreachable", "invalid_answer", "discord_failed"];

fn reaction_emoji(reaction: StatusReaction) -> &'static str {
    match reaction {
        StatusReaction::Received => "\u{1F440}",
        StatusReaction::Done => "\u{2705}",
        StatusReaction::Failed => "\u{274C}",
        StatusReaction::Stopped => "\u{23F9}\u{FE0F}",
    }
}

/// Which hosts an attachment may be downloaded from.
#[derive(Debug, Clone)]
pub struct CdnPolicy {
    pub hosts: HashSet<String>,
    pub https_only: bool,
}

impl Default for CdnPolicy {
    fn default() -> Self {
        Self {
            hosts: ["cdn.discordapp.com", "media.discordapp.net"]
                .into_iter()
                .map(String::from)
                .collect(),
            https_only: true,
        }
    }
}

impl CdnPolicy {
    fn trusts(&self, value: &str) -> bool {
        let Ok(url) = url::Url::parse(value) else {
            return false;
        };
        let scheme_ok = url.scheme() == "https" || (!self.https_only && url.scheme() == "http");
        let host = url.host_str().map(|h| match url.port() {
            Some(port) if !self.https_only => format!("{h}:{port}"),
            _ => h.to_string(),
        });
        scheme_ok && host.is_some_and(|h| self.hosts.contains(&h))
    }
}

pub struct DiscordAdapter {
    api: Arc<dyn DiscordApi>,
    guild_id: String,
    guild_name: String,
    app_id: String,
    rate_limited: Arc<dyn Fn(String) + Send + Sync>,
    names: Arc<NameCache>,
    places: Arc<NameCache>,
    cdn: CdnPolicy,
    http: HttpClient,
}

fn discord_error(op: &str, code: &str) -> AdapterError {
    AdapterError::Discord {
        op: op.to_string(),
        code: code.to_string(),
        retry_after_ms: None,
    }
}

fn clip(text: &str) -> String {
    if utf16_len(text) > DISCORD_MESSAGE_TEXT_LIMIT {
        format!(
            "{}\u{2026}",
            prefix_utf16(text, DISCORD_MESSAGE_TEXT_LIMIT - 1)
        )
    } else {
        text.to_string()
    }
}

fn buttons(body: &MessageBody) -> Vec<DiscordButton> {
    body.buttons
        .iter()
        .flatten()
        .map(|button| DiscordButton {
            custom_id: discord_custom_id(
                match button.action {
                    ButtonAction::Accept => "accept",
                    ButtonAction::Decline => "decline",
                    ButtonAction::Stop => "stop",
                },
                &button.token,
            ),
            label: button.label.clone(),
            style: match button.style {
                Some(ButtonStyle::Primary) => DiscordButtonStyle::Primary,
                Some(ButtonStyle::Danger) => DiscordButtonStyle::Danger,
                None => DiscordButtonStyle::Secondary,
            },
        })
        .collect()
}

fn snowflake_at(milliseconds: i128) -> i128 {
    (milliseconds - DISCORD_EPOCH_MS) << 22
}

fn snowflake_time(id: i128) -> i128 {
    (id >> 22) + DISCORD_EPOCH_MS
}

fn id_number(id: &str) -> AdapterResult<i128> {
    id.parse::<i128>()
        .map_err(|_| AdapterError::other(format!("invalid id: {id}")))
}

fn has_content(message: &DiscordHistoryMessage) -> bool {
    !discord_plain_text(&message.content).is_empty()
        || !message.attachments.is_empty()
        || !message.embeds.is_empty()
        || message.forwarded
}

fn left_out_note(count: usize) -> String {
    let messages = if count == 1 {
        "1 message of this channel has no text or files that CodeBot can read, so it is left out."
            .to_string()
    } else {
        format!(
            "{count} messages of this channel have no text or files that CodeBot can read, so they are left out."
        )
    };
    format!(
        "{messages} Possible causes: Discord gives CodeBot the text of a message only when the message mentions CodeBot, or the message is a system message, such as a member join. A person can mention CodeBot in a message so that CodeBot can read it."
    )
}

fn omitted_places(count: u64) -> String {
    format!(
        "This server has {count} more places that this list leaves out: the oldest threads first. messaging_post also takes the id of a place that is not listed, such as the last number of its Discord link. messaging_history reads only listed places."
    )
}

fn refused_before_post(error: &AdapterError) -> bool {
    matches!(error, AdapterError::Discord { code, .. }
        if !POSSIBLY_POSTED_CODES.contains(&code.as_str()) && !code.starts_with("http_5"))
}

fn sort_by_snowflake(messages: &mut [DiscordHistoryMessage]) {
    messages.sort_by_key(|m| m.id.parse::<i128>().unwrap_or(0));
}

/// The file at most `limit` bytes long, or `None` when it is longer (or empty).
async fn read_at_most(path: &str, limit: u64) -> AdapterResult<Option<Vec<u8>>> {
    let size = tokio::fs::metadata(path)
        .await
        .map_err(|e| AdapterError::other(e.to_string()))?
        .len();
    if size > limit {
        return Ok(None);
    }
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| AdapterError::other(e.to_string()))?;
    Ok((bytes.len() as u64 <= limit).then_some(bytes))
}

impl DiscordAdapter {
    pub fn new(
        ingress: &Arc<dyn Ingress>,
        guild_id: &str,
        guild_name: &str,
        app_id: &str,
        rate_limited: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Self {
        Self::with_api(
            ingress.discord(),
            guild_id,
            guild_name,
            app_id,
            rate_limited,
        )
    }

    pub fn with_api(
        api: Arc<dyn DiscordApi>,
        guild_id: &str,
        guild_name: &str,
        app_id: &str,
        rate_limited: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Self {
        Self {
            api,
            guild_id: guild_id.into(),
            guild_name: if guild_name.is_empty() {
                guild_id.into()
            } else {
                guild_name.into()
            },
            app_id: app_id.into(),
            rate_limited,
            names: Arc::new(NameCache::default()),
            places: Arc::new(NameCache::default()),
            cdn: CdnPolicy::default(),
            http: HttpClient::new(),
        }
    }

    pub fn with_cdn_policy(mut self, policy: CdnPolicy) -> Self {
        self.cdn = policy;
        self
    }

    /// One request, with the rate-limit wait and retry of the TypeScript, and the answer decoded.
    async fn call<A>(
        &self,
        request: DiscordApiRequest,
        decode: impl Fn(&Value) -> Result<A, InvalidDiscordValue>,
        file: Option<DiscordUploadFile>,
    ) -> AdapterResult<A> {
        let mut attempt = 0u32;
        loop {
            let outcome = self
                .api
                .call(request.clone(), file.clone())
                .await
                .and_then(|value| {
                    decode(&value).map_err(|_| discord_error(request.op(), "invalid_answer"))
                });
            match outcome {
                Err(AdapterError::Discord {
                    code,
                    retry_after_ms,
                    ..
                }) if code == "rate_limited" && attempt < RATE_LIMIT_RETRIES => {
                    let wait_ms = retry_after_ms.unwrap_or(1_000);
                    if wait_ms > RATE_LIMIT_WAIT_LIMIT_MS {
                        return Err(AdapterError::Discord {
                            op: request.op().into(),
                            code,
                            retry_after_ms,
                        });
                    }
                    if wait_ms > RATE_LIMIT_NOTICE_MS {
                        (self.rate_limited)(crate::js::iso_from_ms(now_ms() + wait_ms as i64));
                    }
                    tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    async fn ignored(
        &self,
        request: DiscordApiRequest,
        file: Option<DiscordUploadFile>,
    ) -> AdapterResult<()> {
        self.call(request, |_| Ok(()), file).await
    }

    async fn list_messages(
        &self,
        channel_id: &str,
        after: &str,
    ) -> AdapterResult<Vec<DiscordHistoryMessage>> {
        self.call(
            DiscordApiRequest::ListMessages {
                guild_id: self.guild_id.clone(),
                channel_id: channel_id.into(),
                after: after.into(),
                limit: DISCORD_LIST_MESSAGES_LIMIT,
            },
            decode_history,
            None,
        )
        .await
    }

    async fn read_pages(
        &self,
        channel_id: &str,
        mut cursor: String,
        before: i128,
    ) -> AdapterResult<Vec<DiscordHistoryMessage>> {
        let mut messages = Vec::new();
        for _ in 0..HISTORY_PAGES {
            let batch = self.list_messages(channel_id, &cursor).await?;
            let last = batch.last().cloned();
            let count = batch.len();
            messages.extend(batch);
            match last {
                Some(last)
                    if count >= DISCORD_LIST_MESSAGES_LIMIT && id_number(&last.id)? < before =>
                {
                    cursor = last.id
                }
                _ => break,
            }
        }
        Ok(messages)
    }

    /// The conversation that starts at the message `thread_key`: that message, the bot's replies to it and the replies to those.
    async fn chain(
        &self,
        channel_id: &str,
        thread_key: &str,
        before: i128,
    ) -> AdapterResult<Vec<DiscordHistoryMessage>> {
        let cursor = (id_number(thread_key)? - 1).to_string();
        let mut messages = self.read_pages(channel_id, cursor, before).await?;
        sort_by_snowflake(&mut messages);
        let mut bot_posts: HashSet<String> = HashSet::new();
        let mut chain = Vec::new();
        for message in messages {
            if id_number(&message.id)? >= before {
                break;
            }
            if message.author_is_bot {
                if message.reply_to_id.as_deref() != Some(thread_key) {
                    continue;
                }
                bot_posts.insert(message.id.clone());
                chain.push(message);
                continue;
            }
            let replies_to_chain = message
                .reply_to_id
                .as_ref()
                .is_some_and(|r| bot_posts.contains(r));
            if message.id == thread_key
                || message.reply_to_id.as_deref() == Some(thread_key)
                || replies_to_chain
            {
                chain.push(message);
            }
        }
        Ok(chain)
    }

    async fn preceding(
        &self,
        channel_id: &str,
        before: i128,
    ) -> AdapterResult<Vec<DiscordHistoryMessage>> {
        let cursor = (snowflake_at(snowflake_time(before) - PRECEDING_WINDOW_MS) - 1).to_string();
        let messages = self.read_pages(channel_id, cursor, before).await?;
        let mut found: Vec<DiscordHistoryMessage> = messages
            .into_iter()
            .filter(|m| m.id.parse::<i128>().is_ok_and(|id| id < before))
            .collect();
        sort_by_snowflake(&mut found);
        let skip = found.len().saturating_sub(PRECEDING_MESSAGES);
        Ok(found.split_off(skip))
    }

    async fn entries(&self, messages: Vec<DiscordHistoryMessage>) -> Vec<ContextEntry> {
        let ids: Vec<String> = messages
            .iter()
            .flat_map(|m| {
                let joined = std::iter::once(m.content.as_str())
                    .chain(m.embeds.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join("\n");
                discord_mention_ids(&joined)
            })
            .collect();
        let names = mention_names(
            ids,
            |user_id| async move { self.author_name(&user_id).await },
        )
        .await;
        messages
            .into_iter()
            .map(|message| ContextEntry {
                id: message.id.clone(),
                author_name: if message.author_is_bot {
                    format!("{} (bot)", message.author_name)
                } else {
                    message.author_name.clone()
                },
                text: with_mention_names(
                    &discord_context_text(
                        &discord_plain_text(&message.content),
                        &message.attachments,
                        &message.embeds,
                        message.forwarded,
                    ),
                    &names,
                ),
                sent_at: message.sent_at.clone(),
                files: (!message.attachments.is_empty())
                    .then(|| message.attachments.iter().map(inbound_file).collect()),
            })
            .collect()
    }

    async fn with_cdn_body(
        &self,
        url: &str,
        destination: &Path,
        max_bytes: u64,
    ) -> AdapterResult<()> {
        let mut current = url.to_string();
        let mut redirects = 0usize;
        loop {
            if !self.cdn.trusts(&current) {
                return Err(discord_error("download", "untrusted_file_url"));
            }
            let fetched = self
                .http
                .fetch_to_file(
                    &current,
                    Vec::new(),
                    destination,
                    max_bytes,
                    Duration::from_secs(120),
                )
                .await
                .map_err(|_| discord_error("download", "unreachable"))?;
            match fetched {
                FileFetch::Done => return Ok(()),
                FileFetch::TooLarge => return Err(discord_error("download", "too_large")),
                FileFetch::Status(status) => {
                    return Err(discord_error("download", &format!("http_{status}")));
                }
                FileFetch::Redirect(location) => {
                    if redirects >= REDIRECT_LIMIT {
                        return Err(discord_error("download", "redirect"));
                    }
                    redirects += 1;
                    let base = url::Url::parse(&current)
                        .map_err(|_| discord_error("download", "redirect"))?;
                    current = base
                        .join(&location)
                        .map_err(|_| discord_error("download", "redirect"))?
                        .to_string();
                }
            }
        }
    }
}

#[async_trait]
impl MessagingAdapter for DiscordAdapter {
    fn platform(&self) -> Platform {
        Platform::Discord
    }

    async fn identify(&self) -> AdapterResult<ConnectionIdentity> {
        Ok(ConnectionIdentity {
            workspace_id: self.guild_id.clone(),
            workspace_name: self.guild_name.clone(),
            bot_user_id: self.app_id.clone(),
            app_id: self.app_id.clone(),
            missing_scopes: Vec::new(),
        })
    }

    async fn post(&self, target: &MessageTarget, body: &MessageBody) -> AdapterResult<String> {
        self.call(
            DiscordApiRequest::CreateMessage {
                guild_id: self.guild_id.clone(),
                channel_id: target.platform_channel_id.clone(),
                content: clip(&body.text),
                reply_to: target.reply_thread_id.clone(),
                buttons: buttons(body),
                embeds: body.embeds.clone().filter(|e| !e.is_empty()),
            },
            decode_message_id,
            None,
        )
        .await
    }

    async fn edit(
        &self,
        target: &MessageTarget,
        message_id: &str,
        body: &MessageBody,
    ) -> AdapterResult<String> {
        self.ignored(
            DiscordApiRequest::EditMessage {
                guild_id: self.guild_id.clone(),
                channel_id: target.platform_channel_id.clone(),
                message_id: message_id.into(),
                content: clip(&body.text),
                buttons: buttons(body),
            },
            None,
        )
        .await?;
        Ok(message_id.to_string())
    }

    async fn post_private(
        &self,
        _target: &MessageTarget,
        _user_id: &str,
        text: &str,
        reply_handle: Option<&str>,
    ) -> AdapterResult<()> {
        let Some(handle) = reply_handle.filter(|h| !h.is_empty()) else {
            return Ok(());
        };
        self.ignored(
            DiscordApiRequest::InteractionReply {
                guild_id: self.guild_id.clone(),
                interaction_id: handle.into(),
                content: clip(text),
            },
            None,
        )
        .await
    }

    async fn react(
        &self,
        target: &MessageTarget,
        message_id: &str,
        reaction: StatusReaction,
        on: bool,
    ) -> AdapterResult<()> {
        self.ignored(
            DiscordApiRequest::React {
                guild_id: self.guild_id.clone(),
                channel_id: target.platform_channel_id.clone(),
                message_id: message_id.into(),
                emoji: reaction_emoji(reaction).into(),
                on,
            },
            None,
        )
        .await
    }

    async fn add_emoji(
        &self,
        target: &MessageTarget,
        message_id: &str,
        emoji: &str,
    ) -> AdapterResult<()> {
        self.ignored(
            DiscordApiRequest::React {
                guild_id: self.guild_id.clone(),
                channel_id: target.platform_channel_id.clone(),
                message_id: message_id.into(),
                emoji: emoji.into(),
                on: true,
            },
            None,
        )
        .await
    }

    async fn post_answer(
        &self,
        target: &MessageTarget,
        markdown: &str,
        replace_message_id: Option<&str>,
    ) -> AdapterResult<String> {
        let chunks = chunk_markdown(markdown, CHUNK_CHARACTERS);
        let mut chunks = chunks.iter();
        let first = chunks.next().map_or("", String::as_str);
        let first_id = match replace_message_id {
            Some(replace) => match self.edit(target, replace, &MessageBody::text(first)).await {
                Ok(_) => replace.to_string(),
                Err(_) => {
                    let _ = self
                        .ignored(
                            DiscordApiRequest::DeleteMessage {
                                guild_id: self.guild_id.clone(),
                                channel_id: target.platform_channel_id.clone(),
                                message_id: replace.into(),
                            },
                            None,
                        )
                        .await;
                    self.post(target, &MessageBody::text(first)).await?
                }
            },
            None => self.post(target, &MessageBody::text(first)).await?,
        };
        for chunk in chunks {
            self.post(target, &MessageBody::text(chunk.as_str()))
                .await?;
        }
        Ok(first_id)
    }

    async fn post_embeds(
        &self,
        target: &MessageTarget,
        markdown: &str,
        embeds: &[DiscordEmbed],
    ) -> AdapterResult<String> {
        let chunks = if markdown.is_empty() {
            Vec::new()
        } else {
            chunk_markdown(markdown, CHUNK_CHARACTERS)
        };
        let mut chunks = chunks.iter();
        let first = chunks.next().map_or("", String::as_str);
        let first_id = self
            .post(
                target,
                &MessageBody {
                    text: first.into(),
                    buttons: None,
                    embeds: Some(embeds.to_vec()),
                },
            )
            .await?;
        for chunk in chunks {
            self.post(target, &MessageBody::text(chunk.as_str()))
                .await?;
        }
        Ok(first_id)
    }

    async fn upload(
        &self,
        target: &MessageTarget,
        files: &[AnswerFile],
    ) -> AdapterResult<UploadResult> {
        let mut skipped = Vec::new();
        for file in files {
            let attempt: AdapterResult<bool> = async {
                let Some(bytes) = read_at_most(&file.path, DISCORD_UPLOAD_BYTES_LIMIT).await?
                else {
                    return Ok(false);
                };
                if bytes.is_empty() {
                    return Ok(false);
                }
                self.ignored(
                    DiscordApiRequest::Upload {
                        guild_id: self.guild_id.clone(),
                        channel_id: target.platform_channel_id.clone(),
                        reply_to: target.reply_thread_id.clone(),
                        filename: file.name.clone(),
                        content: None,
                    },
                    Some(DiscordUploadFile {
                        bytes,
                        mime_type: file.mime_type.clone(),
                    }),
                )
                .await?;
                Ok(true)
            }
            .await;
            if !matches!(attempt, Ok(true)) {
                skipped.push(file.name.clone());
            }
        }
        Ok(UploadResult {
            skipped,
            first_id: None,
        })
    }

    async fn post_file_with_text(
        &self,
        target: &MessageTarget,
        markdown: &str,
        file: &AnswerFile,
    ) -> AdapterResult<Option<String>> {
        let chunks = chunk_markdown(markdown, CHUNK_CHARACTERS);
        let content = if chunks.len() == 1 {
            chunks[0].clone()
        } else {
            String::new()
        };
        if content.trim_matches(is_js_space).is_empty() {
            return Ok(None);
        }
        let Ok(Some(bytes)) = read_at_most(&file.path, DISCORD_UPLOAD_BYTES_LIMIT).await else {
            return Ok(None);
        };
        if bytes.is_empty() {
            return Ok(None);
        }
        let posted = self
            .call(
                DiscordApiRequest::Upload {
                    guild_id: self.guild_id.clone(),
                    channel_id: target.platform_channel_id.clone(),
                    reply_to: target.reply_thread_id.clone(),
                    filename: file.name.clone(),
                    content: Some(content),
                },
                decode_message_id,
                Some(DiscordUploadFile {
                    bytes,
                    mime_type: file.mime_type.clone(),
                }),
            )
            .await;
        match posted {
            Ok(id) => Ok(Some(id)),
            Err(error) if refused_before_post(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn history(
        &self,
        platform_channel_id: &str,
        thread_key: &str,
        after_id: Option<&str>,
        before_id: &str,
    ) -> AdapterResult<Vec<ContextEntry>> {
        let after = after_id
            .filter(|a| !a.is_empty())
            .map(id_number)
            .transpose()?;
        let before = id_number(before_id)?;
        let messages = if thread_key == before_id {
            self.preceding(platform_channel_id, before).await?
        } else {
            self.chain(platform_channel_id, thread_key, before).await?
        };
        let mut kept = Vec::new();
        for message in messages {
            if !message.author_is_bot
                && has_content(&message)
                && after.is_none_or(|a| id_number(&message.id).is_ok_and(|id| id > a))
            {
                kept.push(message);
            }
        }
        Ok(self.entries(kept).await)
    }

    async fn recent(
        &self,
        platform_channel_id: &str,
        thread_key: Option<&str>,
        limit: usize,
        _filter: &HistoryFilter,
    ) -> AdapterResult<RecentMessages> {
        let now = i128::from(now_ms());
        let last_n = |mut entries: Vec<ContextEntry>| {
            let skip = entries.len().saturating_sub(limit);
            entries.split_off(skip)
        };
        if let Some(thread_key) = thread_key.filter(|t| !t.is_empty()) {
            let chain = self
                .chain(
                    platform_channel_id,
                    thread_key,
                    snowflake_at(now + CLOCK_MARGIN_MS),
                )
                .await?;
            let with_content: Vec<_> = chain.into_iter().filter(has_content).collect();
            return Ok(RecentMessages {
                messages: last_n(self.entries(with_content).await),
                note: None,
            });
        }
        let mut calls = 0usize;
        let mut visible: Option<Vec<DiscordHistoryMessage>> = None;
        let mut left_out = 0usize;
        let mut none = false;
        for window in RECENT_WINDOWS_MS {
            let mut read: Vec<DiscordHistoryMessage> = Vec::new();
            let mut cursor = (snowflake_at(now - window) - 1).to_string();
            let mut complete = false;
            while calls < RECENT_CALLS && !complete {
                calls += 1;
                let batch = self.list_messages(platform_channel_id, &cursor).await?;
                let last = batch.last().cloned();
                complete = last.is_none() || batch.len() < DISCORD_LIST_MESSAGES_LIMIT;
                read.extend(batch);
                if let Some(last) = last {
                    cursor = last.id;
                }
            }
            if !complete && visible.is_some() {
                break;
            }
            let shown: Vec<_> = read.iter().filter(|m| has_content(m)).cloned().collect();
            left_out = read.len() - shown.len();
            none = complete
                && read.is_empty()
                && window == RECENT_WINDOWS_MS[RECENT_WINDOWS_MS.len() - 1];
            let enough = shown.len() >= limit;
            visible = Some(shown);
            if !complete || enough || calls >= RECENT_CALLS {
                break;
            }
        }
        let Some(mut visible) = visible else {
            return Ok(RecentMessages::default());
        };
        sort_by_snowflake(&mut visible);
        let messages = last_n(self.entries(visible).await);
        if none {
            return Ok(RecentMessages {
                messages,
                note: Some(NO_RECENT_MESSAGES.to_string()),
            });
        }
        if left_out > 0 && messages.len() < limit {
            return Ok(RecentMessages {
                messages,
                note: Some(left_out_note(left_out)),
            });
        }
        Ok(RecentMessages {
            messages,
            note: None,
        })
    }

    async fn download(
        &self,
        file: &InboundFile,
        destination: &Path,
        max_bytes: u64,
    ) -> AdapterResult<()> {
        self.with_cdn_body(&file.url, destination, max_bytes).await
    }

    async fn author_name(&self, user_id: &str) -> AdapterResult<String> {
        let api = Arc::clone(&self.api);
        let guild_id = self.guild_id.clone();
        let id = user_id.to_string();
        Ok(self
            .names
            .get(user_id, move || async move {
                let request = DiscordApiRequest::Member {
                    guild_id,
                    user_id: id.clone(),
                };
                match api
                    .call(request, None)
                    .await
                    .ok()
                    .and_then(|v| decode_name(&v).ok())
                {
                    Some(name) => (name, true),
                    None => (id, false),
                }
            })
            .await)
    }

    async fn place_name(&self, platform_channel_id: &str) -> AdapterResult<String> {
        let api = Arc::clone(&self.api);
        let guild_id = self.guild_id.clone();
        let id = platform_channel_id.to_string();
        Ok(self
            .places
            .get(platform_channel_id, move || async move {
                let request = DiscordApiRequest::Channel {
                    guild_id,
                    channel_id: id.clone(),
                };
                match api
                    .call(request, None)
                    .await
                    .ok()
                    .and_then(|v| decode_name(&v).ok())
                {
                    Some(name) => (format!("#{name}"), true),
                    None => (id, false),
                }
            })
            .await)
    }

    async fn places(&self) -> AdapterResult<MessagingPlaces> {
        let list = self
            .call(
                DiscordApiRequest::ListChannels {
                    guild_id: self.guild_id.clone(),
                },
                decode_channels,
                None,
            )
            .await?;
        Ok(MessagingPlaces {
            places: list
                .channels
                .into_iter()
                .map(|channel| match channel.kind {
                    DiscordChannelKind::Channel => MessagingPlace {
                        id: channel.id,
                        name: format!("#{}", channel.name),
                        kind: PlaceKind::Channel,
                        read_only: None,
                    },
                    DiscordChannelKind::Thread => MessagingPlace {
                        id: channel.id,
                        name: channel.name,
                        kind: PlaceKind::Thread,
                        read_only: None,
                    },
                })
                .collect(),
            note: (list.omitted > 0).then(|| omitted_places(list.omitted)),
        })
    }

    async fn roles(&self) -> AdapterResult<Vec<RoleSummary>> {
        self.call(
            DiscordApiRequest::ListRoles {
                guild_id: self.guild_id.clone(),
            },
            decode_roles,
            None,
        )
        .await
    }

    fn mention(&self, user_id: &str) -> String {
        if !user_id.is_empty() && user_id.bytes().all(|b| b.is_ascii_digit()) {
            format!("<@{user_id}>")
        } else {
            user_id.to_string()
        }
    }
}
