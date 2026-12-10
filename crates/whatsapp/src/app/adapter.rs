//! Port of `whatsapp-adapter.ts` (with the laziness of `LazyWhatsAppAdapter` in `whatsapp-driver.ts`): posts, edits,
//! deletes, reactions, files, history and places of one WhatsApp number. The connection opens on first use.
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use async_trait::async_trait;
use codebot_messaging::js::{now_ms, prefix_utf16, utf16_len};
use codebot_messaging::types::{
    AdapterError, AdapterResult, AnswerFile, ButtonAction, ConnectionIdentity, ConnectionState, ContextEntry,
    DirectChat, HistoryFilter, InboundFile, MessageBody, MessageTarget, MessagingAdapter, MessagingPlace,
    MessagingPlaces, Platform, PlaceKind, RecentMessages, StatusReaction, UploadResult,
};
use indexmap::{IndexMap, IndexSet};

use super::archive::write_private;
use super::chats::{MenuPost, MessageKeyFacts, RecentMessage};
use super::events::{whatsapp_quote_id, whatsapp_thread_key};
use super::image_size::image_size;
use super::number::{
    masked_number, user_jid, user_part, whatsapp_direct_chat, whatsapp_identity, whatsapp_mention,
    WhatsAppCredentials, WhatsAppIdentity, WHATSAPP_DIRECT_THREAD,
};
use super::render::{whatsapp_chunks, whatsapp_text};
use super::runtime::{ConnectionHandle, WhatsAppRuntime};
use super::senders::{allows_contact, is_read_only_chat, whatsapp_number_forms};
use super::texts::{text, Text};
use crate::binary::jid::is_jid_group;
use crate::client::Client;
use crate::compose::{self, Quoted};
use crate::message::MessageKey;
use crate::session::{Outgoing, OutgoingMedia, OutgoingMediaKind, SendError};
use crate::store::{PostRecord, StoreError};

/// `WHATSAPP_FILE_BYTES_LIMIT`.
const FILE_BYTES_LIMIT: u64 = 64 * 1024 * 1024;
/// `WHATSAPP_CAPTION_LIMIT` (UTF-16 units).
const CAPTION_LIMIT: usize = 1_024;
/// `WHATSAPP_POST_STOPS`: post failures that `postFileWithText` passes on (the others fall back to text).
const POST_STOPS: [&str; 6] =
    ["place_not_allowed", "place_read_only", "no_account", "not_linked", "not_connected", "not_confirmed"];
/// `EDIT_WINDOW_MS`.
const EDIT_WINDOW_MS: i64 = 14 * 60_000;
/// `PLACE_NAME_TIMEOUT_MS`.
const PLACE_NAME_TIMEOUT: Duration = Duration::from_secs(5);
/// `ACCOUNT_CHECK_TIMEOUT_MS`.
const ACCOUNT_CHECK_TIMEOUT: Duration = Duration::from_secs(5);
/// The posts whose send time is kept (for the edit window).
const SENT_AT_LIMIT: usize = 1_000;
/// `SAVED_HISTORY_NOTE`.
pub const SAVED_HISTORY_NOTE: &str = "WhatsApp sends no older messages to CodeBot. CodeBot has only the messages that it received after the number was linked and the chat was allowed, up to 1 day old on arrival, for 90 days. In a chat with a contact, the messages that the user sent from their phone are not saved. Fewer messages here does not mean that the connection has a problem: tell the user what CodeBot can read.";

/// `REACTIONS`.
fn reaction_emoji(reaction: StatusReaction) -> &'static str {
    match reaction {
        StatusReaction::Received => "👀",
        StatusReaction::Done => "✅",
        StatusReaction::Failed => "❌",
        StatusReaction::Stopped => "🫡",
    }
}

/// `IMAGE_TYPES`.
fn image_type(extension: &str) -> Option<&'static str> {
    match extension {
        ".jpg" | ".jpeg" => Some("image/jpeg"),
        ".png" => Some("image/png"),
        ".webp" => Some("image/webp"),
        _ => None,
    }
}

/// `DOCUMENT_TYPES`.
fn document_type(extension: &str) -> Option<&'static str> {
    match extension {
        ".htm" | ".html" => Some("text/html"),
        _ => None,
    }
}

fn other(text: &str) -> AdapterError {
    AdapterError::Other(text.to_string())
}

/// A session error as the adapter error the TypeScript service reads (`cause.message`, `WhatsAppRefusedError`).
pub fn send_error(error: SendError) -> AdapterError {
    match error {
        SendError::NotConnected => other("not_connected"),
        SendError::ReadOnly => other("place_read_only"),
        SendError::NotConfirmed => other("not_confirmed"),
        SendError::Refused(code) => AdapterError::WhatsAppRefused { code },
        SendError::Other(text) => AdapterError::Other(text),
    }
}

