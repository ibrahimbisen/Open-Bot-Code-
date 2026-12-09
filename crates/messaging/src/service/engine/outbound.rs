//! What agents do on a platform (`#outboundPlaces`, `#outboundHistory`, `#outboundPost`, `#outboundDiscord`,
//! `#outboundTelegram`, `#outboundSlack`) and the context sources of the threads (`#promptContext`,
//! `#recentMessages`) of messaging-service.ts. The answers have the shapes of the TypeScript ones.
use super::{MessagingService, ServiceError, ServiceResult, warn_failed};
use crate::discord::api::DiscordEmbed;
use crate::host::filtered_recent;
use crate::service::outcome::{RefusalCause, refusal};
use crate::service::ports::{Origin, PortResult};
use crate::service::texts;
use crate::slack::render::slack_pinged_users;
use crate::store::Link;
use crate::types::{
    AdapterError, AnswerFile, HistoryFilter, MessageTarget, MessagingPlaces, Platform,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const WHATSAPP_ALLOWED_PLACES: &str = "This list has only the WhatsApp chats that the user allowed, not all chats of this number. For a chat that is not in it, tell the user to open Marketplace, then Apps, then WhatsApp, and to use Add contact or Add group for this number. A place with readOnly is read only: read its history, but CodeBot cannot post in it.";

fn refused(error: &AdapterError) -> String {
    refusal(&RefusalCause::from(error))
}

/// `MessagingHistoryScope`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryScope {
    Channel,
    Conversation,
}

/// `MessagingDiscordSend`, `MessagingTelegramSend` and `MessagingSlackSend` in one shape (each platform uses its
/// own fields).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum OutboundSend {
    #[serde(rename_all = "camelCase")]
    Reply {
        #[serde(default)]
        channel_id: String,
        #[serde(default)]
        message_id: String,
        #[serde(default)]
        thread_id: String,
        #[serde(default)]
        thread_key: String,
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    Post {
        #[serde(default)]
        channel_id: String,
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    React {
        #[serde(default)]
        channel_id: String,
        message_id: String,
        emoji: String,
    },
}

/// `ping` of a post: the people the post named, so their replies reach the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PostPing {
    pub user_ids: Vec<String>,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform_channel_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_key: Option<String>,
}

/// The answer of `post`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum PostOutcome {
    #[serde(rename_all = "camelCase")]
    Posted {
        posted: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        skipped_files: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ping: Option<PostPing>,
    },
    Failed {
        error: String,
        failure: String,
    },
}

impl PostOutcome {
    fn failed(error: impl Into<String>, failure: &str) -> Self {
        PostOutcome::Failed {
            error: error.into(),
            failure: failure.into(),
        }
    }
}

/// Every text of an embed, in a fixed order (`redactEmbed` masks each one).
fn embed_texts(embed: &mut DiscordEmbed) -> Vec<&mut String> {
    let mut out: Vec<&mut String> = Vec::new();
    let DiscordEmbed {
        title,
        description,
        url,
        author,
        footer,
        thumbnail,
        image,
        fields,
        ..
    } = embed;
    out.extend(title.as_mut());
    out.extend(description.as_mut());
    out.extend(url.as_mut());
    if let Some(author) = author {
        out.push(&mut author.name);
        out.extend(author.url.as_mut());
        out.extend(author.icon_url.as_mut());
    }
    if let Some(footer) = footer {
        out.push(&mut footer.text);
        out.extend(footer.icon_url.as_mut());
    }
    if let Some(thumbnail) = thumbnail {
        out.push(&mut thumbnail.url);
    }
    if let Some(image) = image {
        out.push(&mut image.url);
    }
    if let Some(fields) = fields {
        for field in fields {
            out.push(&mut field.name);
            out.push(&mut field.value);
        }
    }
    out
}

impl MessagingService {
    async fn redact_embeds(&self, mut embeds: Vec<DiscordEmbed>) -> PortResult<Vec<DiscordEmbed>> {
        let texts: Vec<String> = embeds
            .iter_mut()
            .flat_map(|embed| embed_texts(embed).into_iter().map(|text| text.clone()))
            .collect();
        if texts.is_empty() {
            return Ok(embeds);
        }
        let mut redacted = self.0.ports.redact_post_texts(&texts).await?.into_iter();
        for embed in &mut embeds {
            for text in embed_texts(embed) {
                if let Some(value) = redacted.next() {
                    *text = value;
                }
            }
        }
        Ok(embeds)
    }

