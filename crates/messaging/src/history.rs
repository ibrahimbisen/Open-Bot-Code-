//! Saved chat history (`messaging-history-store.ts`, table `projection_messaging_history`).
//!
//! The SQL store belongs to `codebot-db`. The code works against [`MessagingHistoryStore`]; the tests and the
//! adapters use [`MemoryHistoryStore`], which keeps the same ordering, limits and conflict rules as the SQL.
use crate::js::{is_js_space, parse_iso_ms};
use crate::types::{ContextEntry, HistoryFilter, InboundFile};
use std::sync::Mutex;

const CONTEXT_MESSAGES: usize = 200;
const QUERY_WORDS: usize = 8;

/// A saved message with the conversation it belongs to (`ThreadedEntry`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadedEntry {
    pub entry: ContextEntry,
    pub thread_key: String,
}

pub trait MessagingHistoryStore: Send + Sync {
    /// `true` when the row is new (a second save of the same message changes nothing).
    fn save(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        thread_key: &str,
        author_id: &str,
        entry: &ContextEntry,
        saved_at: &str,
    ) -> bool;
    /// Messages of one conversation strictly between two ids (an unknown id is open on that side), newest 200, oldest first.
    fn between(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        thread_key: &str,
        after_id: Option<&str>,
        before_id: &str,
    ) -> Vec<ContextEntry>;
    fn latest(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        limit: usize,
    ) -> Vec<ThreadedEntry>;
    fn recent(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        thread_key: Option<&str>,
        limit: usize,
        filter: &HistoryFilter,
    ) -> Vec<ContextEntry>;
    fn save_file_path(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        message_id: &str,
        file_id: &str,
        path: &str,
        size: u64,
    ) -> bool;
    fn saved_file(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        message_id: &str,
        file_id: &str,
    ) -> Option<String>;
    /// Deletes rows saved before the time. Returns the paths of their saved files.
    fn prune(&self, saved_before: &str) -> Vec<String>;
    fn forget_message(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        message_id: &str,
        author_id: &str,
    ) -> Vec<String>;
    fn edit_message(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        message_id: &str,
        author_id: &str,
        text: &str,
    );
    /// Drops saved file paths, oldest first, until the saved bytes fit. Returns the dropped paths.
    fn trim_files(&self, connection_id: &str, max_bytes: u64) -> Vec<String>;
    fn forget(&self, connection_id: &str) -> Vec<String>;
}

#[derive(Debug, Clone)]
struct Row {
    seq: u64,
    connection_id: String,
    platform_channel_id: String,
    thread_key: String,
    author_id: String,
    entry: ContextEntry,
    saved_at: String,
}

#[derive(Default)]
struct State {
    rows: Vec<Row>,
    next_seq: u64,
}

#[derive(Default)]
pub struct MemoryHistoryStore {
    state: Mutex<State>,
}

impl MemoryHistoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

fn paths_of(row: &Row) -> Vec<String> {
    row.entry
        .files
        .iter()
        .flatten()
        .filter_map(|f| f.path.clone())
        .collect()
}

fn saved_bytes(files: &[InboundFile]) -> u64 {
    files
        .iter()
        .filter(|f| f.path.is_some())
        .map(|f| f.size)
        .sum()
}

