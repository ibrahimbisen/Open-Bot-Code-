//! Port of `whatsapp-archive.ts`: the messages of a connection saved in the messaging history of `codebot.db`, and
//! the files of those messages downloaded into `files/<connectionId>` (one at a time, at most 2 GiB per connection).
//!
//! Tasks (pattern D7): the download queue runs in [`WhatsAppArchive::run`]; the runtime that creates the archive owns
//! that future and `close` cancels it.
use std::collections::{HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use codebot_messaging::history::MessagingHistoryStore;
use codebot_messaging::js::{iso_from_ms, now_ms, utf16_len};
use codebot_messaging::types::{ContextEntry, HistoryFilter, InboundFile};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, OnceCell};
use tokio_util::sync::CancellationToken;

use crate::message::WaMessage;

/// `WHATSAPP_FILES_MAX_BYTES`.
pub const WHATSAPP_FILES_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// `ATTACHMENT_LIMITS.fileBytes`.
pub const ATTACHMENT_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// `DOWNLOAD_DEADLINE_MS`.
const DOWNLOAD_DEADLINE: Duration = Duration::from_secs(10 * 60);

/// Downloads the media of a message (the session: over its connection when open, else over HTTP only).
#[async_trait]
pub trait MediaSource: Send + Sync {
    /// The plain bytes of the media; fails with `file_too_large` past `max_bytes`.
    async fn download_media(&self, message: &WaMessage, max_bytes: u64) -> Result<Vec<u8>, String>;
}

/// `WhatsAppHistory`.
#[derive(Clone)]
pub struct WhatsAppHistory {
    pub connection_id: String,
    pub store: Arc<dyn MessagingHistoryStore>,
}

struct Job {
    chat_jid: String,
    message_id: String,
    file: InboundFile,
    media: WaMessage,
    done: OnceCell<()>,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Arc<Job>>,
    pending: HashMap<String, Arc<Job>>,
}

/// `WhatsAppArchive`.
pub struct WhatsAppArchive {
    pub connection_id: String,
    store: Arc<dyn MessagingHistoryStore>,
    folder: PathBuf,
    media: Arc<dyn MediaSource>,
    now: fn() -> i64,
    closed: CancellationToken,
    queue: Mutex<Queue>,
    wake: Notify,
}

