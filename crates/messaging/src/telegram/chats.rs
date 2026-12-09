//! What the Telegram connector remembers about one chat (`telegram-chats.ts`): user names, which
//! conversation a message belongs to, and a window of recent messages (backed by the saved history).
use crate::history::{MessagingHistoryStore, ThreadedEntry, matches_history_filter};
use crate::js::{now_iso, parse_iso_ms};
use crate::types::{ContextEntry, HistoryFilter};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

const RECENT_MESSAGES: usize = 200;
const THREAD_ENTRIES: usize = 2_000;
const PRECEDING_MESSAGES: usize = 10;
const PRECEDING_WINDOW_MS: i64 = 15 * 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramMessage {
    pub entry: ContextEntry,
    pub thread_key: String,
    pub author_id: String,
}

#[derive(Clone)]
pub struct TelegramArchive {
    pub connection_id: String,
    pub chat_id: String,
    pub store: Arc<dyn MessagingHistoryStore>,
}

#[derive(Default)]
struct Inner {
    title: String,
    bot_username: String,
    names: HashMap<String, String>,
    threads: HashMap<i64, (u64, String)>,
    thread_order: BTreeMap<u64, i64>,
    tick: u64,
    recent: Vec<ThreadedEntry>,
    archive: Option<TelegramArchive>,
}

pub struct TelegramChatState {
    inner: Mutex<Inner>,
}

fn number(id: &str) -> f64 {
    id.trim().parse::<f64>().unwrap_or(f64::NAN)
}

impl TelegramChatState {
    pub fn new(title: &str, bot_username: &str) -> Self {
        Self {
            inner: Mutex::new(Inner {
                title: title.into(),
                bot_username: bot_username.into(),
                ..Inner::default()
            }),
        }
    }

    pub fn title(&self) -> String {
        self.inner.lock().unwrap().title.clone()
    }

    pub fn set_title(&self, title: &str) {
        self.inner.lock().unwrap().title = title.to_string();
    }

    pub fn bot_username(&self) -> String {
        self.inner.lock().unwrap().bot_username.clone()
    }

    pub fn set_bot_username(&self, username: &str) {
        self.inner.lock().unwrap().bot_username = username.to_string();
    }

    pub fn name(&self, user_id: &str) -> Option<String> {
        self.inner.lock().unwrap().names.get(user_id).cloned()
    }

    pub fn remember_name(&self, user_id: &str, name: &str) {
        if !name.is_empty() {
            self.inner
                .lock()
                .unwrap()
                .names
                .insert(user_id.to_string(), name.to_string());
        }
    }