impl MessagingHistoryStore for MemoryHistoryStore {
    fn save(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        thread_key: &str,
        author_id: &str,
        entry: &ContextEntry,
        saved_at: &str,
    ) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.rows.iter().any(|r| {
            r.connection_id == connection_id
                && r.platform_channel_id == platform_channel_id
                && r.entry.id == entry.id
        }) {
            return false;
        }
        state.next_seq += 1;
        let seq = state.next_seq;
        // The SQL stores `files_json` as an array, so an empty list and no list read back the same.
        let mut stored = entry.clone();
        if stored.files.as_ref().is_some_and(Vec::is_empty) {
            stored.files = None;
        }
        state.rows.push(Row {
            seq,
            connection_id: connection_id.into(),
            platform_channel_id: platform_channel_id.into(),
            thread_key: thread_key.into(),
            author_id: author_id.into(),
            entry: stored,
            saved_at: saved_at.into(),
        });
        true
    }

    fn between(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        thread_key: &str,
        after_id: Option<&str>,
        before_id: &str,
    ) -> Vec<ContextEntry> {
        let state = self.state.lock().unwrap();
        let seq_of = |message_id: &str| {
            state
                .rows
                .iter()
                .find(|r| {
                    r.connection_id == connection_id
                        && r.platform_channel_id == platform_channel_id
                        && r.entry.id == message_id
                        && r.thread_key == thread_key
                })
                .map(|r| r.seq)
        };
        let after = after_id.and_then(seq_of).unwrap_or(0);
        let before = seq_of(before_id).unwrap_or(u64::MAX);
        let mut found: Vec<&Row> = state
            .rows
            .iter()
            .filter(|r| {
                r.connection_id == connection_id
                    && r.platform_channel_id == platform_channel_id
                    && r.thread_key == thread_key
                    && r.seq > after
                    && r.seq < before
            })
            .collect();
        found.sort_by_key(|r| std::cmp::Reverse(r.seq));
        found.truncate(CONTEXT_MESSAGES);
        found.into_iter().rev().map(|r| r.entry.clone()).collect()
    }

    fn latest(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        limit: usize,
    ) -> Vec<ThreadedEntry> {
        let state = self.state.lock().unwrap();
        let mut found: Vec<&Row> = state
            .rows
            .iter()
            .filter(|r| {
                r.connection_id == connection_id && r.platform_channel_id == platform_channel_id
            })
            .collect();
        found.sort_by_key(|r| std::cmp::Reverse(r.seq));
        found.truncate(limit);
        found
            .into_iter()
            .rev()
            .map(|r| ThreadedEntry {
                entry: r.entry.clone(),
                thread_key: r.thread_key.clone(),
            })
            .collect()
    }

    fn recent(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        thread_key: Option<&str>,
        limit: usize,
        filter: &HistoryFilter,
    ) -> Vec<ContextEntry> {
        let state = self.state.lock().unwrap();
        let mut rows: Vec<&Row> = state
            .rows
            .iter()
            .filter(|r| {
                r.connection_id == connection_id
                    && r.platform_channel_id == platform_channel_id
                    && thread_key.is_none_or(|t| r.thread_key == t)
                    && filter
                        .before
                        .as_deref()
                        .is_none_or(|b| r.entry.sent_at.as_str() < b)
            })
            .collect();
        // ORDER BY sent_at DESC, seq DESC
        rows.sort_by(|a, b| {
            b.entry
                .sent_at
                .cmp(&a.entry.sent_at)
                .then(b.seq.cmp(&a.seq))
        });
        let mut found: Vec<ContextEntry> = Vec::new();
        for row in rows {
            if let Some(last) = found.last()
                && found.len() >= limit
                && row.entry.sent_at != last.sent_at
            {
                break;
            }
            if matches_history_filter(&row.entry, filter) {
                found.push(row.entry.clone());
            }
        }
        found.reverse();
        found
    }

    fn save_file_path(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        message_id: &str,
        file_id: &str,
        path: &str,
        size: u64,
    ) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(row) = state.rows.iter_mut().find(|r| {
            r.connection_id == connection_id
                && r.platform_channel_id == platform_channel_id
                && r.entry.id == message_id
        }) else {
            return false;
        };
        let Some(files) = row.entry.files.as_mut() else {
            return false;
        };
        if !files.iter().any(|f| f.id == file_id) {
            return false;
        }
        for file in files.iter_mut().filter(|f| f.id == file_id) {
            file.path = Some(path.to_string());
            file.size = size;
        }
        true
    }

    fn saved_file(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        message_id: &str,
        file_id: &str,
    ) -> Option<String> {
        let state = self.state.lock().unwrap();
        let row = state.rows.iter().find(|r| {
            r.connection_id == connection_id
                && r.platform_channel_id == platform_channel_id
                && r.entry.id == message_id
        })?;
        row.entry
            .files
            .iter()
            .flatten()
            .find(|f| f.id == file_id)?
            .path
            .clone()
    }

    fn prune(&self, saved_before: &str) -> Vec<String> {
        let mut state = self.state.lock().unwrap();
        let mut paths = Vec::new();
        state.rows.retain(|r| {
            if r.saved_at.as_str() < saved_before {
                paths.extend(paths_of(r));
                false
            } else {
                true
            }
        });
        paths
    }

    fn forget_message(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        message_id: &str,
        author_id: &str,
    ) -> Vec<String> {
        let mut state = self.state.lock().unwrap();
        let mut paths = Vec::new();
        state.rows.retain(|r| {
            let hit = r.connection_id == connection_id
                && r.platform_channel_id == platform_channel_id
                && r.entry.id == message_id
                && r.author_id == author_id;
            if hit {
                paths.extend(paths_of(r));
            }
            !hit
        });
        paths
    }

    fn edit_message(
        &self,
        connection_id: &str,
        platform_channel_id: &str,
        message_id: &str,
        author_id: &str,
        text: &str,
    ) {
        let mut state = self.state.lock().unwrap();
        for row in state.rows.iter_mut().filter(|r| {
            r.connection_id == connection_id
                && r.platform_channel_id == platform_channel_id
                && r.entry.id == message_id
                && r.author_id == author_id
        }) {
            row.entry.text = text.to_string();
        }
    }

    fn trim_files(&self, connection_id: &str, max_bytes: u64) -> Vec<String> {
        let mut state = self.state.lock().unwrap();
        let mut indexes: Vec<usize> = state
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                r.connection_id == connection_id
                    && r.entry.files.iter().flatten().any(|f| f.path.is_some())
            })
            .map(|(i, _)| i)
            .collect();
        indexes.sort_by_key(|&i| state.rows[i].seq);
        let mut total: u64 = indexes
            .iter()
            .map(|&i| saved_bytes(state.rows[i].entry.files.as_deref().unwrap_or(&[])))
            .sum();
        let mut removed = Vec::new();
        for index in indexes {
            if total <= max_bytes {
                break;
            }
            let files = state.rows[index].entry.files.get_or_insert_with(Vec::new);
            total -= saved_bytes(files);
            for file in files.iter_mut() {
                if let Some(path) = file.path.take() {
                    removed.push(path);
                }
            }
        }
        removed
    }

    fn forget(&self, connection_id: &str) -> Vec<String> {
        let mut state = self.state.lock().unwrap();
        let mut paths = Vec::new();
        state.rows.retain(|r| {
            let hit = r.connection_id == connection_id;
            if hit {
                paths.extend(paths_of(r));
            }
            !hit
        });
        paths
    }
}