/// What a post sends (`AnyMessageContent`).
enum Content {
    Text { text: String, mentions: Vec<String> },
    Media(OutgoingMedia),
}

/// `WhatsAppAdapter`.
pub struct WhatsAppAdapter {
    runtime: Arc<WhatsAppRuntime>,
    credentials: WhatsAppCredentials,
    opened: Mutex<Option<Arc<ConnectionHandle>>>,
    sent_at: Mutex<IndexMap<String, i64>>,
    /// `#accounts`: the numbers known to have WhatsApp, for one connection (a new connection checks again).
    accounts: Mutex<Option<(Weak<Client>, IndexSet<String>)>>,
    /// `isCurrent` of the driver options: the service still runs this connection with this adapter.
    is_current: Arc<dyn Fn() -> bool + Send + Sync>,
    /// `#adapter` of `LazyWhatsAppAdapter` is made: a first use came while the service ran the connection, so later
    /// uses open the connection (again, after a failed open) without asking `is_current`.
    made: AtomicBool,
}

/// Why the connection did not open on first use.
enum Unopened {
    /// `isCurrent` is false: the service no longer runs this connection (`not_connected`, as `#create` fails).
    NotCurrent,
    Store(StoreError),
}

impl WhatsAppAdapter {
    pub fn new(runtime: Arc<WhatsAppRuntime>, credentials: WhatsAppCredentials) -> Self {
        WhatsAppAdapter {
            runtime,
            credentials,
            opened: Mutex::new(None),
            sent_at: Mutex::new(IndexMap::new()),
            accounts: Mutex::new(None),
            is_current: Arc::new(|| true),
            made: AtomicBool::new(false),
        }
    }

    /// The adapter of a service connection: its first use fails with `not_connected` and opens nothing once
    /// `is_current` (the driver options' `isCurrent`) is false, as `LazyWhatsAppAdapter.#create`.
    pub fn current_while(mut self, is_current: Arc<dyn Fn() -> bool + Send + Sync>) -> Self {
        self.is_current = is_current;
        self
    }

    /// `#handle`: opens the connection once (`#create` of the lazy adapter first: not after the service let go of
    /// the connection).
    fn handle(&self) -> Result<Arc<ConnectionHandle>, Unopened> {
        let mut opened = self.opened.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = opened.as_ref() {
            return Ok(Arc::clone(handle));
        }
        // Under the `opened` lock: the first use asks `is_current` once.
        if !self.made.load(Ordering::Relaxed) {
            if !(self.is_current)() {
                return Err(Unopened::NotCurrent);
            }
            self.made.store(true, Ordering::Relaxed);
        }
        let handle = self
            .runtime
            .open(&self.credentials.store_id, &self.credentials.store_key, false)
            .map_err(Unopened::Store)?;
        *opened = Some(Arc::clone(&handle));
        Ok(handle)
    }

    /// The connection, for calls that need it (an open failure is the call's error).
    fn use_handle(&self) -> AdapterResult<Arc<ConnectionHandle>> {
        self.handle().map_err(|unopened| match unopened {
            Unopened::NotCurrent => other("not_connected"),
            Unopened::Store(error) => AdapterError::Other(error.to_string()),
        })
    }