impl WhatsAppArchive {
    /// `new WhatsAppArchive(...)`. Run [`WhatsAppArchive::run`] for the downloads.
    pub fn new(history: WhatsAppHistory, folder: &Path, media: Arc<dyn MediaSource>) -> Arc<Self> {
        Arc::new(Self {
            connection_id: history.connection_id,
            store: history.store,
            folder: resolve(folder),
            media,
            now: now_ms,
            closed: CancellationToken::new(),
            queue: Mutex::default(),
            wake: Notify::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The folder of the saved files.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The download queue, one file at a time, until `close` (or `cancel`).
    pub async fn run(self: Arc<Self>, cancel: CancellationToken) {
        loop {
            let next = self.lock().waiting.pop_front();
            let Some(job) = next else {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = self.closed.cancelled() => return,
                    _ = self.wake.notified() => continue,
                }
            };
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = self.start(&job) => {}
            }
        }
    }

    /// The download of a job, started once (the queue and `savedFile` share it).
    async fn start(&self, job: &Arc<Job>) {
        job.done.get_or_init(|| self.download(job)).await;
        let mut queue = self.lock();
        if queue.pending.get(&job.file.id).is_some_and(|pending| Arc::ptr_eq(pending, job)) {
            queue.pending.remove(&job.file.id);
        }
    }

    /// `save`: the entry goes to the history; when it is new, its files (up to 100 MB each) are queued.
    pub fn save(&self, chat_jid: &str, thread_key: &str, author_id: &str, entry: &ContextEntry, media: Option<WaMessage>) {
        let saved_at = iso_from_ms((self.now)());
        let saved = self.store.save(&self.connection_id, chat_jid, thread_key, author_id, entry, &saved_at);
        let Some(media) = media.filter(|_| saved) else { return };
        for file in entry.files.iter().flatten() {
            if file.size <= ATTACHMENT_FILE_BYTES {
                self.enqueue(chat_jid, &entry.id, file, media.clone());
            }
        }
    }

    fn enqueue(&self, chat_jid: &str, message_id: &str, file: &InboundFile, media: WaMessage) {
        let job = Arc::new(Job {
            chat_jid: chat_jid.to_string(),
            message_id: message_id.to_string(),
            file: file.clone(),
            media,
            done: OnceCell::new(),
        });
        {
            let mut queue = self.lock();
            queue.pending.insert(file.id.clone(), Arc::clone(&job));
            queue.waiting.push_back(job);
        }
        self.wake.notify_one();
    }

    pub fn between(&self, chat_jid: &str, thread_key: &str, after_id: Option<&str>, before_id: &str) -> Vec<ContextEntry> {
        self.store.between(&self.connection_id, chat_jid, thread_key, after_id, before_id)
    }

    pub fn recent(&self, chat_jid: &str, thread_key: Option<&str>, limit: usize, filter: &HistoryFilter) -> Vec<ContextEntry> {
        self.store.recent(&self.connection_id, chat_jid, thread_key, limit, filter)
    }

    /// `savedFile`: waits for (or starts) a queued download of the file, then gives the saved path.
    pub async fn saved_file(&self, file: &InboundFile) -> Option<String> {
        let pending = self.lock().pending.get(&file.id).cloned();
        if let Some(job) = pending {
            self.start(&job).await;
        }
        let mut parts = file.id.split('|');
        let chat_jid = parts.next().unwrap_or("");
        let message_id = parts.next().unwrap_or("");
        if chat_jid.is_empty() || message_id.is_empty() {
            return None;
        }
        let path = self.store.saved_file(&self.connection_id, chat_jid, message_id, &file.id)?;
        self.owns(Path::new(&path)).then_some(path)
    }

    /// `forget`: the message leaves the history, with its saved files.
    pub fn forget(&self, chat_jid: &str, message_id: &str, author_id: &str) {
        for path in self.store.forget_message(&self.connection_id, chat_jid, message_id, author_id) {
            self.delete(Path::new(&path));
        }
    }

    pub fn edit(&self, chat_jid: &str, message_id: &str, author_id: &str, text: &str) {
        self.store.edit_message(&self.connection_id, chat_jid, message_id, author_id, text);
    }

    /// `close`: the downloads stop (a running one is cancelled).
    pub fn close(&self) {
        self.closed.cancel();
    }

    async fn download(&self, job: &Job) {
        if self.closed.is_cancelled() {
            return;
        }
        let path = self.folder.join(saved_name(&job.file));
        let mut part = path.clone().into_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        let written = tokio::select! {
            _ = self.closed.cancelled() => Err("AbortError".to_string()),
            result = tokio::time::timeout(DOWNLOAD_DEADLINE, self.fetch(job, &part, &path)) => {
                result.unwrap_or_else(|_| Err("TimeoutError".to_string()))
            }
        };
        let size = match written {
            Ok(size) => size,
            Err(reason) => {
                self.delete(&part);
                tracing::warn!(cause = %reason, "A WhatsApp file could not be saved.");
                return;
            }
        };
        let path_text = path.to_string_lossy().to_string();
        if !self
            .store
            .save_file_path(&self.connection_id, &job.chat_jid, &job.message_id, &job.file.id, &path_text, size)
        {
            self.delete(&path);
            return;
        }
        for old in self.store.trim_files(&self.connection_id, WHATSAPP_FILES_MAX_BYTES) {
            self.delete(Path::new(&old));
        }
    }

    /// Downloads into `part`, then renames it to `path`; gives the size. The error is the reason the log names
    /// (`file_too_large` or the kind of failure, as the TypeScript logs `cause.name`).
    async fn fetch(&self, job: &Job, part: &Path, path: &Path) -> Result<u64, String> {
        let bytes = self.media.download_media(&job.media, ATTACHMENT_FILE_BYTES).await.map_err(|error| {
            if error == "file_too_large" { error } else { "Error".to_string() }
        })?;
        let (folder, part, path) = (self.folder.clone(), part.to_path_buf(), path.to_path_buf());
        tokio::task::spawn_blocking(move || -> std::io::Result<u64> {
            create_private_dir(&folder)?;
            write_private(&part, &bytes)?;
            std::fs::rename(&part, &path)?;
            Ok(std::fs::metadata(&path)?.len())
        })
        .await
        .map_err(|_| "Error".to_string())?
        .map_err(|_| "Error".to_string())
    }

    /// `#owns`: a path inside the folder (not the folder itself).
    fn owns(&self, path: &Path) -> bool {
        let resolved = resolve(path);
        resolved != self.folder && resolved.starts_with(&self.folder)
    }

    fn delete(&self, path: &Path) {
        if !self.owns(path) {
            return;
        }
        if let Err(error) = std::fs::remove_file(path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(cause = %error.kind(), "A saved WhatsApp file could not be deleted.");
        }
    }
}

/// `mkdirSync(folder, { recursive: true, mode: 0o700 })`.
pub(crate) fn create_private_dir(folder: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(folder)
}

/// Writes a new file readable by the user only (`createWriteStream(path, { mode: 0o600 })`; like the stream, without
/// an fsync, which is a full disk flush on macOS).
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)
}