    pub fn thread_of(&self, message_id: i64) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .threads
            .get(&message_id)
            .map(|(_, key)| key.clone())
    }

    pub fn remember_thread(&self, message_id: i64, thread_key: &str) {
        let mut inner = self.inner.lock().unwrap();
        Self::remember_thread_locked(&mut inner, message_id, thread_key);
    }

    fn remember_thread_locked(inner: &mut Inner, message_id: i64, thread_key: &str) {
        if let Some((tick, _)) = inner.threads.remove(&message_id) {
            inner.thread_order.remove(&tick);
        }
        inner.tick += 1;
        let tick = inner.tick;
        inner
            .threads
            .insert(message_id, (tick, thread_key.to_string()));
        inner.thread_order.insert(tick, message_id);
        if inner.threads.len() > THREAD_ENTRIES
            && let Some((&oldest_tick, &oldest_id)) = inner.thread_order.iter().next()
        {
            inner.thread_order.remove(&oldest_tick);
            inner.threads.remove(&oldest_id);
        }
    }

    /// Connects the saved history: restores the recent window from it, and saves new messages into it.
    pub fn attach(&self, archive: TelegramArchive) {
        let saved = archive
            .store
            .latest(&archive.connection_id, &archive.chat_id, RECENT_MESSAGES);
        let mut inner = self.inner.lock().unwrap();
        inner.archive = Some(archive);
        inner.recent.clear();
        for message in saved {
            let id = message.entry.id.clone();
            let thread_key = message.thread_key.clone();
            Self::keep(&mut inner, message);
            if let Ok(message_id) = id.parse::<i64>() {
                Self::remember_thread_locked(&mut inner, message_id, &thread_key);
            }
        }
    }

    pub fn remember_message(&self, message: TelegramMessage) {
        let TelegramMessage {
            entry,
            thread_key,
            author_id,
        } = message;
        let mut inner = self.inner.lock().unwrap();
        if !Self::keep(
            &mut inner,
            ThreadedEntry {
                entry: entry.clone(),
                thread_key: thread_key.clone(),
            },
        ) {
            return;
        }
        if let Some(archive) = &inner.archive {
            archive.store.save(
                &archive.connection_id,
                &archive.chat_id,
                &thread_key,
                &author_id,
                &entry,
                &now_iso(),
            );
        }
    }

    fn keep(inner: &mut Inner, message: ThreadedEntry) -> bool {
        if inner.recent.iter().any(|e| e.entry.id == message.entry.id) {
            return false;
        }
        inner.recent.push(message);
        inner.recent.sort_by(|a, b| {
            number(&a.entry.id)
                .partial_cmp(&number(&b.entry.id))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if inner.recent.len() > RECENT_MESSAGES {
            inner.recent.remove(0);
        }
        true
    }

    /// Messages of one conversation between two ids. For a conversation that starts at `before_id`
    /// (`thread_key == before_id`) these are the last messages of the chat before it.
    pub fn history(
        &self,
        thread_key: &str,
        after_id: Option<&str>,
        before_id: &str,
    ) -> Vec<ContextEntry> {
        let inner = self.inner.lock().unwrap();
        let before = number(before_id);
        let after_ok = |id: &str| after_id.is_none_or(|a| number(id) > number(a));
        if thread_key == before_id {
            let first = inner.recent.iter().find(|e| e.entry.id == before_id);
            let sent = first.map_or_else(now_iso, |e| e.entry.sent_at.clone());
            let since =
                parse_iso_ms(&sent).map_or(f64::NAN, |ms| (ms - PRECEDING_WINDOW_MS) as f64);
            let found: Vec<&ThreadedEntry> = inner
                .recent
                .iter()
                .filter(|e| {
                    number(&e.entry.id) < before
                        && parse_iso_ms(&e.entry.sent_at).is_some_and(|ms| ms as f64 >= since)
                        && after_ok(&e.entry.id)
                })
                .collect();
            let skip = found.len().saturating_sub(PRECEDING_MESSAGES);
            return found
                .into_iter()
                .skip(skip)
                .map(|e| e.entry.clone())
                .collect();
        }
        inner
            .recent
            .iter()
            .filter(|e| {
                e.thread_key == thread_key && number(&e.entry.id) < before && after_ok(&e.entry.id)
            })
            .map(|e| e.entry.clone())
            .collect()
    }

    pub fn searches_history(&self) -> bool {
        self.inner.lock().unwrap().archive.is_some()
    }

    pub fn recent(
        &self,
        thread_key: Option<&str>,
        limit: usize,
        filter: &HistoryFilter,
    ) -> Vec<ContextEntry> {
        let inner = self.inner.lock().unwrap();
        if let Some(archive) = &inner.archive {
            return archive.store.recent(
                &archive.connection_id,
                &archive.chat_id,
                thread_key,
                limit,
                filter,
            );
        }
        let found: Vec<&ThreadedEntry> = inner
            .recent
            .iter()
            .filter(|e| {
                thread_key.is_none_or(|t| e.thread_key == t)
                    && matches_history_filter(&e.entry, filter)
            })
            .collect();
        let skip = found.len().saturating_sub(limit);
        found
            .into_iter()
            .skip(skip)
            .map(|e| e.entry.clone())
            .collect()
    }
}

/// One state per bot and chat, kept for the life of the process.
#[derive(Default)]
pub struct TelegramChats {
    chats: Mutex<HashMap<String, Arc<TelegramChatState>>>,
}

impl TelegramChats {
    pub fn get(
        &self,
        bot_id: &str,
        chat_id: &str,
        title: &str,
        bot_username: &str,
    ) -> Arc<TelegramChatState> {
        let key = format!("{bot_id}:{chat_id}");
        let mut chats = self.chats.lock().unwrap();
        if let Some(existing) = chats.get(&key) {
            if !bot_username.is_empty() {
                existing.set_bot_username(bot_username);
            }
            return Arc::clone(existing);
        }
        let created = Arc::new(TelegramChatState::new(title, bot_username));
        chats.insert(key, Arc::clone(&created));
        created
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::MemoryHistoryStore;

    fn message(id: u32, thread: &str, minute: u32) -> TelegramMessage {
        TelegramMessage {
            entry: ContextEntry {
                id: id.to_string(),
                author_name: "A".into(),
                text: format!("m{id}"),
                sent_at: format!("2026-01-01T00:{minute:02}:00.000Z"),
                files: None,
            },
            thread_key: thread.into(),
            author_id: "u".into(),
        }
    }

    #[test]
    fn history_of_a_new_conversation_looks_back_fifteen_minutes() {
        let state = TelegramChatState::new("t", "bot");
        for (id, minute) in [(1, 0), (2, 20), (3, 21), (4, 22)] {
            state.remember_message(message(id, &id.to_string(), minute));
        }
        let ids = |v: Vec<ContextEntry>| v.into_iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(ids(state.history("4", None, "4")), vec!["2", "3"]);
        assert_eq!(ids(state.history("4", Some("2"), "4")), vec!["3"]);
    }

    #[test]
    fn history_of_a_chain_filters_by_thread() {
        let state = TelegramChatState::new("t", "bot");
        state.remember_message(message(1, "1", 0));
        state.remember_message(message(2, "9", 1));
        state.remember_message(message(3, "1", 2));
        state.remember_message(message(4, "1", 3));
        let ids: Vec<_> = state
            .history("1", None, "4")
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, vec!["1", "3"]);
    }

    #[test]
    fn thread_map_forgets_the_oldest() {
        let state = TelegramChatState::new("t", "bot");
        for id in 0..(THREAD_ENTRIES as i64 + 5) {
            state.remember_thread(id, "k");
        }
        assert_eq!(state.thread_of(0), None);
        assert_eq!(
            state.thread_of(THREAD_ENTRIES as i64 + 4).as_deref(),
            Some("k")
        );
    }

    #[test]
    fn archive_restores_and_saves() {
        let store = Arc::new(MemoryHistoryStore::new());
        let first = TelegramChatState::new("t", "bot");
        first.attach(TelegramArchive {
            connection_id: "c".into(),
            chat_id: "42".into(),
            store: store.clone(),
        });
        first.remember_message(message(5, "5", 1));
        let second = TelegramChatState::new("t", "bot");
        second.attach(TelegramArchive {
            connection_id: "c".into(),
            chat_id: "42".into(),
            store,
        });
        assert!(second.searches_history());
        assert_eq!(second.thread_of(5).as_deref(), Some("5"));
        assert_eq!(second.recent(None, 10, &HistoryFilter::default()).len(), 1);
    }
}