    /// The connection when a call already opened it (`this.#adapter?.…` of the lazy adapter).
    fn opened(&self) -> Option<Arc<ConnectionHandle>> {
        self.opened.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn sent_at_of(&self, message_id: &str) -> Option<i64> {
        self.sent_at.lock().unwrap_or_else(|e| e.into_inner()).get(message_id).copied()
    }

    fn sent_times(&self) -> MutexGuard<'_, IndexMap<String, i64>> {
        self.sent_at.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn identity(handle: &ConnectionHandle) -> Option<WhatsAppIdentity> {
        whatsapp_identity(handle.store.creds().me.as_ref())
    }

    /// `#statusText`: the text, then the reply menu of its buttons.
    fn status_text(body: &MessageBody) -> String {
        let actions: Vec<ButtonAction> = body.buttons.iter().flatten().map(|button| button.action).collect();
        let mut parts = vec![whatsapp_text(&body.text)];
        if actions.contains(&ButtonAction::Accept) && actions.contains(&ButtonAction::Decline) {
            parts.push(text(Text::ApprovalMenu).to_string());
        }
        if actions.contains(&ButtonAction::Stop) {
            parts.push(text(Text::StopMenu).to_string());
        }
        parts.join("\n\n")
    }

    /// `#ownKey`.
    fn own_key(target: &MessageTarget, message_id: &str) -> MessageKey {
        MessageKey {
            remote_jid: target.platform_channel_id.clone(),
            id: message_id.to_string(),
            from_me: true,
            ..Default::default()
        }
    }

    /// The key of a message this connection saw (`facts` from the chat state).
    fn seen_key(target: &MessageTarget, message_id: &str, facts: Option<&MessageKeyFacts>) -> MessageKey {
        MessageKey {
            remote_jid: target.platform_channel_id.clone(),
            id: message_id.to_string(),
            from_me: facts.is_some_and(|facts| facts.from_me),
            participant: facts.and_then(|facts| facts.participant.clone()).filter(|p| !p.is_empty()),
            ..Default::default()
        }
    }

    /// `#threadKey`.
    fn thread_key(target: &MessageTarget, post_id: &str) -> String {
        if !is_jid_group(&target.platform_channel_id) {
            return WHATSAPP_DIRECT_THREAD.to_string();
        }
        match target.reply_thread_id.as_deref() {
            Some(reply) if !reply.is_empty() => whatsapp_thread_key(target),
            _ => post_id.to_string(),
        }
    }

    /// `#allowPlace`: the chat is the own chat, an allowed contact or an allowed group, and not read-only.
    async fn allow_place(&self, handle: &ConnectionHandle, chat_jid: &str) -> AdapterResult<()> {
        let identity = Self::identity(handle).ok_or_else(|| other("not_linked"))?;
        let rules = self.runtime.policy().rules(&identity.number).await;
        let allowed = if is_jid_group(chat_jid) {
            rules.groups.contains(chat_jid)
        } else {
            let user = user_part(chat_jid);
            user == identity.number || allows_contact(&rules, &user)
        };
        if !allowed {
            return Err(other("place_not_allowed"));
        }
        if is_read_only_chat(&rules, chat_jid) {
            return Err(other("place_read_only"));
        }
        Ok(())
    }

    /// `#checkPlace`: `#allowPlace`, and for a contact by number, that the number has WhatsApp.
    async fn check_place(&self, handle: &ConnectionHandle, chat_jid: &str) -> AdapterResult<()> {
        self.allow_place(handle, chat_jid).await?;
        if is_jid_group(chat_jid) {
            return Ok(());
        }
        let user = user_part(chat_jid);
        let identity = Self::identity(handle);
        let contact = identity.as_ref().is_none_or(|identity| user != identity.number)
            && chat_jid.ends_with("@s.whatsapp.net");
        if contact {
            self.check_account(handle, &user).await?;
        }
        Ok(())
    }

    /// `#checkAccount`: asks WhatsApp once per connection whether the number has an account.
    async fn check_account(&self, handle: &ConnectionHandle, number: &str) -> AdapterResult<()> {
        let Some(client) = handle.session.client() else { return Ok(()) };
        {
            let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
            let same = accounts.as_ref().is_some_and(|(known, _)| known.ptr_eq(&Arc::downgrade(&client)));
            if !same {
                *accounts = Some((Arc::downgrade(&client), IndexSet::new()));
            }
            if accounts.as_ref().is_some_and(|(_, numbers)| numbers.contains(number)) {
                return Ok(());
            }
        }
        let forms = whatsapp_number_forms(number);
        let found = tokio::time::timeout(ACCOUNT_CHECK_TIMEOUT, handle.session.registered(&forms)).await;
        let jids = match found {
            Ok(Ok(Some(jids))) => jids,
            _ => return Ok(()),
        };
        if jids.is_empty() {
            return Err(other("no_account"));
        }
        let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((known, numbers)) = accounts.as_mut()
            && known.ptr_eq(&Arc::downgrade(&client))
        {
            numbers.insert(number.to_string());
        }
        Ok(())
    }

    /// `#quoted`.
    fn quoted(handle: &ConnectionHandle, target: &MessageTarget, message_id: &str) -> Quoted {
        let facts = handle.chats.key_of(message_id);
        Quoted {
            key: Self::seen_key(target, message_id, facts.as_ref()),
            text: facts.map(|facts| facts.text).unwrap_or_default(),
        }
    }

    /// `#send`: a post of this connection (remembered as its own, with its conversation).
    async fn send(&self, handle: &ConnectionHandle, target: &MessageTarget, content: Content) -> AdapterResult<String> {
        self.allow_place(handle, &target.platform_channel_id).await?;
        let quoted = whatsapp_quote_id(target).map(|quote_id| Self::quoted(handle, target, &quote_id));
        let mut outgoing = match content {
            Content::Text { text, mentions } => Outgoing::new(compose::text(&text, &mentions)),
            Content::Media(media) => Outgoing { media: Some(media), ..Default::default() },
        };
        outgoing.quoted = quoted;
        let sent = handle.session.send(&target.platform_channel_id, outgoing).await.map_err(send_error)?;
        let id = sent.id;
        {
            let mut sent_at = self.sent_times();
            sent_at.insert(id.clone(), now_ms());
            if sent_at.len() > SENT_AT_LIMIT {
                sent_at.shift_remove_index(0);
            }
        }
        let post = PostRecord {
            chat_jid: target.platform_channel_id.clone(),
            thread_key: Self::thread_key(target, &id),
        };
        if let Err(error) = handle.store.put_post(&id, &post) {
            tracing::warn!("WhatsApp: a post could not be saved: {error}");
        }
        handle
            .chats
            .remember_key(&id, MessageKeyFacts { from_me: true, participant: None, text: String::new() });
        Ok(id)
    }

    /// Sends a protocol message (edit, delete, reaction) without the place checks, as the TypeScript does.
    async fn send_plain(&self, handle: &ConnectionHandle, chat_jid: &str, message: crate::proto::Message) -> AdapterResult<()> {
        handle
            .session
            .send(chat_jid, Outgoing::new(message))
            .await
            .map(|_| ())
            .map_err(send_error)
    }

    /// `#fileContent`: an image (with its size when known) or a document; `None` for an empty or too large file.
    async fn file_content(file: &AnswerFile) -> AdapterResult<Option<OutgoingMedia>> {
        let size = tokio::fs::metadata(&file.path)
            .await
            .map_err(|error| AdapterError::Other(error.to_string()))?
            .len();
        if size == 0 || size > FILE_BYTES_LIMIT {
            return Ok(None);
        }
        let extension = extname(&file.name).to_lowercase();
        let path = std::path::PathBuf::from(&file.path);
        if let Some(mimetype) = image_type(&extension) {
            let probe = path.clone();
            let size = tokio::task::spawn_blocking(move || image_size(&probe).ok().flatten())
                .await
                .ok()
                .flatten();
            return Ok(Some(OutgoingMedia {
                path,
                kind: OutgoingMediaKind::Image { size },
                mimetype: mimetype.to_string(),
                caption: None,
                mentions: Vec::new(),
            }));
        }
        let file_name = prefix_utf16(&file.name, 255);
        Ok(Some(OutgoingMedia {
            path,
            kind: OutgoingMediaKind::Document {
                file_name: if file_name.is_empty() { "file".to_string() } else { file_name },
            },
            mimetype: document_type(&extension).map(str::to_string).unwrap_or_else(|| file.mime_type.clone()),
            caption: None,
            mentions: Vec::new(),
        }))
    }

    /// `rememberPost` on an opened connection.
    fn remember_post_on(handle: &ConnectionHandle, target: &MessageTarget, post_id: &str, text: &str) {
        handle.chats.remember_message(RecentMessage {
            id: post_id.to_string(),
            chat_jid: target.platform_channel_id.clone(),
            thread_key: Self::thread_key(target, post_id),
            author_id: Self::identity(handle).map(|identity| identity.number).unwrap_or_default(),
            author_name: "CodeBot".to_string(),
            text: text.to_string(),
            sent_at: codebot_messaging::js::now_iso(),
            files: None,
        });
    }

    /// `placeId` on an opened connection, with the given rules.
    pub fn place_id_with(handle: &ConnectionHandle, rules: &super::senders::SenderRules, place_id: &str) -> Option<String> {
        let mut parts = place_id.split('@');
        let user = parts.next().unwrap_or("");
        if let Some(domain) = parts.next()
            && domain != "s.whatsapp.net"
        {
            return None;
        }
        let number = parse_phone_number(user.split(':').next().unwrap_or(""))?;
        let identity = Self::identity(handle)?;
        whatsapp_number_forms(&number)
            .into_iter()
            .find(|form| *form == identity.number || rules.contacts.contains_key(form))
            .map(|form| user_jid(&form))
    }
}

#[async_trait]
impl MessagingAdapter for WhatsAppAdapter {
    fn platform(&self) -> Platform {
        Platform::Whatsapp
    }

