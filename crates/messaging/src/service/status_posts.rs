//! The status posts of messaging conversations (`messaging-status-posts.ts`): the post the service edits while
//! an agent works, its Stop button, and the final post it still has to make. The service keeps them in a file,
//! so a restart can finish the posts of turns that ended while it was closed.
//! `tests/service_golden.rs` replays load and save cases recorded from the TypeScript.
use super::outcome::PendingFinal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Where a status post is: the place and the thread of the conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostTarget {
    pub platform_channel_id: String,
    #[serde(deserialize_with = "super::required_nullable")]
    pub reply_thread_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusPost {
    pub connection_id: String,
    pub target: PostTarget,
    #[serde(deserialize_with = "super::required_nullable")]
    pub message_id: Option<String>,
    #[serde(deserialize_with = "super::required_nullable")]
    pub stop_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#final: Option<PendingFinal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopButton {
    pub link_id: String,
    pub author_id: String,
    pub connection_id: String,
}

/// A map that keeps the order of insertion, like a JavaScript `Map` (and the object `Object.fromEntries` makes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderedMap<V> {
    entries: Vec<(String, V)>,
}

impl<V> Default for OrderedMap<V> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<V> OrderedMap<V> {
    pub fn get(&self, key: &str) -> Option<&V> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        self.entries
            .iter_mut()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    /// `Map.set`: a known key keeps its place.
    pub fn insert(&mut self, key: impl Into<String>, value: V) {
        let key = key.into();
        match self.get_mut(&key) {
            Some(slot) => *slot = value,
            None => self.entries.push((key, value)),
        }
    }
    pub fn remove(&mut self, key: &str) -> Option<V> {
        let index = self.entries.iter().position(|(k, _)| k == key)?;
        Some(self.entries.remove(index).1)
    }
    pub fn retain(&mut self, mut keep: impl FnMut(&str, &V) -> bool) {
        self.entries.retain(|(k, v)| keep(k, v));
    }
    pub fn iter(&self) -> impl Iterator<Item = (&str, &V)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<V: Serialize> Serialize for OrderedMap<V> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.entries.len()))?;
        for (k, v) in &self.entries {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

#[derive(Serialize)]
struct FileOut<'a> {
    version: u8,
    posts: &'a OrderedMap<StatusPost>,
    stops: &'a OrderedMap<StopButton>,
}

/// The file as `StatusPostsFile` decodes it: every post and stop must be valid, or nothing loads.
fn decode(text: &str) -> Option<(OrderedMap<StatusPost>, OrderedMap<StopButton>)> {
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    if object.get("version").and_then(Value::as_f64) != Some(1.0) {
        return None;
    }
    let read = |name: &str| -> Option<Vec<(String, Value)>> {
        let map = object.get(name)?.as_object()?;
        Some(map.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
    };
    let mut posts = OrderedMap::default();
    for (key, post) in read("posts")? {
        posts.insert(key, serde_json::from_value::<StatusPost>(post).ok()?);
    }
    let mut stops = OrderedMap::default();
    for (key, stop) in read("stops")? {
        stops.insert(key, serde_json::from_value::<StopButton>(stop).ok()?);
    }
    Some((posts, stops))
}

/// `MessagingStatusPosts`.
#[derive(Debug)]
pub struct StatusPosts {
    pub posts: OrderedMap<StatusPost>,
    pub stops: OrderedMap<StopButton>,
    /// The posts the file gave back (their turns ran before this start).
    pub restored: HashSet<String>,
    /// The keys of `restored` in file order.
    pub restored_order: Vec<String>,
    path: Option<PathBuf>,
    writes: Mutex<()>,
}

impl StatusPosts {
    /// `None` keeps the posts only in memory.
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            posts: OrderedMap::default(),
            stops: OrderedMap::default(),
            restored: HashSet::new(),
            restored_order: Vec::new(),
            path,
            writes: Mutex::new(()),
        }
    }

    /// Reads the file and keeps the posts and stops of these connections. A damaged file loads nothing.
    pub fn load(&mut self, connection_ids: &HashSet<String>) {
        let Some(path) = &self.path else { return };
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(
                        "The status posts of messaging conversations could not be read."
                    );
                }
                return;
            }
        };
        let Some((posts, stops)) = decode(&text) else {
            tracing::warn!("The status posts of messaging conversations could not be read.");
            return;
        };
        for (key, post) in posts.entries {
            if !connection_ids.contains(&post.connection_id) {
                continue;
            }
            if self.restored.insert(key.clone()) {
                self.restored_order.push(key.clone());
            }
            self.posts.insert(key, post);
        }
        for (token, stop) in stops.entries {
            if connection_ids.contains(&stop.connection_id) {
                self.stops.insert(token, stop);
            }
        }
    }

    /// The file text `save` writes.
    pub fn file_text(&self) -> String {
        let out = FileOut {
            version: 1,
            posts: &self.posts,
            stops: &self.stops,
        };
        let mut text = serde_json::to_string(&out).expect("status posts serialize");
        text.push('\n');
        text
    }

    /// Writes the file (one write at a time). A failure is logged, like the TypeScript.
    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        let _permit = self
            .writes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Err((operation, _)) = write_atomically(path, self.file_text().as_bytes()) {
            tracing::warn!(
                operation,
                "The status posts of messaging conversations could not be saved."
            );
        }
    }
}

