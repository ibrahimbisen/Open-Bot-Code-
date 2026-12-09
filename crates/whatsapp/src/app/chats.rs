//! Port of `whatsapp-chats.ts` (`WhatsAppChatState`): what one connection remembers about its chats: contact and
//! group names, the recent messages (or the archive in `codebot.db` when one is attached), the keys and media of
//! messages, and the approval menus it posted. Shared by the transport and the adapter of a connection.
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use codebot_messaging::history::matches_history_filter;
use codebot_messaging::js::{js_trim, prefix_utf16};
use codebot_messaging::types::{ContextEntry, HistoryFilter, InboundFile, MessageButton};
use indexmap::IndexMap;

use super::archive::WhatsAppArchive;
use crate::message::WaMessage;

/// `RECENT_MESSAGES`.
const RECENT_MESSAGES: usize = 200;
/// `MENU_ENTRIES`.
const MENU_ENTRIES: usize = 200;
/// `MESSAGE_ENTRIES`.
const MESSAGE_ENTRIES: usize = 500;
/// The name limit of `rememberName` and `rememberGroup` (UTF-16 units).
const NAME_LIMIT: usize = 256;

/// `RecentMessage`: a context entry with its chat, conversation and author.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentMessage {
    pub id: String,
    pub chat_jid: String,
    pub thread_key: String,
    pub author_id: String,
    pub author_name: String,
    pub text: String,
    pub sent_at: String,
    pub files: Option<Vec<InboundFile>>,
}

impl RecentMessage {
    /// `contextEntry`.
    pub fn context_entry(&self) -> ContextEntry {
        ContextEntry {
            id: self.id.clone(),
            author_name: self.author_name.clone(),
            text: self.text.clone(),
            sent_at: self.sent_at.clone(),
            files: self.files.clone(),
        }
    }
}

/// `MessageKeyFacts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageKeyFacts {
    pub from_me: bool,
    pub participant: Option<String>,
    pub text: String,
}

/// `MenuPost`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuPost {
    pub chat_jid: String,
    pub thread_key: String,
    pub buttons: Vec<MessageButton>,
}

#[derive(Default)]
struct Inner {
    names: HashMap<String, String>,
    groups: HashMap<String, String>,
    recent: VecDeque<RecentMessage>,
    menus: IndexMap<String, MenuPost>,
    keys: IndexMap<String, MessageKeyFacts>,
    media: IndexMap<String, WaMessage>,
    archive: Option<Arc<WhatsAppArchive>>,
}

/// `WhatsAppChatState`.
#[derive(Default)]
pub struct WhatsAppChats {
    inner: Mutex<Inner>,
}

/// `remember`: the key moves to the end; the oldest entry goes past `MESSAGE_ENTRIES`.
fn remember<V>(map: &mut IndexMap<String, V>, key: &str, value: V) {
    map.shift_remove(key);
    map.insert(key.to_string(), value);
    if map.len() > MESSAGE_ENTRIES {
        map.shift_remove_index(0);
    }
}

/// `name?.trim()` limited to 256 UTF-16 units; `None` when empty.
fn trimmed_name(name: Option<&str>) -> Option<String> {
    let trimmed = js_trim(name?);
    (!trimmed.is_empty()).then(|| prefix_utf16(trimmed, NAME_LIMIT))
}

impl WhatsAppChats {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `attach`: a new archive replaces (and closes) the one of another connection. False when the archive of this
    /// connection is attached already (the new one is not used).
    pub fn attach(&self, archive: Arc<WhatsAppArchive>) -> bool {
        let old = {
            let mut inner = self.lock();
            if inner
                .archive
                .as_ref()
                .is_some_and(|current| current.connection_id == archive.connection_id)
            {
                return false;
            }
            inner.archive.replace(archive)
        };
        if let Some(old) = old {
            old.close();
        }
        true
    }

