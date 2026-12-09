//! The Telegram adapter (`TelegramAdapter` in `telegram-driver.ts`): posts, edits, reactions, files and history
//! through a [`TelegramGateway`].
use super::chats::TelegramChatState;
use super::gateway::{
    TELEGRAM_FILE_BYTES_LIMIT, TELEGRAM_TEXT_LIMIT, TelegramCallResult, TelegramGateway,
};
use super::render::{
    escape_html, has_telegram_mention, telegram_chunks, telegram_html, telegram_plain_text,
};
use super::updates::{
    CALLBACK_ACCEPT, CALLBACK_DECLINE, CALLBACK_STOP, telegram_placement, telegram_thread_key,
};
use crate::ingress::Ingress;
use crate::js::{iso_from_ms, now_ms, prefix_utf16};
use crate::types::{
    AdapterError, AdapterResult, AnswerFile, ButtonAction, ConnectionIdentity, ContextEntry,
    HistoryFilter, InboundFile, MessageBody, MessageTarget, MessagingAdapter, MessagingPlace,
    MessagingPlaces, PlaceKind, Platform, RecentMessages, StatusReaction, UploadResult,
};
use async_trait::async_trait;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

const RATE_LIMIT_RETRIES: u32 = 3;
const RATE_LIMIT_WAIT_LIMIT_S: u64 = 60;
const RATE_LIMIT_NOTICE_S: u64 = 5;

/// A mention of a user id in a status post (`@id`, as `mention` writes it), made into a link to that user.
static STATUS_MENTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("@\u{2060}?([0-9]+)").unwrap());

fn reaction_emoji(reaction: StatusReaction) -> &'static str {
    match reaction {
        StatusReaction::Received => "\u{1F440}",
        StatusReaction::Done => "\u{1F44C}",
        StatusReaction::Failed => "\u{1F494}",
        StatusReaction::Stopped => "\u{1FAE1}",
    }
}

pub struct TelegramAdapter {
    ingress: Arc<dyn Ingress>,
    gateway: Arc<dyn TelegramGateway>,
    bot_id: String,
    chat_id: String,
    state: Arc<TelegramChatState>,
    rate_limited: Arc<dyn Fn(String) + Send + Sync>,
}

/// The text of one part of an answer, as HTML or as plain text.
struct AnswerText {
    text: String,
    html: bool,
}