    fn searches_history(&self) -> bool {
        true
    }

    async fn identify(&self) -> AdapterResult<ConnectionIdentity> {
        let handle = match self.handle() {
            Ok(handle) => handle,
            Err(Unopened::NotCurrent) => return Err(other("not_connected")),
            Err(Unopened::Store(StoreError::Unreadable)) => {
                return Err(AdapterError::Connection(ConnectionState::InvalidToken))
            }
            Err(Unopened::Store(error)) => return Err(AdapterError::Other(error.to_string())),
        };
        let creds = handle.store.creds();
        let identity = whatsapp_identity(creds.me.as_ref())
            .ok_or(AdapterError::Connection(ConnectionState::InvalidToken))?;
        let name = creds
            .me
            .as_ref()
            .and_then(|me| me.name.as_deref())
            .map(codebot_messaging::js::js_trim)
            .filter(|name| !name.is_empty());
        let masked = masked_number(&identity.number);
        Ok(ConnectionIdentity {
            workspace_id: identity.number.clone(),
            workspace_name: match name {
                Some(name) => format!("{name} ({masked})"),
                None => masked,
            },
            bot_user_id: identity.number,
            app_id: "whatsapp".to_string(),
            missing_scopes: Vec::new(),
        })
    }

    async fn post(&self, target: &MessageTarget, body: &MessageBody) -> AdapterResult<String> {
        let handle = self.use_handle()?;
        self.check_place(&handle, &target.platform_channel_id).await?;
        let content = Content::Text { text: Self::status_text(body), mentions: mentions(&body.text) };
        let sent = self.send(&handle, target, content).await?;
        if let Some(buttons) = body.buttons.as_ref().filter(|buttons| !buttons.is_empty()) {
            handle.chats.remember_menu(
                &sent,
                MenuPost {
                    chat_jid: target.platform_channel_id.clone(),
                    thread_key: whatsapp_thread_key(target),
                    buttons: buttons.clone(),
                },
            );
        }
        Ok(sent)
    }