fn write_and_flush(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(content)?;
    file.sync_all()
}

/// `writeFileAtomically` with `createDirectory`: a new file next to the target, then a rename. On Windows a
/// target another program holds gets a few retries, then a write in place.
pub fn write_atomically(path: &Path, content: &[u8]) -> Result<(), (&'static str, std::io::Error)> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir).map_err(|e| ("directory", e))?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let temporary = PathBuf::from(temporary);
    let result = (|| {
        write_and_flush(&temporary, content).map_err(|e| ("write", e))?;
        let waits_ms: &[u64] = if cfg!(windows) {
            &[10, 50, 100, 250, 500]
        } else {
            &[]
        };
        let mut attempt = 0;
        loop {
            match std::fs::rename(&temporary, path) {
                Ok(()) => return Ok(()),
                Err(error)
                    if cfg!(windows) && error.kind() == std::io::ErrorKind::PermissionDenied =>
                {
                    let Some(wait) = waits_ms.get(attempt) else {
                        return write_and_flush(path, content).map_err(|e| ("write", e));
                    };
                    std::thread::sleep(std::time::Duration::from_millis(*wait));
                    attempt += 1;
                }
                Err(error) => return Err(("rename", error)),
            }
        }
    })();
    let _ = std::fs::remove_file(&temporary);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_map_keeps_the_place_of_a_known_key() {
        let mut map = OrderedMap::default();
        map.insert("b", 1);
        map.insert("a", 2);
        map.insert("b", 3);
        assert_eq!(map.iter().collect::<Vec<_>>(), vec![("b", &3), ("a", &2)]);
        assert_eq!(map.remove("b"), Some(3));
        assert_eq!(map.len(), 1);
    }

    #[test]
    fn saves_and_loads_back() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("nested").join("status-posts.json");
        let mut posts = StatusPosts::new(Some(path.clone()));
        posts.posts.insert(
            "l:1",
            StatusPost {
                connection_id: "c".into(),
                target: PostTarget {
                    platform_channel_id: "C".into(),
                    reply_thread_id: None,
                },
                message_id: Some("m".into()),
                stop_token: None,
                r#final: None,
            },
        );
        posts.save();
        let mut again = StatusPosts::new(Some(path.clone()));
        again.load(&HashSet::from(["c".to_string()]));
        assert_eq!(again.posts, posts.posts);
        assert!(again.restored.contains("l:1"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(
            std::fs::read_dir(path.parent().expect("dir"))
                .expect("list")
                .count(),
            1,
            "no temporary file left"
        );
    }
}
