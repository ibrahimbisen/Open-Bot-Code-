//! A port of `src/main/live-pages/live-page-preview-cache.ts`: the drawn previews, encrypted, one folder per account.
use super::previews::Preview;
use crate::store::SharedCipher;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

const MAX_FILES: usize = 200;
const MAX_BYTES: u64 = 20_000_000;
const MAX_FILE_BYTES: u64 = 600_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewKey {
    pub account: String,
    pub file: String,
    pub version: String,
}

fn hash(value: &str) -> String {
    let mut text = hex::encode(Sha256::digest(value.as_bytes()));
    text.truncate(32);
    text
}

fn file_name(key: &PreviewKey) -> String {
    format!("{}.{}.json", hash(&key.file), hash(&key.version))
}

/// `name.slice(0, name.indexOf("."))`: without a dot, JavaScript cuts the last UTF-16 unit.
fn page_part(name: &str) -> String {
    match name.find('.') {
        Some(at) => name[..at].to_owned(),
        None => {
            let mut units: Vec<u16> = name.encode_utf16().collect();
            units.pop();
            String::from_utf16_lossy(&units)
        }
    }
}

pub struct PreviewCache {
    root: PathBuf,
    cipher: SharedCipher,
    max_files: usize,
    max_bytes: u64,
    changes: tokio::sync::Mutex<()>,
    epoch: AtomicU64,
}

fn millis(time: SystemTime) -> f64 {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(since) => since.as_secs_f64() * 1000.0,
        Err(before) => -before.duration().as_secs_f64() * 1000.0,
    }
}

async fn names(directory: &Path) -> std::io::Result<Vec<String>> {
    let mut entries = tokio::fs::read_dir(directory).await?;
    let mut names = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    Ok(names)
}

async fn remove(path: &Path) -> std::io::Result<()> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) if meta.is_dir() => tokio::fs::remove_dir_all(path).await,
        Ok(_) => tokio::fs::remove_file(path).await,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
async fn make_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = tokio::fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    builder.create(path).await
}

#[cfg(not(unix))]
async fn make_private_dir(path: &Path) -> std::io::Result<()> {
    tokio::fs::create_dir_all(path).await
}

#[cfg(unix)]
async fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut file = tokio::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path).await?;
    file.write_all(bytes).await?;
    file.flush().await
}

#[cfg(not(unix))]
async fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    tokio::fs::write(path, bytes).await
}

impl PreviewCache {
    pub fn new(root: PathBuf, cipher: SharedCipher) -> Self {
        Self::with_limits(root, cipher, MAX_FILES, MAX_BYTES)
    }