    async fn edit(&self, target: &MessageTarget, message_id: &str, body: &MessageBody) -> AdapterResult<String> {
        let handle = self.use_handle()?;
        if body.buttons.as_ref().is_none_or(|buttons| buttons.is_empty()) {
            handle.chats.forget_menu(message_id);
        }
        let fresh = self.sent_at_of(message_id).is_some_and(|at| now_ms() - at <= EDIT_WINDOW_MS);
        if !fresh {
            return self.post(target, body).await;
        }
        let message = compose::edit(&Self::own_key(target, message_id), &Self::status_text(body), now_ms());
        self.send_plain(&handle, &target.platform_channel_id, message).await?;
        Ok(message_id.to_string())
    }

    async fn remove(&self, target: &MessageTarget, message_id: &str) -> AdapterResult<()> {
        let handle = self.use_handle()?;
        let message = compose::delete(&Self::own_key(target, message_id));
        self.send_plain(&handle, &target.platform_channel_id, message).await?;
        handle.chats.forget_menu(message_id);
        self.sent_times().shift_remove(message_id);
        Ok(())
    }

    fn can_remove(&self) -> bool {
        true
    }

    async fn post_private(&self, target: &MessageTarget, _user_id: &str, text: &str, _reply_handle: Option<&str>) -> AdapterResult<()> {
        self.post(target, &MessageBody { text: text.to_string(), ..Default::default() }).await.map(|_| ())
    }

    async fn react(&self, target: &MessageTarget, message_id: &str, reaction: StatusReaction, on: bool) -> AdapterResult<()> {
        let handle = self.use_handle()?;
        let facts = handle.chats.key_of(message_id);
        let key = Self::seen_key(target, message_id, facts.as_ref());
        let emoji = if on { reaction_emoji(reaction) } else { "" };
        self.send_plain(&handle, &target.platform_channel_id, compose::react(&key, emoji, now_ms())).await
    }

    async fn post_answer(&self, target: &MessageTarget, markdown: &str, replace_message_id: Option<&str>) -> AdapterResult<String> {
        let handle = self.use_handle()?;
        self.check_place(&handle, &target.platform_channel_id).await?;
        let mut chunks = whatsapp_chunks(markdown).into_iter();
        let first = chunks.next().unwrap_or_default();
        let rest: Vec<String> = chunks.collect();
        let first_mentions = mentions(&first);
        let replace = replace_message_id.filter(|id| !id.is_empty());
        let mut first_id = None;
        if let Some(replace) = replace
            && first_mentions.is_empty()
            && self.sent_at_of(replace).is_some_and(|at| now_ms() - at <= EDIT_WINDOW_MS)
        {
            let message = compose::edit(&Self::own_key(target, replace), &first, now_ms());
            if self.send_plain(&handle, &target.platform_channel_id, message).await.is_ok() {
                first_id = Some(replace.to_string());
            }
        }
        let first_id = match first_id {
            Some(id) => id,
            None => {
                let id = self.send(&handle, target, Content::Text { text: first, mentions: first_mentions }).await?;
                if let Some(replace) = replace {
                    let _ = self.remove(target, replace).await;
                }
                id
            }
        };
        for chunk in rest {
            let chunk_mentions = mentions(&chunk);
            if let Err(error) = self.send(&handle, target, Content::Text { text: chunk, mentions: chunk_mentions }).await {
                return Err(if replace.is_some() { AdapterError::WhatsAppPartlySent(Box::new(error)) } else { error });
            }
        }
        Ok(first_id)
    }

