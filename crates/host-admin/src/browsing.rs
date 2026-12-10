//! The saved browsing steps of the user (`UserBrowsingLog` of src/backend/user-browsing-log.ts,
//! `<userData>/codebot-browsing-steps-v1.json`) as far as the host settings need them: `clear()`, when learning from
//! browsing is turned off (`browsingMemory.onChange`).
//!
//! [`BrowsingStepsFile`] is the default [`UserBrowsing`] of [`crate::HostAdmin`]: the app has no other Rust copy of the
//! log yet, so the file can only come from an earlier Electron app on this data folder. Its `clear` does what
//! `load()` then `clear()` do on a log that this process has not read yet: the file is read with the rules of
//! `readVersionedJsonFile` (a damaged file is set aside as `<path>.corrupt-<ms>`; a file of a newer version, or one
//! that cannot be read, sends the writes to `<path>.v1`), then the file and the write path are removed. The owner of
//! the browser log installs the real log with [`crate::HostAdmin::set_user_browsing`].
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;

use crate::files::{Text, read_text};
use crate::ports::UserBrowsing;

/// `USER_BROWSING_FILE` of application-services.ts.
pub const USER_BROWSING_FILE: &str = "codebot-browsing-steps-v1.json";
/// `USER_BROWSING_FORMAT.current`.
const CURRENT_VERSION: u64 = 1;
/// `PATH_CHARACTERS`: the longest host, path, title, role or name of a step.
const PATH_CHARACTERS: usize = 120;

/// `readOneFile` of src/backend/versioned-json-store.ts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileState {
    Missing,
    Unreadable,
    Kept,
    Loaded,
    Damaged,
}

/// `Text` of user-browsing-log.ts: a string of at most 120 UTF-16 units.
fn is_text(value: &Value) -> bool {
    value.as_str().is_some_and(|text| text.encode_utf16().count() <= PATH_CHARACTERS)
}

/// `StoredStep`: `at`, `kind` (`page` or `click`), `host` and `path`, and optional `title`, `role` and `name`. Other
/// keys are ignored.
fn is_step(step: &Value) -> bool {
    let Some(step) = step.as_object() else { return false };
    step.get("at").is_some_and(Value::is_number)
        && step.get("kind").and_then(Value::as_str).is_some_and(|kind| kind == "page" || kind == "click")
        && step.get("host").is_some_and(is_text)
        && step.get("path").is_some_and(is_text)
        && ["title", "role", "name"].iter().all(|key| step.get(*key).is_none_or(is_text))
}

/// `StoredLog` (version 1): `agents` is a list of `{ agentId, steps }`.
fn is_log(file: &serde_json::Map<String, Value>) -> bool {
    file.get("agents").and_then(Value::as_array).is_some_and(|agents| {
        agents.iter().all(|agent| {
            agent.get("agentId").is_some_and(Value::is_string)
                && agent.get("steps").and_then(Value::as_array).is_some_and(|steps| steps.iter().all(is_step))
        })
    })
}

/// `setAsideDamagedFile(path)`: renamed to `<path>.corrupt-<ms>`; a failure is ignored.
fn set_aside(path: &Path) {
    let mut aside = path.as_os_str().to_owned();
    aside.push(format!(".corrupt-{}", crate::access::now_ms()));
    let _ = std::fs::rename(path, aside);
}