    /// `#outboundPlaces`.
    pub async fn places(&self, connection_id: &str) -> Value {
        let Some(live) = self
            .live(connection_id)
            .filter(|live| live.identity().is_some())
        else {
            return json!({ "error": texts::NOT_RUNNING });
        };
        match live.adapter.places().await {
            Ok(list) => {
                let list = if live.platform == Platform::Whatsapp {
                    MessagingPlaces {
                        note: Some(WHATSAPP_ALLOWED_PLACES.into()),
                        ..list
                    }
                } else {
                    list
                };
                serde_json::to_value(list).unwrap_or(Value::Null)
            }
            Err(error) => json!({ "error": refused(&error) }),
        }
    }

    /// `#outboundHistory`.
    pub async fn history(
        &self,
        connection_id: &str,
        place_id: &str,
        limit: usize,
        filter: &HistoryFilter,
    ) -> Value {
        let Some(live) = self
            .live(connection_id)
            .filter(|live| live.identity().is_some())
        else {
            return json!({ "error": texts::NOT_RUNNING });
        };
        let read = async {
            let places = live.adapter.places().await?;
            let Some(place) = places
                .places
                .into_iter()
                .find(|candidate| candidate.id == place_id)
            else {
                return Ok(json!({
                    "error": "This connection has no place with that id. Call codebot.messaging_list_places with the connection for the ids."
                }));
            };
            let recent =
                filtered_recent(live.adapter.as_ref(), place_id, None, limit, filter).await?;
            let mut history = json!({ "platform": live.platform, "place": place.name, "messages": recent.messages });
            if let Some(note) = recent.note {
                history["note"] = json!(note);
            }
            Ok::<Value, AdapterError>(json!({ "history": history }))
        };
        match read.await {
            Ok(value) => value,
            Err(error) => json!({
                "error": format!("{} When the platform limits reads, try again in a minute.", refused(&error))
            }),
        }
    }