    /// `detach`.
    pub fn detach(&self) {
        let old = self.lock().archive.take();
        if let Some(old) = old {
            old.close();
        }
    }

    /// The archive, when one is attached.
    pub fn archive(&self) -> Option<Arc<WhatsAppArchive>> {
        self.lock().archive.clone()
    }

    pub fn name(&self, user_id: &str) -> Option<String> {
        self.lock().names.get(user_id).cloned()
    }

    pub fn remember_name(&self, user_id: &str, name: Option<&str>) {
        if let Some(name) = trimmed_name(name) {
            self.lock().names.insert(user_id.to_string(), name);
        }
    }

    pub fn group_name(&self, chat_jid: &str) -> Option<String> {
        self.lock().groups.get(chat_jid).cloned()
    }

    pub fn remember_group(&self, chat_jid: &str, subject: Option<&str>) {
        if let Some(subject) = trimmed_name(subject) {
            self.lock().groups.insert(chat_jid.to_string(), subject);
        }
    }

    /// `rememberMessage`: saves to the archive (with the media of its first file), and keeps it in the recent list
    /// once.
    pub fn remember_message(&self, message: RecentMessage) {
        let (archive, media) = {
            let inner = self.lock();
            let media = message
                .files
                .as_ref()
                .and_then(|files| files.first())
                .and_then(|file| inner.media.get(&file.id).cloned());
            (inner.archive.clone(), media)
        };
        if let Some(archive) = archive {
            archive.save(
                &message.chat_jid,
                &message.thread_key,
                &message.author_id,
                &message.context_entry(),
                media,
            );
        }
        let mut inner = self.lock();
        if inner
            .recent
            .iter()
            .any(|entry| entry.id == message.id && entry.chat_jid == message.chat_jid)
        {
            return;
        }
        inner.recent.push_back(message);
        if inner.recent.len() > RECENT_MESSAGES {
            inner.recent.pop_front();
        }
    }

    /// `history`.
    pub fn history(&self, chat_jid: &str, thread_key: &str, after_id: Option<&str>, before_id: &str) -> Vec<ContextEntry> {
        let (archive, conversation) = {
            let inner = self.lock();
            let conversation: Vec<RecentMessage> = match inner.archive {
                Some(_) => Vec::new(),
                None => inner
                    .recent
                    .iter()
                    .filter(|entry| entry.chat_jid == chat_jid && entry.thread_key == thread_key)
                    .cloned()
                    .collect(),
            };
            (inner.archive.clone(), conversation)
        };
        if let Some(archive) = archive {
            return archive.between(chat_jid, thread_key, after_id, before_id);
        }
        let end = conversation.iter().position(|entry| entry.id == before_id);
        let start = match after_id {
            None => 0,
            Some(after) => conversation.iter().position(|entry| entry.id == after).map_or(0, |at| at + 1),
        };
        let end = end.unwrap_or(conversation.len());
        if start >= end {
            return Vec::new();
        }
        conversation[start..end].iter().map(RecentMessage::context_entry).collect()
    }

    /// `recent`. As `slice(-limit)` in JavaScript, a limit of 0 keeps every entry.
    pub fn recent(&self, chat_jid: &str, thread_key: Option<&str>, limit: usize, filter: &HistoryFilter) -> Vec<ContextEntry> {
        let (archive, matching) = {
            let inner = self.lock();
            let matching: Vec<ContextEntry> = match inner.archive {
                Some(_) => Vec::new(),
                None => inner
                    .recent
                    .iter()
                    .filter(|entry| entry.chat_jid == chat_jid && thread_key.is_none_or(|key| entry.thread_key == key))
                    .map(RecentMessage::context_entry)
                    .filter(|entry| matches_history_filter(entry, filter))
                    .collect(),
            };
            (inner.archive.clone(), matching)
        };
        if let Some(archive) = archive {
            return archive.recent(chat_jid, thread_key, limit, filter);
        }
        let skip = if limit == 0 { 0 } else { matching.len().saturating_sub(limit) };
        matching.into_iter().skip(skip).collect()
    }