/// `path.resolve`: absolute, with `.` and `..` worked out (no symlinks are read).
pub(crate) fn resolve(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `savedName`: a hash of the file id, then the name with unsafe characters as `_` (its last 100 UTF-16 units).
pub fn saved_name(file: &InboundFile) -> String {
    static UNSAFE: OnceLock<regex::Regex> = OnceLock::new();
    let unsafe_chars = UNSAFE.get_or_init(|| regex::Regex::new(r"[^\p{L}\p{N}._-]+").expect("a valid pattern"));
    let hash = hex::encode(Sha256::digest(file.id.as_bytes()));
    let replaced = unsafe_chars.replace_all(&file.name, "_");
    let name = last_utf16_units(replaced.trim_start_matches(['.', '_']), 100);
    format!("{}-{}", &hash[..16], if name.is_empty() { "file" } else { name })
}

/// `text.slice(-count)` in UTF-16 units (a pair cut in half is left out).
fn last_utf16_units(text: &str, count: usize) -> &str {
    let mut excess = utf16_len(text).saturating_sub(count);
    for (index, c) in text.char_indices() {
        if excess == 0 {
            return &text[index..];
        }
        excess = excess.saturating_sub(c.len_utf16());
    }
    if excess == 0 { "" } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codebot_messaging::history::MemoryHistoryStore;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Bytes(Vec<u8>, AtomicUsize);

    #[async_trait]
    impl MediaSource for Bytes {
        async fn download_media(&self, _message: &WaMessage, max_bytes: u64) -> Result<Vec<u8>, String> {
            self.1.fetch_add(1, Ordering::SeqCst);
            if self.0.len() as u64 > max_bytes {
                return Err("file_too_large".into());
            }
            Ok(self.0.clone())
        }
    }

    fn file(id: &str, name: &str, size: u64) -> InboundFile {
        InboundFile {
            id: id.into(),
            name: name.into(),
            mime_type: "image/jpeg".into(),
            size,
            url: id.into(),
            path: None,
        }
    }

    #[test]
    fn saved_names() {
        let named = saved_name(&file("c@s.whatsapp.net|M1", "../my photo (1).jpg", 1));
        assert_eq!(named.len(), 16 + 1 + "my_photo_1_.jpg".len());
        assert!(named.ends_with("-my_photo_1_.jpg"), "{named}");
        assert!(saved_name(&file("x|y", "...", 1)).ends_with("-file"));
        assert!(saved_name(&file("x|y", "Résumé €.pdf", 1)).ends_with("-Résumé_.pdf"));
        let long = format!("{}.txt", "a".repeat(200));
        assert_eq!(saved_name(&file("x|y", &long, 1)).len(), 16 + 1 + 100);
    }

    #[tokio::test]
    async fn saves_downloads_and_forgets_files() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn MessagingHistoryStore> = Arc::new(MemoryHistoryStore::new());
        let media = Arc::new(Bytes(b"image bytes".to_vec(), AtomicUsize::new(0)));
        let archive = WhatsAppArchive::new(
            WhatsAppHistory { connection_id: "C1".into(), store: Arc::clone(&store) },
            &dir.path().join("files").join("C1"),
            Arc::clone(&media) as Arc<dyn MediaSource>,
        );
        let photo = file("c@s.whatsapp.net|M1", "image-M1.jpg", 11);
        let entry = ContextEntry {
            id: "M1".into(),
            author_name: "Ann".into(),
            text: "image-M1.jpg".into(),
            sent_at: "2024-01-01T00:00:00.000Z".into(),
            files: Some(vec![photo.clone()]),
        };
        archive.save("c@s.whatsapp.net", "dm", "1", &entry, Some(WaMessage::default()));
        // `savedFile` starts the queued download itself (the queue does not run in this test).
        let path = archive.saved_file(&photo).await.expect("saved");
        assert_eq!(std::fs::read(&path).unwrap(), b"image bytes");
        assert!(path.starts_with(dir.path().join("files").join("C1").to_str().unwrap()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // A second save of the same message is not new: nothing is queued again.
        archive.save("c@s.whatsapp.net", "dm", "1", &entry, Some(WaMessage::default()));
        assert_eq!(archive.saved_file(&photo).await.as_deref(), Some(path.as_str()));
        assert_eq!(media.1.load(Ordering::SeqCst), 1);
        assert_eq!(archive.recent("c@s.whatsapp.net", None, 10, &HistoryFilter::default()).len(), 1);
        archive.forget("c@s.whatsapp.net", "M1", "1");
        assert!(!Path::new(&path).exists(), "the saved file went with the message");
        assert!(archive.recent("c@s.whatsapp.net", None, 10, &HistoryFilter::default()).is_empty());
    }

    #[tokio::test]
    async fn the_queue_downloads_in_order_and_stops_on_close() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn MessagingHistoryStore> = Arc::new(MemoryHistoryStore::new());
        let media = Arc::new(Bytes(b"x".to_vec(), AtomicUsize::new(0)));
        let archive = WhatsAppArchive::new(
            WhatsAppHistory { connection_id: "C1".into(), store },
            &dir.path().join("f"),
            Arc::clone(&media) as Arc<dyn MediaSource>,
        );
        let cancel = CancellationToken::new();
        let worker = tokio::spawn(Arc::clone(&archive).run(cancel.clone()));
        for index in 0..3 {
            let photo = file(&format!("c|M{index}"), "a.jpg", 1);
            let entry = ContextEntry {
                id: format!("M{index}"),
                author_name: "A".into(),
                text: String::new(),
                sent_at: "2024-01-01T00:00:00.000Z".into(),
                files: Some(vec![photo]),
            };
            archive.save("c", "dm", "1", &entry, Some(WaMessage::default()));
        }
        // A generous deadline: the downloads go through the blocking pool, which a busy machine can hold up.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline {
            if media.1.load(Ordering::SeqCst) == 3 && archive.lock().pending.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(media.1.load(Ordering::SeqCst), 3);
        assert!(archive.lock().pending.is_empty());
        archive.close();
        tokio::time::timeout(Duration::from_secs(5), worker).await.expect("the worker ends").unwrap();
        // Too large files are not queued.
        let big = file("c|M9", "big.bin", ATTACHMENT_FILE_BYTES + 1);
        let entry = ContextEntry {
            id: "M9".into(),
            author_name: "A".into(),
            text: String::new(),
            sent_at: "2024-01-01T00:00:00.000Z".into(),
            files: Some(vec![big]),
        };
        archive.save("c", "dm", "1", &entry, Some(WaMessage::default()));
        assert!(archive.lock().pending.is_empty());
    }
}