    /// `#outboundPost`: an agent's post (text, files, Discord embeds) in a place of a connection.
    pub async fn post(
        &self,
        connection_id: &str,
        named: &MessageTarget,
        markdown: &str,
        files: &[AnswerFile],
        embeds: Vec<DiscordEmbed>,
    ) -> ServiceResult<PostOutcome> {
        let Some(live) = self.live(connection_id) else {
            return Ok(PostOutcome::failed(texts::NOT_RUNNING, "not-running"));
        };
        let Some(identity) = live.identity() else {
            return Ok(PostOutcome::failed(texts::NOT_RUNNING, "not-running"));
        };
        let adapter = &live.adapter;
        let target = MessageTarget {
            platform_channel_id: adapter
                .place_id(&named.platform_channel_id)
                .unwrap_or_else(|| named.platform_channel_id.clone()),
            reply_thread_id: named.reply_thread_id.clone(),
        };
        let embeds_allowed = live.platform == Platform::Discord;
        if !embeds.is_empty() && !embeds_allowed {
            return Ok(PostOutcome::failed(
                "Only a Discord post can have embeds. Post the text alone.",
                "refused",
            ));
        }
        if live.platform == Platform::Telegram
            && target.platform_channel_id != identity.workspace_id
        {
            return Ok(PostOutcome::failed(
                "A Telegram connection posts only in its own chat. Use the connection of that chat.",
                "refused",
            ));
        }
        let guild_id = (live.platform == Platform::Discord).then(|| identity.workspace_id.clone());
        let text = self
            .0
            .ports
            .redact_post_texts(&[markdown.to_string()])
            .await?
            .into_iter()
            .next()
            .unwrap_or_default();
        let bot_user_id = identity.bot_user_id.clone();
        let pinged: Vec<String> = if live.platform == Platform::Slack {
            slack_pinged_users(&text)
                .into_iter()
                .filter(|user| *user != bot_user_id)
                .collect()
        } else {
            Vec::new()
        };
        let direct = adapter.direct_chat(&target);
        let direct_ping = |posted: String| {
            direct.as_ref().map(|chat| PostPing {
                user_ids: vec![chat.user_id.clone()],
                text: posted,
                platform_channel_id: Some(target.platform_channel_id.clone()),
                thread_key: Some(chat.thread_key.clone()),
            })
        };
        let url_of = |message_id: &str| {
            guild_id.as_ref().map(|guild| {
                format!(
                    "https://discord.com/channels/{guild}/{}/{message_id}",
                    target.platform_channel_id
                )
            })
        };
        if crate::js::js_trim(&text).is_empty() && embeds.is_empty() && !files.is_empty() {
            let uploaded = match adapter.upload(&target, files).await {
                Ok(uploaded) => uploaded,
                Err(error) => {
                    return Ok(PostOutcome::failed(
                        format!(
                            "{} A file can be in the place already. Do not post it again only because of this error.",
                            refused(&error)
                        ),
                        "unknown",
                    ));
                }
            };
            let sent: Vec<&str> = files
                .iter()
                .map(|file| file.name.as_str())
                .filter(|name| !uploaded.skipped.iter().any(|skipped| skipped == name))
                .collect();
            if sent.is_empty() {
                return Ok(PostOutcome::failed(
                    "No file was sent: a file can be empty, too large for the platform or not readable, or its send failed on the way. A file can be in the place already. Do not post it again only because of this error.",
                    "unknown",
                ));
            }
            let summary = format!("Files: {}", sent.join(", "));
            let first_id = uploaded.first_id.clone().filter(|id| !id.is_empty());
            if let Some(first) = &first_id {
                adapter.remember_post(&target, first, &summary);
            }
            return Ok(PostOutcome::Posted {
                posted: true,
                message_id: first_id,
                url: None,
                skipped_files: (!uploaded.skipped.is_empty()).then(|| uploaded.skipped.clone()),
                ping: direct_ping(summary),
            });
        }
        let single = (files.len() == 1 && embeds.is_empty()).then(|| &files[0]);
        if let Some(file) = single {
            match adapter.post_file_with_text(&target, &text, file).await {
                Err(error) => return Ok(PostOutcome::failed(refused(&error), "unknown")),
                Ok(Some(message_id)) => {
                    let remembered = format!("{text}\nFiles: {}", file.name);
                    adapter.remember_post(&target, &message_id, &remembered);
                    return Ok(PostOutcome::Posted {
                        posted: true,
                        url: url_of(&message_id),
                        message_id: Some(message_id),
                        skipped_files: None,
                        ping: direct_ping(remembered),
                    });
                }
                Ok(None) => {}
            }
        }
        let posted = if embeds_allowed && !embeds.is_empty() {
            let embeds = self.redact_embeds(embeds).await?;
            adapter.post_embeds(&target, &text, &embeds).await
        } else {
            adapter.post_answer(&target, &text, None).await
        };
        let message_id = match posted {
            Ok(message_id) => message_id,
            Err(error) => {
                return Ok(PostOutcome::failed(
                    format!(
                        "{} A long text goes in more than one post, so a part of it can be posted already. Do not post it again only because of this error.",
                        refused(&error)
                    ),
                    "unknown",
                ));
            }
        };
        let ping = if pinged.is_empty() {
            direct_ping(text.clone())
        } else {
            Some(PostPing {
                user_ids: pinged,
                text: text.clone(),
                platform_channel_id: None,
                thread_key: None,
            })
        };
        let skipped_files: Vec<String> = if files.is_empty() {
            Vec::new()
        } else {
            match adapter.upload(&target, files).await {
                Ok(uploaded) => uploaded.skipped,
                Err(error) => {
                    warn_failed(&ServiceError::Adapter(error));
                    files.iter().map(|file| file.name.clone()).collect()
                }
            }
        };
        let sent: Vec<&str> = files
            .iter()
            .map(|file| file.name.as_str())
            .filter(|name| !skipped_files.iter().any(|skipped| skipped == name))
            .collect();
        let remembered = if sent.is_empty() {
            text.clone()
        } else {
            format!("{text}\nFiles: {}", sent.join(", "))
        };
        adapter.remember_post(&target, &message_id, &remembered);
        Ok(PostOutcome::Posted {
            posted: true,
            url: url_of(&message_id),
            message_id: Some(message_id),
            skipped_files: (!skipped_files.is_empty()).then_some(skipped_files),
            ping,
        })
    }