    pub fn remember_key(&self, message_id: &str, facts: MessageKeyFacts) {
        remember(&mut self.lock().keys, message_id, facts);
    }

    pub fn key_of(&self, message_id: &str) -> Option<MessageKeyFacts> {
        self.lock().keys.get(message_id).cloned()
    }

    pub fn remember_media(&self, file_id: &str, message: WaMessage) {
        remember(&mut self.lock().media, file_id, message);
    }

    pub fn media(&self, file_id: &str) -> Option<WaMessage> {
        self.lock().media.get(file_id).cloned()
    }

    /// `savedFile`: the path of the archived copy of a file (waits for its download when it is queued).
    pub async fn saved_file(&self, file: &InboundFile) -> Option<String> {
        let archive = self.lock().archive.clone()?;
        archive.saved_file(file).await
    }

    pub fn forget_message(&self, chat_jid: &str, message_id: &str, author_id: &str) {
        let archive = {
            let mut inner = self.lock();
            if let Some(index) = inner
                .recent
                .iter()
                .position(|entry| is_message(entry, chat_jid, message_id, author_id))
            {
                inner.recent.remove(index);
            }
            inner.archive.clone()
        };
        if let Some(archive) = archive {
            archive.forget(chat_jid, message_id, author_id);
        }
    }

    pub fn edit_message(&self, chat_jid: &str, message_id: &str, author_id: &str, text: &str) {
        let archive = {
            let mut inner = self.lock();
            if let Some(entry) = inner
                .recent
                .iter_mut()
                .find(|entry| is_message(entry, chat_jid, message_id, author_id))
            {
                entry.text = text.to_string();
            }
            inner.archive.clone()
        };
        if let Some(archive) = archive {
            archive.edit(chat_jid, message_id, author_id, text);
        }
    }

    pub fn remember_menu(&self, message_id: &str, menu: MenuPost) {
        let mut inner = self.lock();
        inner.menus.shift_remove(message_id);
        inner.menus.insert(message_id.to_string(), menu);
        if inner.menus.len() > MENU_ENTRIES {
            inner.menus.shift_remove_index(0);
        }
    }

    pub fn menu(&self, message_id: &str) -> Option<MenuPost> {
        self.lock().menus.get(message_id).cloned()
    }

    /// `latestMenu`: the newest menu of a conversation, with its message id.
    pub fn latest_menu(&self, chat_jid: &str, thread_key: &str) -> Option<(String, MenuPost)> {
        self.lock()
            .menus
            .iter()
            .rev()
            .find(|(_, menu)| menu.chat_jid == chat_jid && menu.thread_key == thread_key)
            .map(|(id, menu)| (id.clone(), menu.clone()))
    }

    pub fn forget_menu(&self, message_id: &str) {
        self.lock().menus.shift_remove(message_id);
    }

    /// The recent messages, oldest first (tests and the recorded fixtures compare them).
    pub fn recent_snapshot(&self) -> Vec<RecentMessage> {
        self.lock().recent.iter().cloned().collect()
    }

    /// The remembered message keys, oldest first (tests).
    pub fn keys_snapshot(&self) -> Vec<(String, MessageKeyFacts)> {
        self.lock().keys.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// The ids of the remembered media, oldest first (tests).
    pub fn media_ids(&self) -> Vec<String> {
        self.lock().media.keys().cloned().collect()
    }
}

fn is_message(entry: &RecentMessage, chat_jid: &str, message_id: &str, author_id: &str) -> bool {
    entry.id == message_id && entry.chat_jid == chat_jid && entry.author_id == author_id
}

#[cfg(test)]
mod tests {
    use super::*;
    use codebot_messaging::types::ButtonAction;