/// `readOneFile(path, USER_BROWSING_FORMAT)`.
fn read_one(path: &Path) -> FileState {
    let text = match read_text(path) {
        Text::Missing => return FileState::Missing,
        Text::Failed(_) => return FileState::Unreadable,
        Text::Read(text) => text,
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let file = serde_json::from_str::<Value>(text).ok().and_then(|parsed| parsed.as_object().cloned());
    let version = file.as_ref().and_then(|file| file.get("version")).and_then(Value::as_f64);
    if version.is_some_and(|version| version > CURRENT_VERSION as f64) {
        return FileState::Kept;
    }
    if let Some(file) = &file
        && version == Some(CURRENT_VERSION as f64)
        && is_log(file)
    {
        return FileState::Loaded;
    }
    set_aside(path);
    FileState::Damaged
}

/// `versionedJsonFallbackPath(path, 1)`.
fn fallback_path(path: &Path) -> PathBuf {
    let mut fallback = path.as_os_str().to_owned();
    fallback.push(format!(".v{CURRENT_VERSION}"));
    PathBuf::from(fallback)
}

/// `UserBrowsingLog.load()` of a log not read yet: the warnings of `#read`, and the path that the log writes to.
fn load(path: &Path) -> PathBuf {
    let main = read_one(path);
    let write_path = match main {
        FileState::Kept | FileState::Unreadable => {
            let fallback = fallback_path(path);
            read_one(&fallback);
            fallback
        }
        FileState::Missing | FileState::Loaded | FileState::Damaged => path.to_path_buf(),
    };
    match main {
        FileState::Damaged => tracing::warn!(target: "user-browsing", "The browsing steps are damaged. They start empty."),
        FileState::Unreadable => tracing::warn!(target: "user-browsing", "Could not read the browsing steps."),
        FileState::Kept => {
            tracing::warn!(target: "user-browsing", "A newer version wrote the browsing steps file. It stays unchanged.");
        }
        FileState::Missing | FileState::Loaded => {}
    }
    write_path
}

/// `rm(path, { force: true })`.
fn remove(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// The browsing steps file of one data folder (see the module documentation).
pub struct BrowsingStepsFile {
    path: PathBuf,
    writes: Arc<Mutex<()>>,
}

impl BrowsingStepsFile {
    pub fn new(user_data: &Path) -> Self {
        Self { path: user_data.join(USER_BROWSING_FILE), writes: Arc::default() }
    }

    /// `load()` then `clear()`, on this thread: the steps file and its write path are removed. A failure is logged.
    pub fn clear_now(&self) {
        clear_file(&self.path, &self.writes);
    }
}

fn clear_file(path: &Path, writes: &Mutex<()>) {
    let _one_at_a_time = writes.lock().unwrap_or_else(PoisonError::into_inner);
    let write_path = load(path);
    let (main, written) = (remove(path), remove(&write_path));
    if let Err(error) = main.and(written) {
        tracing::warn!(target: "user-browsing", error = %error, "Could not delete the browsing steps.");
    }
}

impl UserBrowsing for BrowsingStepsFile {
    /// `Effect.runFork(userBrowsing.clear())`: the work runs on a blocking thread; the caller does not wait.
    fn clear(&self) {
        let (path, writes) = (self.path.clone(), Arc::clone(&self.writes));
        let work = move || clear_file(&path, &writes);
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(work)),
            Err(_) => drop(std::thread::spawn(work)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: &str = r#"{"at":1,"kind":"page","host":"example.com","path":"/a","title":"A"}"#;

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_saved_log_is_removed() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(USER_BROWSING_FILE);
        std::fs::write(&path, format!(r#"{{"version":1,"agents":[{{"agentId":"a","steps":[{STEP}]}}]}}"#)).unwrap();
        BrowsingStepsFile::new(folder.path()).clear_now();
        assert!(names(folder.path()).is_empty());
    }

    #[test]
    fn a_damaged_log_is_set_aside_first() {
        for text in [
            "{",
            "[]",
            r#"{"version":1}"#,
            r#"{"version":0,"agents":[]}"#,
            r#"{"version":1,"agents":[{"agentId":"a","steps":[{"at":1,"kind":"scroll","host":"h","path":"/"}]}]}"#,
            r#"{"version":1,"agents":[{"agentId":"a","steps":[{"at":1,"kind":"page","host":"h","path":"/","title":null}]}]}"#,
        ] {
            let folder = tempfile::tempdir().unwrap();
            std::fs::write(folder.path().join(USER_BROWSING_FILE), text).unwrap();
            BrowsingStepsFile::new(folder.path()).clear_now();
            let names = names(folder.path());
            assert_eq!(names.len(), 1, "{text}: {names:?}");
            assert!(names[0].starts_with("codebot-browsing-steps-v1.json.corrupt-"), "{text}: {names:?}");
        }
    }

    #[test]
    fn a_long_text_is_damage() {
        let long = "x".repeat(121);
        let step = format!(r#"{{"at":1,"kind":"click","host":"h","path":"/","name":"{long}"}}"#);
        let file = serde_json::from_str::<Value>(&format!(r#"{{"version":1,"agents":[{{"agentId":"a","steps":[{step}]}}]}}"#))
            .unwrap();
        assert!(!is_log(file.as_object().unwrap()));
        let short = step.replace(&long, &"é".repeat(120));
        let file = serde_json::from_str::<Value>(&format!(r#"{{"version":1,"agents":[{{"agentId":"a","steps":[{short}]}}]}}"#))
            .unwrap();
        assert!(is_log(file.as_object().unwrap()));
    }

    #[test]
    fn a_newer_file_and_its_fallback_are_both_removed() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join(USER_BROWSING_FILE), r#"{"version":2,"agents":[]}"#).unwrap();
        std::fs::write(folder.path().join("codebot-browsing-steps-v1.json.v1"), r#"{"version":1,"agents":[]}"#).unwrap();
        BrowsingStepsFile::new(folder.path()).clear_now();
        assert!(names(folder.path()).is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn clear_does_not_wait() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(USER_BROWSING_FILE);
        std::fs::write(&path, r#"{"version":1,"agents":[]}"#).unwrap();
        BrowsingStepsFile::new(folder.path()).clear();
        for _ in 0..50 {
            if !path.exists() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("the browsing steps stay on disk");
    }
}