    fn remember_post(&self, target: &MessageTarget, post_id: &str, text: &str) {
        if let Some(handle) = self.opened() {
            Self::remember_post_on(&handle, target, post_id, text);
        }
    }

    async fn upload(&self, target: &MessageTarget, files: &[AnswerFile]) -> AdapterResult<UploadResult> {
        let handle = self.use_handle()?;
        self.check_place(&handle, &target.platform_channel_id).await?;
        let mut result = UploadResult::default();
        for file in files {
            let sent = match Self::file_content(file).await {
                Ok(Some(media)) => self.send(&handle, target, Content::Media(media)).await.map(Some),
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
            match sent {
                Ok(Some(id)) => {
                    if !id.is_empty() && result.first_id.is_none() {
                        result.first_id = Some(id);
                    }
                }
                _ => result.skipped.push(file.name.clone()),
            }
        }
        Ok(result)
    }

    async fn post_file_with_text(&self, target: &MessageTarget, markdown: &str, file: &AnswerFile) -> AdapterResult<Option<String>> {
        let chunks = whatsapp_chunks(markdown);
        let caption = if chunks.len() == 1 { chunks[0].clone() } else { String::new() };
        if caption.is_empty() || utf16_len(&caption) > CAPTION_LIMIT {
            return Ok(None);
        }
        let Ok(Some(mut media)) = Self::file_content(file).await else { return Ok(None) };
        let handle = self.use_handle()?;
        self.check_place(&handle, &target.platform_channel_id).await?;
        media.mentions = mentions(&caption);
        media.caption = Some(caption);
        match self.send(&handle, target, Content::Media(media)).await {
            Ok(id) => Ok(Some(id)),
            Err(error) => {
                let stops = match &error {
                    AdapterError::WhatsAppRefused { .. } => true,
                    AdapterError::Other(text) => POST_STOPS.contains(&text.as_str()),
                    _ => false,
                };
                if stops { Err(error) } else { Ok(None) }
            }
        }
    }

    async fn history(&self, platform_channel_id: &str, thread_key: &str, after_id: Option<&str>, before_id: &str) -> AdapterResult<Vec<ContextEntry>> {
        let handle = self.use_handle()?;
        Ok(handle.chats.history(platform_channel_id, thread_key, after_id, before_id))
    }

    async fn recent(&self, platform_channel_id: &str, thread_key: Option<&str>, limit: usize, filter: &HistoryFilter) -> AdapterResult<RecentMessages> {
        let handle = self.use_handle()?;
        let messages = handle.chats.recent(platform_channel_id, thread_key, limit, filter);
        let note = (messages.len() < limit).then(|| SAVED_HISTORY_NOTE.to_string());
        Ok(RecentMessages { messages, note })
    }

    async fn download(&self, file: &InboundFile, destination: &Path, max_bytes: u64) -> AdapterResult<()> {
        if file.size > max_bytes {
            return Err(other("file_too_large"));
        }
        let handle = self.use_handle()?;
        if let Some(saved) = handle.chats.saved_file(file).await
            && copy_saved(&saved, destination, max_bytes).await
        {
            return Ok(());
        }
        let message = handle.chats.media(&file.url).ok_or_else(|| other("file_unavailable"))?;
        let bytes = handle.session.download_media(&message, max_bytes).await.map_err(AdapterError::Other)?;
        let destination = destination.to_path_buf();
        tokio::task::spawn_blocking(move || write_private(&destination, &bytes))
            .await
            .map_err(|error| AdapterError::Other(error.to_string()))?
            .map_err(|error| AdapterError::Other(error.to_string()))
    }

    async fn author_name(&self, user_id: &str) -> AdapterResult<String> {
        let handle = self.use_handle()?;
        Ok(handle.chats.name(user_id).unwrap_or_else(|| masked_number(user_id)))
    }

    async fn place_name(&self, platform_channel_id: &str) -> AdapterResult<String> {
        let handle = self.use_handle()?;
        Ok(place_name(&handle, platform_channel_id).await)
    }

    async fn places(&self) -> AdapterResult<MessagingPlaces> {
        let handle = self.use_handle()?;
        let Some(identity) = Self::identity(&handle) else {
            return Ok(MessagingPlaces { places: Vec::new(), note: None });
        };
        let rules = self.runtime.policy().rules(&identity.number).await;
        let mut places = vec![MessagingPlace {
            id: user_jid(&identity.number),
            name: text(Text::OwnChat).to_string(),
            kind: PlaceKind::Chat,
            read_only: None,
        }];
        for (contact, saved_name) in &rules.contacts {
            let name = if saved_name.is_empty() {
                handle.chats.name(contact).unwrap_or_else(|| masked_number(contact))
            } else {
                saved_name.clone()
            };
            places.push(MessagingPlace {
                id: user_jid(contact),
                name,
                kind: PlaceKind::Chat,
                read_only: rules.read_only.contains(contact).then_some(true),
            });
        }
        for group in &rules.groups {
            places.push(MessagingPlace {
                id: group.clone(),
                name: place_name(&handle, group).await,
                kind: PlaceKind::Channel,
                read_only: rules.read_only.contains(group).then_some(true),
            });
        }
        Ok(MessagingPlaces { places, note: None })
    }

    fn mention(&self, user_id: &str) -> String {
        whatsapp_mention(user_id)
    }

    fn place_id(&self, place_id: &str) -> Option<String> {
        let handle = self.opened()?;
        let identity = Self::identity(&handle)?;
        let rules = self.runtime.policy().known_rules(&identity.number);
        Self::place_id_with(&handle, &rules, place_id)
    }

    fn direct_chat(&self, target: &MessageTarget) -> Option<DirectChat> {
        whatsapp_direct_chat(&target.platform_channel_id)
            .map(|chat| DirectChat { user_id: chat.user_id, thread_key: chat.thread_key })
    }
}

/// `placeName`: a contact's name or masked number; a group's subject (asked from WhatsApp once, 5 s at most).
pub async fn place_name(handle: &ConnectionHandle, platform_channel_id: &str) -> String {
    if !is_jid_group(platform_channel_id) {
        let user = user_part(platform_channel_id);
        if user.is_empty() {
            return String::new();
        }
        return handle.chats.name(&user).unwrap_or_else(|| masked_number(&user));
    }
    if let Some(known) = handle.chats.group_name(platform_channel_id).filter(|name| !name.is_empty()) {
        return known;
    }
    let metadata = tokio::time::timeout(PLACE_NAME_TIMEOUT, handle.session.group_metadata(platform_channel_id))
        .await
        .ok()
        .and_then(Result::ok);
    handle
        .chats
        .remember_group(platform_channel_id, metadata.as_ref().map(|metadata| metadata.subject.as_str()));
    handle.chats.group_name(platform_channel_id).unwrap_or_else(|| "WhatsApp group".to_string())
}

/// `copySaved`: copies an archived file when it fits (`chmod 600`).
async fn copy_saved(path: &str, destination: &Path, max_bytes: u64) -> bool {
    let (path, destination) = (std::path::PathBuf::from(path), destination.to_path_buf());
    tokio::task::spawn_blocking(move || -> std::io::Result<bool> {
        if std::fs::metadata(&path)?.len() > max_bytes {
            return Ok(false);
        }
        std::fs::copy(&path, &destination)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&destination, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(true)
    })
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or(false)
}

/// `parseWhatsAppPhoneNumber`: digits after taking out white space, `(`, `)`, `+` and `-`; 5 to 20 of them.
pub fn parse_phone_number(value: &str) -> Option<String> {
    let digits: String = value
        .chars()
        .filter(|c| !(codebot_messaging::js::is_js_space(*c) || matches!(c, '(' | ')' | '+' | '-')))
        .collect();
    ((5..=20).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

/// Node's `path.extname` (POSIX rules).
pub fn extname(path: &str) -> &str {
    let bytes = path.as_bytes();
    let mut start_dot: Option<usize> = None;
    let mut start_part = 0usize;
    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    // 0: no character before the dot yet; 1: only dots; -1: something else.
    let mut pre_dot_state = 0i8;
    for index in (0..bytes.len()).rev() {
        let code = bytes[index];
        if code == b'/' {
            if !matched_slash {
                start_part = index + 1;
                break;
            }
            continue;
        }
        if end.is_none() {
            matched_slash = false;
            end = Some(index + 1);
        }
        if code == b'.' {
            if start_dot.is_none() {
                start_dot = Some(index);
            } else if pre_dot_state != 1 {
                pre_dot_state = 1;
            }
        } else if start_dot.is_some() {
            pre_dot_state = -1;
        }
    }
    match (start_dot, end) {
        (Some(dot), Some(end))
            if pre_dot_state != 0 && !(pre_dot_state == 1 && dot + 1 == end && dot == start_part + 1) =>
        {
            &path[dot..end]
        }
        _ => "",
    }
}

/// `#mentions`: the `@number` mentions of a text, outside code (as JIDs, each once).
pub fn mentions(text: &str) -> Vec<String> {
    let prose: Vec<char> = strip_code(text).chars().collect();
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut found: IndexSet<String> = IndexSet::new();
    let mut index = 0;
    while index < prose.len() {
        if prose[index] != '@' || (index > 0 && (is_word(prose[index - 1]) || prose[index - 1] == '@')) {
            index += 1;
            continue;
        }
        let start = index + 1;
        let mut end = start;
        while end < prose.len() && prose[end].is_ascii_digit() {
            end += 1;
        }
        let run = end - start;
        let bounded = end == prose.len() || !is_word(prose[end]);
        if (5..=20).contains(&run) && bounded {
            found.insert(user_jid(&prose[start..end].iter().collect::<String>()));
            index = end;
        } else {
            index += 1;
        }
    }
    found.into_iter().collect()
}

/// `text.replace(/```[\s\S]*?(?:```|$)|`[^`\n]+`/gu, "")`.
fn strip_code(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let fence_at = |at: usize| chars.get(at..at + 3).is_some_and(|run| run == ['`', '`', '`']);
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        if fence_at(index) {
            let mut close = index + 3;
            while close < chars.len() && !fence_at(close) {
                close += 1;
            }
            index = if close < chars.len() { close + 3 } else { chars.len() };
            continue;
        }
        if chars[index] == '`' {
            let mut close = index + 1;
            while close < chars.len() && chars[close] != '`' && chars[close] != '\n' {
                close += 1;
            }
            if close < chars.len() && chars[close] == '`' && close > index + 1 {
                index = close + 1;
                continue;
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_outside_code() {
        assert_eq!(mentions("hi @123456 and @123456"), ["123456@s.whatsapp.net"]);
        assert_eq!(mentions("`@123456` ```\n@234567\n``` @345678"), ["345678@s.whatsapp.net"]);
        assert!(mentions("a@123456 @@123456 @1234 @123456789012345678901 @12345a @12345_").is_empty());
        // `\w` and `\b` of the TypeScript regex are ASCII: `é` is no word character (outputs recorded with Node).
        assert_eq!(
            mentions("(@12345).é@12346 x@ @12347é"),
            ["12345@s.whatsapp.net", "12346@s.whatsapp.net", "12347@s.whatsapp.net"]
        );
        assert!(mentions("```@123456").is_empty(), "an open fence runs to the end");
        assert_eq!(mentions("``@123456"), ["123456@s.whatsapp.net"], "two backticks are no code span");
    }

    #[test]
    fn extnames_like_node() {
        assert_eq!(extname("photo.JPG"), ".JPG");
        assert_eq!(extname("archive.tar.gz"), ".gz");
        assert_eq!(extname(".bashrc"), "");
        assert_eq!(extname("file."), ".");
        assert_eq!(extname(".."), "");
        assert_eq!(extname("a/b.png"), ".png");
        assert_eq!(extname("noext"), "");
        assert_eq!(extname("dir.d/file"), "");
    }

    #[test]
    fn phone_numbers_and_status_texts() {
        assert_eq!(parse_phone_number("+1 (555) 123-4567").as_deref(), Some("15551234567"));
        assert_eq!(parse_phone_number("1234"), None);
        assert_eq!(parse_phone_number("12a45678"), None);
        let body = MessageBody {
            text: "**Run** it?".into(),
            buttons: Some(vec![
                codebot_messaging::types::MessageButton { action: ButtonAction::Accept, label: "a".into(), token: "t1".into(), style: None },
                codebot_messaging::types::MessageButton { action: ButtonAction::Decline, label: "d".into(), token: "t2".into(), style: None },
                codebot_messaging::types::MessageButton { action: ButtonAction::Stop, label: "s".into(), token: "t3".into(), style: None },
            ]),
            ..Default::default()
        };
        assert_eq!(
            WhatsAppAdapter::status_text(&body),
            format!("*Run* it?\n\n{}\n\n{}", text(Text::ApprovalMenu), text(Text::StopMenu))
        );
    }
}