    fn message(id: &str, chat: &str, thread: &str, text: &str) -> RecentMessage {
        RecentMessage {
            id: id.into(),
            chat_jid: chat.into(),
            thread_key: thread.into(),
            author_id: "1".into(),
            author_name: "A".into(),
            text: text.into(),
            sent_at: "2024-01-01T00:00:00.000Z".into(),
            files: None,
        }
    }

    #[test]
    fn history_and_recent_without_an_archive() {
        let chats = WhatsAppChats::new();
        for (id, text) in [("a", "one"), ("b", "two"), ("c", "three"), ("d", "four")] {
            chats.remember_message(message(id, "g@g.us", "t", text));
        }
        chats.remember_message(message("x", "g@g.us", "other", "elsewhere"));
        chats.remember_message(message("a", "g@g.us", "t", "again"));
        let ids = |entries: Vec<ContextEntry>| entries.into_iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(ids(chats.history("g@g.us", "t", None, "c")), ["a", "b"]);
        assert_eq!(ids(chats.history("g@g.us", "t", Some("a"), "d")), ["b", "c"]);
        assert_eq!(ids(chats.history("g@g.us", "t", Some("zz"), "c")), ["a", "b"], "an unknown after id starts at 0");
        assert_eq!(ids(chats.history("g@g.us", "t", Some("b"), "zz")), ["c", "d"], "an unknown before id ends at the end");
        assert_eq!(ids(chats.history("g@g.us", "t", Some("d"), "b")), Vec::<String>::new());
        let all = HistoryFilter::default();
        assert_eq!(ids(chats.recent("g@g.us", Some("t"), 2, &all)), ["c", "d"]);
        assert_eq!(ids(chats.recent("g@g.us", None, 2, &all)), ["d", "x"]);
        assert_eq!(ids(chats.recent("g@g.us", None, 0, &all)).len(), 5, "slice(-0) keeps all");
        chats.edit_message("g@g.us", "b", "1", "edited");
        assert_eq!(chats.recent("g@g.us", Some("t"), 3, &all)[0].text, "edited");
        chats.forget_message("g@g.us", "b", "2");
        assert_eq!(chats.recent_snapshot().len(), 5, "another author's message is kept");
        chats.forget_message("g@g.us", "b", "1");
        assert_eq!(chats.recent_snapshot().len(), 4);
    }

    #[test]
    fn names_menus_and_keys() {
        let chats = WhatsAppChats::new();
        chats.remember_name("1", Some("  Ann  "));
        chats.remember_name("1", Some("   "));
        chats.remember_name("1", None);
        assert_eq!(chats.name("1").as_deref(), Some("Ann"));
        chats.remember_group("g@g.us", Some(&"x".repeat(300)));
        assert_eq!(chats.group_name("g@g.us").unwrap().len(), 256);
        let menu = |chat: &str| MenuPost {
            chat_jid: chat.into(),
            thread_key: "dm".into(),
            buttons: vec![MessageButton {
                action: ButtonAction::Accept,
                label: "Approve".into(),
                token: "t".into(),
                style: None,
            }],
        };
        chats.remember_menu("m1", menu("a"));
        chats.remember_menu("m2", menu("a"));
        chats.remember_menu("m3", menu("b"));
        assert_eq!(chats.latest_menu("a", "dm").unwrap().0, "m2");
        chats.remember_menu("m1", menu("a"));
        assert_eq!(chats.latest_menu("a", "dm").unwrap().0, "m1", "remembering again moves it to the end");
        chats.forget_menu("m1");
        assert_eq!(chats.latest_menu("a", "dm").unwrap().0, "m2");
        for index in 0..=MESSAGE_ENTRIES {
            chats.remember_key(&index.to_string(), MessageKeyFacts { from_me: false, participant: None, text: String::new() });
        }
        assert!(chats.key_of("0").is_none(), "the oldest key went");
        assert!(chats.key_of("1").is_some());
    }
}