    /// `#outboundDiscord`, `#outboundTelegram`, `#outboundSlack`: a reply, a post or an emoji reaction.
    /// Answers `{posted: true}` or `{failure}`.
    pub async fn send(
        &self,
        platform: Platform,
        connection_id: &str,
        send: OutboundSend,
    ) -> ServiceResult<Value> {
        let live = self.live(connection_id).filter(|live| {
            live.platform == platform && live.identity().is_some() && platform != Platform::Whatsapp
        });
        let Some(live) = live else {
            return Ok(json!({ "failure": "not-running" }));
        };
        let chat_id = live
            .identity()
            .map(|identity| identity.workspace_id)
            .unwrap_or_default();
        let target = match &send {
            OutboundSend::React {
                channel_id,
                message_id,
                emoji,
            } => {
                let place = if platform == Platform::Telegram {
                    chat_id.clone()
                } else {
                    channel_id.clone()
                };
                let target = MessageTarget {
                    platform_channel_id: place,
                    reply_thread_id: None,
                };
                return Ok(
                    match live.adapter.add_emoji(&target, message_id, emoji).await {
                        Ok(()) => json!({ "posted": true }),
                        Err(error) => {
                            warn_failed(&ServiceError::Adapter(error));
                            json!({ "failure": "refused" })
                        }
                    },
                );
            }
            OutboundSend::Reply {
                channel_id,
                message_id,
                thread_id,
                thread_key,
                ..
            } => match platform {
                Platform::Telegram => MessageTarget {
                    platform_channel_id: chat_id,
                    reply_thread_id: Some(format!("{thread_key}:{message_id}")),
                },
                Platform::Slack => MessageTarget {
                    platform_channel_id: channel_id.clone(),
                    reply_thread_id: Some(thread_id.clone()),
                },
                _ => MessageTarget {
                    platform_channel_id: channel_id.clone(),
                    reply_thread_id: Some(message_id.clone()),
                },
            },
            OutboundSend::Post { channel_id, .. } => MessageTarget {
                platform_channel_id: if platform == Platform::Telegram {
                    chat_id
                } else {
                    channel_id.clone()
                },
                reply_thread_id: None,
            },
        };
        let text = match &send {
            OutboundSend::Reply { text, .. } | OutboundSend::Post { text, .. } => text.clone(),
            OutboundSend::React { .. } => String::new(),
        };
        Ok(
            match self
                .post(connection_id, &target, &text, &[], Vec::new())
                .await?
            {
                PostOutcome::Posted { .. } => json!({ "posted": true }),
                PostOutcome::Failed { failure, .. } => json!({ "failure": failure }),
            },
        )
    }

    /// `#promptContext`: the place and the messages since the agent's last turn in this conversation.
    pub async fn prompt_context(&self, link: &Link, origin: &Origin) -> ServiceResult<Value> {
        let Some(live) = self.live(&link.connection_id) else {
            return Ok(json!({
                "workspaceName": Value::Null,
                "place": link.title,
                "messages": [],
                "cursor": Value::Null,
                "skippedFiles": [],
            }));
        };
        let workspace_name = live.record().workspace_name;
        let place = if link.is_direct {
            "direct message".to_string()
        } else {
            live.adapter.place_name(&link.platform_channel_id).await?
        };
        let messages = live
            .adapter
            .history(
                &link.platform_channel_id,
                &link.thread_key,
                link.history_cursor.as_deref(),
                &origin.platform_message_id,
            )
            .await
            .unwrap_or_default();
        Ok(json!({
            "workspaceName": workspace_name,
            "place": place,
            "messages": messages,
            "cursor": origin.platform_message_id,
            "skippedFiles": [],
        }))
    }

    /// `#recentMessages`: the newest messages of the conversation or its place. `null` when the connection does not
    /// run.
    pub async fn recent_messages(
        &self,
        link: &Link,
        scope: HistoryScope,
        limit: usize,
        filter: &HistoryFilter,
    ) -> ServiceResult<Value> {
        let Some(live) = self
            .live(&link.connection_id)
            .filter(|live| live.identity().is_some())
        else {
            return Ok(Value::Null);
        };
        let place = if link.is_direct {
            "direct message".to_string()
        } else {
            live.adapter.place_name(&link.platform_channel_id).await?
        };
        let thread = (scope == HistoryScope::Conversation).then_some(link.thread_key.as_str());
        let recent = filtered_recent(
            live.adapter.as_ref(),
            &link.platform_channel_id,
            thread,
            limit,
            filter,
        )
        .await?;
        let mut value =
            json!({ "platform": live.platform, "place": place, "messages": recent.messages });
        if let Some(note) = recent.note {
            value["note"] = json!(note);
        }
        Ok(value)
    }
}