    pub fn with_limits(root: PathBuf, cipher: SharedCipher, max_files: usize, max_bytes: u64) -> Self {
        Self { root, cipher, max_files, max_bytes, changes: tokio::sync::Mutex::new(()), epoch: AtomicU64::new(0) }
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub async fn read(&self, key: &PreviewKey) -> Option<Preview> {
        let path = self.root.join(hash(&key.account)).join(file_name(key));
        if tokio::fs::metadata(&path).await.ok()?.len() > MAX_FILE_BYTES {
            return None;
        }
        let sealed = tokio::fs::read(&path).await.ok()?;
        let text = self.cipher.decrypt(&sealed).ok()?;
        let preview = Preview::parse(&serde_json::from_str(&text).ok()?)?;
        let now = std::fs::FileTimes::new().set_accessed(SystemTime::now()).set_modified(SystemTime::now());
        let _ = tokio::task::spawn_blocking(move || std::fs::File::options().write(true).open(&path)?.set_times(now)).await;
        Some(preview)
    }

    pub async fn write(&self, key: &PreviewKey, preview: &Preview, epoch: u64) {
        let _changes = self.changes.lock().await;
        if epoch != self.epoch() {
            return;
        }
        let _ = self.write_now(key, preview).await;
    }

    async fn write_now(&self, key: &PreviewKey, preview: &Preview) -> std::io::Result<()> {
        let content = self.cipher.encrypt(&preview.json().to_string()).map_err(|error| std::io::Error::other(error.to_string()))?;
        let account = hash(&key.account);
        let directory = self.root.join(&account);
        make_private_dir(&directory).await?;
        self.remove_other_accounts(&account).await?;
        let name = file_name(key);
        let temporary = directory.join(format!("{}.tmp", uuid::Uuid::new_v4()));
        let written = async {
            write_private(&temporary, &content).await?;
            tokio::fs::rename(&temporary, directory.join(&name)).await
        }
        .await;
        let removed = remove(&temporary).await;
        written?;
        removed?;
        self.prune(&directory, &name).await
    }

    pub async fn retain(&self, account: &str, files: &[String], epoch: u64) {
        let _changes = self.changes.lock().await;
        if epoch != self.epoch() {
            return;
        }
        let _ = self.retain_now(account, files).await;
    }

    async fn retain_now(&self, account: &str, files: &[String]) -> std::io::Result<()> {
        let directory = hash(account);
        self.remove_other_accounts(&directory).await?;
        let kept: HashSet<String> = files.iter().map(|file| hash(file)).collect();
        let folder = self.root.join(&directory);
        for name in names(&folder).await? {
            if !kept.contains(&page_part(&name)) {
                remove(&folder.join(&name)).await?;
            }
        }
        Ok(())
    }

    pub async fn clear(&self) {
        self.next_epoch();
        self.remove_all().await;
    }

    /// The first, synchronous step of Electron's `clear()`: writes of older epochs are dropped from now on.
    pub fn next_epoch(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// The second step of `clear()`: the folder goes, after the running change.
    pub async fn remove_all(&self) {
        let _changes = self.changes.lock().await;
        let _ = remove(&self.root).await;
    }

    async fn remove_other_accounts(&self, account: &str) -> std::io::Result<()> {
        for entry in names(&self.root).await? {
            if entry != account {
                remove(&self.root.join(&entry)).await?;
            }
        }
        Ok(())
    }

    async fn prune(&self, directory: &Path, newest: &str) -> std::io::Result<()> {
        let same_page = &newest[..newest.find('.').map_or(0, |at| at + 1)];
        let mut files: Vec<(String, u64, f64)> = Vec::new();
        for name in names(directory).await? {
            if name != newest && (name.starts_with(same_page) || !name.ends_with(".json")) {
                remove(&directory.join(&name)).await?;
                continue;
            }
            let meta = tokio::fs::metadata(directory.join(&name)).await?;
            let time = if name == newest { f64::INFINITY } else { meta.modified().map_or(0.0, millis) };
            files.push((name, meta.len(), time));
        }
        files.sort_by(|left, right| right.2.partial_cmp(&left.2).unwrap_or(std::cmp::Ordering::Equal));
        let mut bytes = 0;
        for (index, (name, size, _)) in files.iter().enumerate() {
            bytes += size;
            if index > 0 && (index >= self.max_files || bytes > self.max_bytes) {
                remove(&directory.join(name)).await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::excerpt::Line;
    use codebot_services::{Cipher, FakeCipher};
    use std::sync::Arc;

    fn key(file: &str, version: &str) -> PreviewKey {
        PreviewKey { account: "[\"https://cloud\",\"me\"]".into(), file: file.into(), version: version.into() }
    }

    fn cache(root: &Path, max_files: usize) -> PreviewCache {
        PreviewCache::with_limits(root.join("previews"), Arc::new(FakeCipher { persist: true }), max_files, MAX_BYTES)
    }

    fn text(value: &str) -> Preview {
        Preview::Text(vec![Line { kind: "text", text: value.into() }])
    }

    #[tokio::test]
    async fn previews_are_kept_per_version_and_only_the_newest_of_a_page_stays() {
        let folder = tempfile::tempdir().unwrap();
        let cache = cache(folder.path(), 200);
        cache.write(&key("a", "1"), &text("one"), 0).await;
        assert_eq!(cache.read(&key("a", "1")).await, Some(text("one")));
        cache.write(&key("a", "2"), &text("two"), 0).await;
        assert_eq!(cache.read(&key("a", "1")).await, None);
        assert_eq!(cache.read(&key("a", "2")).await, Some(text("two")));
        let directory = folder.path().join("previews").join(hash(&key("a", "1").account));
        assert_eq!(names(&directory).await.unwrap(), vec![file_name(&key("a", "2"))]);
    }

    #[tokio::test]
    async fn a_stale_epoch_does_not_write_and_clear_removes_everything() {
        let folder = tempfile::tempdir().unwrap();
        let cache = cache(folder.path(), 200);
        cache.write(&key("a", "1"), &text("one"), 0).await;
        cache.clear().await;
        assert!(!folder.path().join("previews").exists());
        cache.write(&key("a", "1"), &text("one"), 0).await;
        assert_eq!(cache.read(&key("a", "1")).await, None);
        cache.write(&key("a", "1"), &text("one"), 1).await;
        assert_eq!(cache.read(&key("a", "1")).await, Some(text("one")));
    }

    #[tokio::test]
    async fn retain_drops_pages_that_are_gone_and_other_accounts() {
        let folder = tempfile::tempdir().unwrap();
        let cache = cache(folder.path(), 200);
        let other = PreviewKey { account: "other".into(), ..key("a", "1") };
        cache.write(&other, &text("x"), 0).await;
        cache.write(&key("a", "1"), &text("a"), 0).await;
        cache.write(&key("b", "1"), &text("b"), 0).await;
        cache.retain(&key("a", "1").account, &["b".to_owned()], 0).await;
        assert_eq!(cache.read(&key("a", "1")).await, None);
        assert_eq!(cache.read(&key("b", "1")).await, Some(text("b")));
        assert_eq!(names(&folder.path().join("previews")).await.unwrap(), vec![hash(&key("a", "1").account)]);
    }

    #[tokio::test]
    async fn the_file_count_is_limited() {
        let folder = tempfile::tempdir().unwrap();
        let cache = cache(folder.path(), 2);
        for page in ["a", "b", "c"] {
            cache.write(&key(page, "1"), &text(page), 0).await;
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(cache.read(&key("a", "1")).await, None);
        assert_eq!(cache.read(&key("c", "1")).await, Some(text("c")));
    }

    #[tokio::test]
    async fn unreadable_or_invalid_files_read_as_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let cache = cache(folder.path(), 200);
        let directory = folder.path().join("previews").join(hash(&key("a", "1").account));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join(file_name(&key("a", "1"))), b"plain").unwrap();
        assert_eq!(cache.read(&key("a", "1")).await, None);
        let sealed = FakeCipher { persist: true }.encrypt(r#"{"kind":"image","url":"https://x"}"#).unwrap();
        std::fs::write(directory.join(file_name(&key("a", "1"))), sealed).unwrap();
        assert_eq!(cache.read(&key("a", "1")).await, None);
        assert_eq!(page_part("abc"), "ab");
    }
}
