//! `MemoryReviewCursors` of `agent/memory-review-cursors.ts`: for each conversation, the id of the last message that a
//! memory review has read. Saved in a small versioned JSON file next to the app data.
//!
//! The file access sits behind [`CursorFile`], so a test can fail or damage the file. [`FsCursorFile`] is the real one.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `conversationKey(agentId, threadId)`.
pub fn conversation_key(agent_id: &str, thread_id: Option<&str>) -> String {
    match thread_id {
        None => agent_id.to_string(),
        Some(thread) => format!("{agent_id}\u{0}{thread}"),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cursor {
    pub agent_id: String,
    pub thread_id: Option<String>,
    pub cursor: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FileState {
    Missing,
    Loaded,
    Damaged,
    /// A newer app version wrote the file: it stays as it is.
    Kept,
    Unreadable,
}

pub struct Loaded {
    pub cursors: Vec<Cursor>,
    /// Where `write` goes (the main path, or the fallback of the current version when the main file is kept).
    pub write_path: PathBuf,
    pub state: FileState,
}

/// The file access of the store.
pub trait CursorFile {
    fn read(&mut self, path: &Path) -> Loaded;
    fn write(&mut self, path: &Path, cursors: &[Cursor]) -> Result<(), String>;
}

const CURRENT_VERSION: i64 = 1;

fn decode(file: &Value) -> Option<Vec<Cursor>> {
    let items = file.get("cursors")?.as_array()?;
    let mut out = Vec::new();
    for item in items {
        let agent_id = item.get("agentId")?.as_str()?.to_string();
        let thread_id = match item.get("threadId")? {
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            _ => return None,
        };
        let cursor = item.get("cursor")?.as_str()?.to_string();
        out.push(Cursor {
            agent_id,
            thread_id,
            cursor,
        });
    }
    Some(out)
}

fn read_one(path: &Path) -> (Option<Vec<Cursor>>, FileState) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (None, FileState::Missing),
        Err(_) => return (None, FileState::Unreadable),
    };
    let empty = text.replace('\0', "");
    let parsed: Option<Value> = if empty.trim().is_empty() {
        None
    } else {
        serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text)).ok()
    };
    let file = parsed.filter(Value::is_object);
    let version = file
        .as_ref()
        .and_then(|f| f.get("version"))
        .and_then(Value::as_f64);
    if version.is_some_and(|v| v > CURRENT_VERSION as f64) {
        return (None, FileState::Kept);
    }
    if let (Some(file), Some(v)) = (&file, version)
        && v == CURRENT_VERSION as f64
        && let Some(cursors) = decode(file)
    {
        return (Some(cursors), FileState::Loaded);
    }
    // `setAsideDamagedFile`
    let mut aside = path.as_os_str().to_owned();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    aside.push(format!(".corrupt-{stamp}"));
    let _ = std::fs::rename(path, PathBuf::from(aside));
    (None, FileState::Damaged)
}

/// The cursors file on disk.
#[derive(Default)]
pub struct FsCursorFile;

impl CursorFile for FsCursorFile {
    fn read(&mut self, path: &Path) -> Loaded {
        let (main, state) = read_one(path);
        if !matches!(state, FileState::Kept | FileState::Unreadable) {
            return Loaded {
                cursors: main.unwrap_or_default(),
                write_path: path.to_path_buf(),
                state,
            };
        }
        let mut fallback = path.as_os_str().to_owned();
        fallback.push(format!(".v{CURRENT_VERSION}"));
        let fallback = PathBuf::from(fallback);
        let (cursors, _) = read_one(&fallback);
        Loaded {
            cursors: cursors.unwrap_or_default(),
            write_path: fallback,
            state,
        }
    }

