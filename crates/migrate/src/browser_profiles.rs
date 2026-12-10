//! The in-app browser's data in the Electron app: Chromium partitions below `userData/Partitions/` (shared
//! `codebot-browser`, per profile `codebot-browser-profile-<id>`, per agent `codebot-browser-agent-<key>`), each a
//! Chromium profile with cookies (sign-ins), localStorage, IndexedDB and caches. The Rust browser drives its own
//! Chrome profile (`codebot-rust-browser`), so these stay where they are (untouched, for a rollback), and the
//! migration lists them. [`import_cookies`] gives the browser owner the cookies of one partition, opened in memory,
//! to set in the new profile (CDP `Network.setCookies`); the report holds counts only, never a value.
use std::path::{Path, PathBuf};

use codebot_os::safe_storage::OsCryptKeys;

use crate::chromium::{cookies, local_storage};

pub const PARTITIONS_DIR: &str = "Partitions";
pub const SHARED_PARTITION: &str = "codebot-browser";
pub const PROFILE_PREFIX: &str = "codebot-browser-profile-";
pub const AGENT_PREFIX: &str = "codebot-browser-agent-";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "key", rename_all = "kebab-case")]
pub enum PartitionKind {
    Shared,
    Profile(String),
    Agent(String),
    Other(String),
}

impl PartitionKind {
    pub fn of(folder: &str) -> Self {
        if folder == SHARED_PARTITION {
            Self::Shared
        } else if let Some(id) = folder.strip_prefix(PROFILE_PREFIX) {
            Self::Profile(id.to_owned())
        } else if let Some(key) = folder.strip_prefix(AGENT_PREFIX) {
            Self::Agent(key.to_owned())
        } else {
            Self::Other(folder.to_owned())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PartitionSummary {
    pub folder: String,
    pub kind: PartitionKind,
    pub bytes: u64,
    pub cookie_rows: u32,
    /// Cookies that open with the reused key (None: not tried, no key).
    pub cookies_opened: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cookie_failures: Vec<(String, u32)>,
    /// localStorage: item count per origin.
    pub local_storage_origins: Vec<(String, u32)>,
    pub indexeddb_origins: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

/// The partition folders of a data folder (by name).
pub fn partitions(user_data: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(user_data.join(PARTITIONS_DIR)) else { return Vec::new() };
    let mut out: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    out.sort();
    out
}

/// Summaries of all partitions. `keys` None: cookies are counted, not opened.
pub fn summarize(user_data: &Path, scratch: &Path, keys: Option<&OsCryptKeys>) -> Vec<PartitionSummary> {
    partitions(user_data)
        .into_iter()
        .map(|(folder, path)| {
            let mut summary = PartitionSummary {
                kind: PartitionKind::of(&folder),
                folder,
                bytes: folder_bytes(&path),
                cookie_rows: 0,
                cookies_opened: None,
                cookie_failures: Vec::new(),
                local_storage_origins: Vec::new(),
                indexeddb_origins: 0,
                problems: Vec::new(),
            };
            if let Some(db) = cookies::database_path(&path) {
                match cookies::read(&db, scratch, keys) {
                    Ok(read) => {
                        summary.cookie_rows = read.rows;
                        summary.cookies_opened = keys.map(|_| u32::try_from(read.cookies.len()).unwrap_or(u32::MAX));
                        summary.cookie_failures = read.failed;
                    }
                    Err(problem) => summary.problems.push(format!("cookies: {problem}")),
                }
            }
            match local_storage::read(&path.join("Local Storage").join("leveldb")) {
                Ok(read) => {
                    summary.problems.extend(read.problems.iter().map(|p| format!("localStorage: {p}")));
                    summary.local_storage_origins =
                        read.origins.iter().map(|(o, items)| (o.clone(), u32::try_from(items.len()).unwrap_or(u32::MAX))).collect();
                }
                Err(error) => summary.problems.push(format!("localStorage: {error}")),
            }
            summary.indexeddb_origins = std::fs::read_dir(path.join("IndexedDB"))
                .map(|e| e.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".indexeddb.leveldb")).count())
                .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX));
            summary
        })
        .collect()
}

/// The cookies of one partition, opened with the reused OSCrypt key, for the browser owner to set in its own
/// profile. Values stay in memory; the caller must not log them.
pub fn import_cookies(user_data: &Path, folder: &str, scratch: &Path, keys: &OsCryptKeys) -> Result<cookies::CookieRead, String> {
    if folder.contains(['/', '\\']) || folder == ".." || folder == "." {
        return Err("bad partition name".to_owned());
    }
    let profile = user_data.join(PARTITIONS_DIR).join(folder);
    let db = cookies::database_path(&profile).ok_or("this partition has no cookie database")?;
    cookies::read(&db, scratch, Some(keys))
}

fn folder_bytes(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(entry.path()),
                Ok(kind) if kind.is_file() => total += entry.metadata().map_or(0, |m| m.len()),
                _ => {}
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partition_kinds() {
        assert_eq!(PartitionKind::of("codebot-browser"), PartitionKind::Shared);
        assert_eq!(PartitionKind::of("codebot-browser-profile-work"), PartitionKind::Profile("work".into()));
        assert_eq!(PartitionKind::of("codebot-browser-agent-a1"), PartitionKind::Agent("a1".into()));
        assert_eq!(PartitionKind::of("something"), PartitionKind::Other("something".into()));
    }

    #[test]
    fn a_missing_partitions_folder_is_empty_and_bad_names_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert!(summarize(dir.path(), &dir.path().join("s"), None).is_empty());
        let keys = codebot_os::safe_storage::test_keys(codebot_os::safe_storage::Platform::Mac, "x");
        assert!(import_cookies(dir.path(), "../x", &dir.path().join("s"), &keys).is_err());
        assert!(import_cookies(dir.path(), "codebot-browser", &dir.path().join("s"), &keys).is_err());
    }
}