impl TelegramAdapter {
    pub fn new(
        ingress: Arc<dyn Ingress>,
        bot_id: &str,
        chat_id: &str,
        state: Arc<TelegramChatState>,
        rate_limited: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Self {
        let gateway = ingress.telegram();
        Self {
            ingress,
            gateway,
            bot_id: bot_id.into(),
            chat_id: chat_id.into(),
            state,
            rate_limited,
        }
    }

    fn chat_number(target_chat: &str) -> Value {
        target_chat
            .trim()
            .parse::<i64>()
            .map_or(Value::Null, Value::from)
    }

    fn status_html(&self, text: &str) -> String {
        let html = telegram_html(text, None);
        STATUS_MENTION
            .replace_all(&html, |caps: &regex::Captures| {
                let user_id = &caps[1];
                let name = self
                    .state
                    .name(user_id)
                    .unwrap_or_else(|| user_id.to_string());
                format!(
                    "<a href=\"tg://user?id={user_id}\">{}</a>",
                    escape_html(&name)
                )
            })
            .into_owned()
    }

    fn content(&self, body: &MessageBody) -> Map<String, Value> {
        let mut content = Map::new();
        content.insert("text".into(), Value::String(self.status_html(&body.text)));
        content.insert("parse_mode".into(), json!("HTML"));
        content.insert(
            "link_preview_options".into(),
            json!({ "is_disabled": true }),
        );
        if let Some(buttons) = body.buttons.as_ref().filter(|b| !b.is_empty()) {
            let row: Vec<Value> = buttons
                .iter()
                .map(|button| {
                    let prefix = match button.action {
                        ButtonAction::Accept => CALLBACK_ACCEPT,
                        ButtonAction::Decline => CALLBACK_DECLINE,
                        ButtonAction::Stop => CALLBACK_STOP,
                    };
                    json!({ "text": button.label, "callback_data": format!("{prefix}{}", button.token) })
                })
                .collect();
            content.insert("reply_markup".into(), json!({ "inline_keyboard": [row] }));
        }
        content
    }

    fn placement(params: &mut Map<String, Value>, target: &MessageTarget) {
        let placement = telegram_placement(target);
        if let Some(topic) = placement.message_thread_id {
            params.insert("message_thread_id".into(), json!(topic));
        }
        if let Some(reply) = placement.reply_to_message_id {
            params.insert(
                "reply_parameters".into(),
                json!({ "message_id": reply, "allow_sending_without_reply": true }),
            );
        }
    }

    async fn call(
        &self,
        method: &str,
        params: Map<String, Value>,
    ) -> AdapterResult<TelegramCallResult> {
        let params = Value::Object(params);
        let mut attempt = 0u32;
        loop {
            match self
                .gateway
                .call(&self.bot_id, method, params.clone())
                .await
            {
                Err(AdapterError::Telegram {
                    error_code: 429,
                    retry_after,
                    ..
                }) if attempt < RATE_LIMIT_RETRIES => {
                    let wait_s = retry_after.unwrap_or(1).clamp(1, RATE_LIMIT_WAIT_LIMIT_S);
                    if wait_s > RATE_LIMIT_NOTICE_S {
                        (self.rate_limited)(iso_from_ms(now_ms() + (wait_s as i64) * 1_000));
                    }
                    tokio::time::sleep(Duration::from_secs(wait_s)).await;
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    fn posted(&self, target: &MessageTarget, message_id: Option<i64>) -> AdapterResult<String> {
        let Some(message_id) = message_id else {
            return Err(AdapterError::other("no_message_id"));
        };
        if target.reply_thread_id.is_some() {
            self.state
                .remember_thread(message_id, &telegram_thread_key(target));
        }
        Ok(message_id.to_string())
    }

    async fn post_text(&self, target: &MessageTarget, text: &AnswerText) -> AdapterResult<String> {
        let mut params = Map::new();
        params.insert(
            "chat_id".into(),
            Self::chat_number(&target.platform_channel_id),
        );
        params.insert("text".into(), Value::String(text.text.clone()));
        if text.html {
            params.insert("parse_mode".into(), json!("HTML"));
        }
        params.insert(
            "link_preview_options".into(),
            json!({ "is_disabled": true }),
        );
        Self::placement(&mut params, target);
        let result = self.call("sendMessage", params).await?;
        self.posted(target, result.message_id)
    }

    async fn edit_text(
        &self,
        target: &MessageTarget,
        message_id: &str,
        text: &AnswerText,
    ) -> AdapterResult<()> {
        let mut params = Map::new();
        params.insert(
            "chat_id".into(),
            Self::chat_number(&target.platform_channel_id),
        );
        params.insert("message_id".into(), message_number(message_id));
        params.insert("text".into(), Value::String(text.text.clone()));
        if text.html {
            params.insert("parse_mode".into(), json!("HTML"));
        }
        params.insert(
            "link_preview_options".into(),
            json!({ "is_disabled": true }),
        );
        self.call("editMessageText", params).await.map(|_| ())
    }

    /// Sends the HTML form of a part, and the plain text when it is too long or Telegram cannot parse it.
    async fn answer_part<F, Fut, T>(&self, markdown: &str, send: F) -> AdapterResult<T>
    where
        F: Fn(AnswerText) -> Fut,
        Fut: std::future::Future<Output = AdapterResult<T>>,
    {
        let name_of = |user_id: &str| {
            self.state
                .name(user_id)
                .unwrap_or_else(|| user_id.to_string())
        };
        let html = telegram_html(markdown, Some(&name_of));
        let plain = || {
            send(AnswerText {
                text: telegram_plain_text(markdown),
                html: false,
            })
        };
        if html.len() > TELEGRAM_TEXT_LIMIT {
            return plain().await;
        }
        match send(AnswerText {
            text: html,
            html: true,
        })
        .await
        {
            Err(failure) if unparsable(&failure) => plain().await,
            other => other,
        }
    }
}

fn message_number(message_id: &str) -> Value {
    message_id
        .trim()
        .parse::<i64>()
        .map_or(Value::Null, Value::from)
}

fn not_modified(failure: &AdapterError) -> bool {
    matches!(failure, AdapterError::Telegram { error_code: 400, description, .. } if description.to_lowercase().contains("not modified"))
}

fn unparsable(failure: &AdapterError) -> bool {
    matches!(failure, AdapterError::Telegram { error_code: 400, description, .. } if description.to_lowercase().contains("parse entities"))
}

#[async_trait]
impl MessagingAdapter for TelegramAdapter {
    fn platform(&self) -> Platform {
        Platform::Telegram
    }

    fn searches_history(&self) -> bool {
        self.state.searches_history()
    }

    fn can_remove(&self) -> bool {
        true
    }

    async fn identify(&self) -> AdapterResult<ConnectionIdentity> {
        if self.state.bot_username().is_empty() {
            let _hold = self.ingress.acquire(Platform::Telegram);
            let me = self.call("getMe", Map::new()).await?;
            if let Some(username) = me.username.filter(|u| !u.is_empty()) {
                self.state.set_bot_username(&username);
            }
        }
        let title = self.state.title();
        Ok(ConnectionIdentity {
            workspace_id: self.chat_id.clone(),
            workspace_name: if title.is_empty() {
                self.chat_id.clone()
            } else {
                title
            },
            bot_user_id: self.bot_id.clone(),
            app_id: self.bot_id.clone(),
            missing_scopes: Vec::new(),
        })
    }

    async fn post(&self, target: &MessageTarget, body: &MessageBody) -> AdapterResult<String> {
        let mut params = Map::new();
        params.insert(
            "chat_id".into(),
            Self::chat_number(&target.platform_channel_id),
        );
        params.extend(self.content(body));
        Self::placement(&mut params, target);
        let result = self.call("sendMessage", params).await?;
        self.posted(target, result.message_id)
    }

    async fn edit(
        &self,
        target: &MessageTarget,
        message_id: &str,
        body: &MessageBody,
    ) -> AdapterResult<String> {
        let mut params = Map::new();
        params.insert(
            "chat_id".into(),
            Self::chat_number(&target.platform_channel_id),
        );
        params.insert("message_id".into(), message_number(message_id));
        params.extend(self.content(body));
        match self.call("editMessageText", params).await {
            Err(failure) if !not_modified(&failure) => Err(failure),
            _ => Ok(message_id.to_string()),
        }
    }

    async fn remove(&self, target: &MessageTarget, message_id: &str) -> AdapterResult<()> {
        let mut params = Map::new();
        params.insert(
            "chat_id".into(),
            Self::chat_number(&target.platform_channel_id),
        );
        params.insert("message_id".into(), message_number(message_id));
        self.call("deleteMessage", params).await.map(|_| ())
    }

    async fn post_private(
        &self,
        target: &MessageTarget,
        _user_id: &str,
        text: &str,
        _reply_handle: Option<&str>,
    ) -> AdapterResult<()> {
        self.post(target, &MessageBody::text(text))
            .await
            .map(|_| ())
    }

    async fn react(
        &self,
        target: &MessageTarget,
        message_id: &str,
        reaction: StatusReaction,
        on: bool,
    ) -> AdapterResult<()> {
        let mut params = Map::new();
        params.insert(
            "chat_id".into(),
            Self::chat_number(&target.platform_channel_id),
        );
        params.insert("message_id".into(), message_number(message_id));
        let list = if on {
            json!([{ "type": "emoji", "emoji": reaction_emoji(reaction) }])
        } else {
            json!([])
        };
        params.insert("reaction".into(), list);
        self.call("setMessageReaction", params).await.map(|_| ())
    }

    async fn add_emoji(
        &self,
        target: &MessageTarget,
        message_id: &str,
        emoji: &str,
    ) -> AdapterResult<()> {
        let mut params = Map::new();
        params.insert(
            "chat_id".into(),
            Self::chat_number(&target.platform_channel_id),
        );
        params.insert("message_id".into(), message_number(message_id));
        params.insert(
            "reaction".into(),
            json!([{ "type": "emoji", "emoji": emoji }]),
        );
        self.call("setMessageReaction", params).await.map(|_| ())
    }

    async fn post_answer(
        &self,
        target: &MessageTarget,
        markdown: &str,
        replace_message_id: Option<&str>,
    ) -> AdapterResult<String> {
        let chunks = telegram_chunks(markdown);
        let mut chunks = chunks.iter();
        let first = chunks.next().map_or("", String::as_str);
        let mut first_id: Option<String> = None;
        if let Some(replace) = replace_message_id
            && !has_telegram_mention(first)
            && self
                .answer_part(first, |text| async move {
                    self.edit_text(target, replace, &text).await
                })
                .await
                .is_ok()
        {
            first_id = Some(replace.to_string());
        }
        let first_id = match first_id {
            Some(id) => id,
            None => {
                let id = self
                    .answer_part(
                        first,
                        |text| async move { self.post_text(target, &text).await },
                    )
                    .await?;
                if let Some(replace) = replace_message_id {
                    let _ = self.remove(target, replace).await;
                }
                id
            }
        };
        for chunk in chunks {
            self.answer_part(
                chunk,
                |text| async move { self.post_text(target, &text).await },
            )
            .await?;
        }
        Ok(first_id)
    }

    async fn upload(
        &self,
        target: &MessageTarget,
        files: &[AnswerFile],
    ) -> AdapterResult<UploadResult> {
        let mut result = UploadResult::default();
        for file in files {
            let sent: AdapterResult<bool> = async {
                let size = tokio::fs::metadata(&file.path)
                    .await
                    .map_err(|error| AdapterError::other(error.to_string()))?
                    .len();
                if size == 0 || size > TELEGRAM_FILE_BYTES_LIMIT {
                    return Ok(false);
                }
                let mut params = Map::new();
                params.insert(
                    "chat_id".into(),
                    Self::chat_number(&target.platform_channel_id),
                );
                let name = prefix_utf16(&file.name, 255);
                params.insert(
                    "file_name".into(),
                    Value::String(if name.is_empty() { "file".into() } else { name }),
                );
                Self::placement(&mut params, target);
                let ticket = self.call("sendDocument", params).await?;
                let Some(token) = ticket.upload_token else {
                    return Err(AdapterError::other("no_upload_token"));
                };
                let message_id = self.gateway.upload(&token, Path::new(&file.path)).await?;
                self.state
                    .remember_thread(message_id, &telegram_thread_key(target));
                result
                    .first_id
                    .get_or_insert_with(|| message_id.to_string());
                Ok(true)
            }
            .await;
            if !matches!(sent, Ok(true)) {
                result.skipped.push(file.name.clone());
            }
        }
        Ok(result)
    }

    async fn history(
        &self,
        _platform_channel_id: &str,
        thread_key: &str,
        after_id: Option<&str>,
        before_id: &str,
    ) -> AdapterResult<Vec<ContextEntry>> {
        Ok(self.state.history(thread_key, after_id, before_id))
    }

    async fn recent(
        &self,
        _platform_channel_id: &str,
        thread_key: Option<&str>,
        limit: usize,
        filter: &HistoryFilter,
    ) -> AdapterResult<RecentMessages> {
        Ok(RecentMessages {
            messages: self.state.recent(thread_key, limit, filter),
            note: None,
        })
    }

    async fn download(
        &self,
        file: &InboundFile,
        destination: &Path,
        max_bytes: u64,
    ) -> AdapterResult<()> {
        let mut params = Map::new();
        params.insert("chat_id".into(), Self::chat_number(&self.chat_id));
        params.insert("file_id".into(), Value::String(file.url.clone()));
        let ticket = self.call("getFile", params).await?;
        let Some(token) = ticket.file_token else {
            return Err(AdapterError::other("no_file_token"));
        };
        if ticket.file_size.unwrap_or(0) > max_bytes {
            return Err(AdapterError::other("file_too_large"));
        }
        self.gateway.download(&token, destination, max_bytes).await
    }

    async fn author_name(&self, user_id: &str) -> AdapterResult<String> {
        Ok(self
            .state
            .name(user_id)
            .unwrap_or_else(|| user_id.to_string()))
    }

    async fn place_name(&self, platform_channel_id: &str) -> AdapterResult<String> {
        let title = self.state.title();
        Ok(if title.is_empty() {
            platform_channel_id.to_string()
        } else {
            title
        })
    }

    async fn places(&self) -> AdapterResult<MessagingPlaces> {
        let title = self.state.title();
        Ok(MessagingPlaces {
            places: vec![MessagingPlace {
                id: self.chat_id.clone(),
                name: if title.is_empty() {
                    self.chat_id.clone()
                } else {
                    title
                },
                kind: PlaceKind::Chat,
                read_only: None,
            }],
            note: None,
        })
    }

    fn mention(&self, user_id: &str) -> String {
        if !user_id.is_empty() && user_id.bytes().all(|b| b.is_ascii_digit()) {
            // `mention` of telegram-driver.ts: a plain @id (no mention markers).
            format!("@{user_id}")
        } else {
            user_id.to_string()
        }
    }
}