    fn write(&mut self, path: &Path, cursors: &[Cursor]) -> Result<(), String> {
        use std::io::Write;
        let stored = json!({
            "version": CURRENT_VERSION,
            "cursors": cursors.iter().map(|c| json!({ "agentId": c.agent_id, "threadId": c.thread_id, "cursor": c.cursor })).collect::<Vec<_>>(),
        });
        let text = format!(
            "{}\n",
            serde_json::to_string(&stored).map_err(|e| e.to_string())?
        );
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let mut temp = path.as_os_str().to_owned();
        temp.push(format!(".{}.tmp", std::process::id()));
        let temp = PathBuf::from(temp);
        let mut file = std::fs::File::create(&temp).map_err(|e| e.to_string())?;
        file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        std::fs::rename(&temp, path).map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            e.to_string()
        })
    }
}

/// What the store reports to its owner (the TypeScript logs these).
#[derive(Debug, Clone, PartialEq)]
pub enum CursorNotice {
    Damaged,
    Unreadable,
    Kept,
    SaveFailed(String),
}

pub struct MemoryReviewCursors<F: CursorFile> {
    path: PathBuf,
    write_path: PathBuf,
    file: F,
    /// Insertion order is the order of the saved file (a JS `Map`).
    cursors: Vec<(String, Cursor)>,
    loaded: bool,
    pub notices: Vec<CursorNotice>,
}

impl<F: CursorFile> MemoryReviewCursors<F> {
    pub fn new(path: impl Into<PathBuf>, file: F) -> Self {
        let path = path.into();
        Self {
            write_path: path.clone(),
            path,
            file,
            cursors: Vec::new(),
            loaded: false,
            notices: Vec::new(),
        }
    }

    /// `load()`.
    pub fn load(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let loaded = self.file.read(&self.path);
        self.write_path = loaded.write_path;
        match loaded.state {
            FileState::Damaged => self.notices.push(CursorNotice::Damaged),
            FileState::Unreadable => self.notices.push(CursorNotice::Unreadable),
            FileState::Kept => self.notices.push(CursorNotice::Kept),
            _ => {}
        }
        for cursor in loaded.cursors {
            self.put(cursor);
        }
    }

    fn put(&mut self, cursor: Cursor) {
        let key = conversation_key(&cursor.agent_id, cursor.thread_id.as_deref());
        match self.cursors.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = cursor,
            None => self.cursors.push((key, cursor)),
        }
    }

    /// `get(agentId, threadId)`.
    pub fn get(&self, agent_id: &str, thread_id: Option<&str>) -> Option<&str> {
        let key = conversation_key(agent_id, thread_id);
        self.cursors
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, c)| c.cursor.as_str())
    }

    /// `set(agentId, threadId, cursor)`: `None` removes the cursor.
    pub fn set(&mut self, agent_id: &str, thread_id: Option<&str>, cursor: Option<&str>) {
        self.load();
        let key = conversation_key(agent_id, thread_id);
        if self.get(agent_id, thread_id) == cursor {
            return;
        }
        match cursor {
            None => self.cursors.retain(|(k, _)| *k != key),
            Some(cursor) => self.put(Cursor {
                agent_id: agent_id.into(),
                thread_id: thread_id.map(str::to_string),
                cursor: cursor.into(),
            }),
        }
        self.write();
    }

    /// `forgetAgent(agentId)`.
    pub fn forget_agent(&mut self, agent_id: &str) {
        self.load();
        let before = self.cursors.len();
        self.cursors.retain(|(_, c)| c.agent_id != agent_id);
        if self.cursors.len() != before {
            self.write();
        }
    }

    fn write(&mut self) {
        let list: Vec<Cursor> = self.cursors.iter().map(|(_, c)| c.clone()).collect();
        if let Err(error) = self.file.write(&self.write_path, &list) {
            self.notices.push(CursorNotice::SaveFailed(error));
        }
    }

    /// The cursors as a map, for a test.
    pub fn snapshot(&self) -> BTreeMap<String, String> {
        self.cursors
            .iter()
            .map(|(k, c)| (k.clone(), c.cursor.clone()))
            .collect()
    }
}