/// `matchesHistoryFilter`: the `before` time and every word of the query (the first 8) must match.
pub fn matches_history_filter(entry: &ContextEntry, filter: &HistoryFilter) -> bool {
    if let Some(before) = filter.before.as_deref().filter(|b| !b.is_empty()) {
        match (parse_iso_ms(&entry.sent_at), parse_iso_ms(before)) {
            (Some(sent), Some(limit)) if sent < limit => {}
            _ => return false,
        }
    }
    let haystack = format!("{}\n{}", entry.author_name, entry.text).to_lowercase();
    query_words(filter.query.as_deref())
        .iter()
        .all(|word| haystack.contains(&word.to_lowercase()))
}

fn query_words(query: Option<&str>) -> Vec<&str> {
    query
        .unwrap_or("")
        .split(is_js_space)
        .filter(|w| !w.is_empty())
        .take(QUERY_WORDS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, at: &str, text: &str) -> ContextEntry {
        ContextEntry {
            id: id.into(),
            author_name: "Ana".into(),
            text: text.into(),
            sent_at: at.into(),
            files: None,
        }
    }

    fn filled() -> MemoryHistoryStore {
        let store = MemoryHistoryStore::new();
        for (n, text) in ["alpha", "beta gamma", "delta", "epsilon"]
            .iter()
            .enumerate()
        {
            let id = (n + 1).to_string();
            let at = format!("2026-01-01T00:00:0{n}.000Z");
            assert!(store.save(
                "c",
                "ch",
                "t",
                "u1",
                &entry(&id, &at, text),
                "2026-01-02T00:00:00.000Z"
            ));
        }
        store
    }

    #[test]
    fn save_ignores_a_second_save() {
        let store = filled();
        assert!(!store.save(
            "c",
            "ch",
            "t",
            "u1",
            &entry("1", "2026-01-01T00:00:00.000Z", "again"),
            "x"
        ));
        assert_eq!(store.latest("c", "ch", 10).len(), 4);
    }

    #[test]
    fn between_is_open_on_both_sides() {
        let store = filled();
        let ids = |v: Vec<ContextEntry>| v.into_iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(
            ids(store.between("c", "ch", "t", Some("1"), "4")),
            vec!["2", "3"]
        );
        assert_eq!(
            ids(store.between("c", "ch", "t", None, "3")),
            vec!["1", "2"]
        );
        assert_eq!(
            ids(store.between("c", "ch", "t", Some("zz"), "zz")),
            vec!["1", "2", "3", "4"]
        );
    }

    #[test]
    fn recent_filters_by_words_and_time_and_limit() {
        let store = filled();
        let filter = HistoryFilter {
            query: Some("GAMMA beta".into()),
            before: None,
        };
        assert_eq!(store.recent("c", "ch", None, 5, &filter).len(), 1);
        let before = HistoryFilter {
            query: None,
            before: Some("2026-01-01T00:00:02.000Z".into()),
        };
        assert_eq!(store.recent("c", "ch", Some("t"), 5, &before).len(), 2);
        let two = store.recent("c", "ch", None, 2, &HistoryFilter::default());
        assert_eq!(
            two.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["3", "4"]
        );
    }

    #[test]
    fn saved_files_are_tracked_and_trimmed() {
        let store = MemoryHistoryStore::new();
        let mut with_file = entry("1", "2026-01-01T00:00:00.000Z", "file");
        with_file.files = Some(vec![InboundFile {
            id: "f".into(),
            name: "a.txt".into(),
            mime_type: "text/plain".into(),
            size: 0,
            url: "u".into(),
            path: None,
        }]);
        store.save("c", "ch", "t", "u", &with_file, "2026-01-02T00:00:00.000Z");
        assert!(store.save_file_path("c", "ch", "1", "f", "/tmp/a", 10));
        assert!(!store.save_file_path("c", "ch", "1", "other", "/tmp/b", 10));
        assert_eq!(
            store.saved_file("c", "ch", "1", "f").as_deref(),
            Some("/tmp/a")
        );
        assert_eq!(store.trim_files("c", 100), Vec::<String>::new());
        assert_eq!(store.trim_files("c", 5), vec!["/tmp/a".to_string()]);
        assert_eq!(store.saved_file("c", "ch", "1", "f"), None);
        assert_eq!(store.forget("c"), Vec::<String>::new());
    }

    #[test]
    fn prune_and_forget_message() {
        let store = filled();
        assert!(store.forget_message("c", "ch", "2", "other").is_empty());
        store.forget_message("c", "ch", "2", "u1");
        assert_eq!(store.latest("c", "ch", 10).len(), 3);
        store.edit_message("c", "ch", "1", "u1", "edited");
        assert_eq!(store.latest("c", "ch", 1)[0].entry.id, "4");
        store.prune("2026-02-01T00:00:00.000Z");
        assert!(store.latest("c", "ch", 10).is_empty());
    }
}
