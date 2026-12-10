//! A verified, resumable copy of a set of files from one folder to another.
//!
//! Each file goes to a hidden part file beside its target, is synced, and only then renamed to its name; the
//! SHA-256 of the source and of the written copy must match. The journal records each verified file (in batches,
//! synced), so a run that stops at any point (crash, power loss, kill) goes on where it stopped: a verified file is
//! checked again by size and hash of the copy, a part file is removed and copied again. The source is only read.
//!
//! `std::fs::copy` clones the file on APFS (macOS) and uses `copy_file_range` on Linux (a reflink on Btrfs and XFS),
//! so a copy of a large database costs no disk space there until one side changes.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::fsutil::{RelPath, sha256_file, sync_dir};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlannedFile {
    pub rel: RelPath,
    pub size: u64,
    /// A symbolic link (Unix): the link is made again with the same target, not followed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CopiedFile {
    pub size: u64,
    pub sha256: String,
    /// The source's modification time when it was copied (nanoseconds since 1970), to see a later change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_modified: Option<i64>,
}

/// Where a copy job stands; kept in the journal.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CopyState {
    pub planned: Vec<PlannedFile>,
    pub done: BTreeMap<RelPath, CopiedFile>,
    pub failed: BTreeMap<RelPath, String>,
}

impl CopyState {
    pub fn planned_bytes(&self) -> u64 {
        self.planned.iter().map(|f| f.size).sum()
    }
    pub fn is_complete(&self) -> bool {
        self.planned.iter().all(|f| self.done.contains_key(&f.rel) || self.failed.contains_key(&f.rel))
    }
}

/// Lists the files below `root` that `include` keeps (it sees each path and whether it is a folder; a folder it
/// refuses is not entered). Sockets and other special files are skipped.
pub fn plan(root: &Path, include: &dyn Fn(&RelPath, bool) -> bool) -> std::io::Result<(Vec<PlannedFile>, Vec<String>)> {
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    let mut stack: Vec<(PathBuf, Vec<std::ffi::OsString>)> = vec![(root.to_path_buf(), Vec::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let mut parts = prefix.clone();
            parts.push(entry.file_name());
            let rel = RelPath::from_components(parts.iter().map(std::ffi::OsString::as_os_str));
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                if !include(&rel, false) {
                    continue;
                }
                let target = std::fs::read_link(entry.path())?;
                match target.to_str() {
                    Some(text) if cfg!(unix) => out.push(PlannedFile { rel, size: 0, link: Some(text.to_owned()) }),
                    _ => skipped.push(format!("{}: a link that cannot be copied here", rel.as_str())),
                }
            } else if kind.is_dir() {
                if include(&rel, true) {
                    stack.push((entry.path(), parts));
                }
            } else if kind.is_file() {
                if include(&rel, false) {
                    out.push(PlannedFile { rel, size: entry.metadata()?.len(), link: None });
                }
            } else if include(&rel, false) {
                skipped.push(format!("{}: not a regular file", rel.as_str()));
            }
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok((out, skipped))
}

/// What the copy loop tells its owner.
pub trait CopyObserver {
    /// Called after each verified file with the state so far; `Err` stops the copy (used to save the journal and,
    /// in tests, to stop at a chosen point).
    fn verified(&mut self, state: &CopyState, rel: &RelPath) -> Result<(), String>;
}

const PART_SUFFIX: &str = ".cbmigrate-part";

fn part_path(target: &Path) -> PathBuf {
    let mut name = std::ffi::OsString::from(".");
    name.push(target.file_name().unwrap_or_default());
    name.push(PART_SUFFIX);
    target.with_file_name(name)
}

/// Copies every planned file that is not done yet. Returns `Err` only when the observer stops the run or the target
/// folder cannot be written at all; a file that cannot be copied is put in `failed` and the run goes on.
pub fn run(source: &Path, target: &Path, state: &mut CopyState, observer: &mut dyn CopyObserver) -> Result<(), String> {
    std::fs::create_dir_all(target).map_err(|e| format!("cannot make {}: {e}", target.display()))?;
    let planned = state.planned.clone();
    for file in &planned {
        if state.failed.contains_key(&file.rel) {
            continue;
        }
        if let Some(done) = state.done.get(&file.rel) {
            if still_valid(source, target, file, done) {
                continue;
            }
            state.done.remove(&file.rel);
        }
        match copy_one(source, target, file) {
            Ok(copied) => {
                state.done.insert(file.rel.clone(), copied);
                observer.verified(state, &file.rel)?;
            }
            Err(problem) => {
                state.failed.insert(file.rel.clone(), problem);
            }
        }
    }
    Ok(())
}

/// A copy stays valid while the source has the same size and time and the copy the same hash.
fn still_valid(source: &Path, target: &Path, file: &PlannedFile, done: &CopiedFile) -> bool {
    let path = file.rel.join_to(target);
    if let Some(link) = &file.link {
        return std::fs::read_link(&path).is_ok_and(|t| t.to_str() == Some(link.as_str()));
    }
    let Ok(meta) = std::fs::metadata(file.rel.join_to(source)) else { return false };
    if meta.len() != done.size || modified_ns(&meta) != done.source_modified {
        return false;
    }
    matches!(sha256_file(&path), Ok((size, hash)) if size == done.size && hash == done.sha256)
}

/// The modification time in nanoseconds since 1970 (None when the system has none).
pub fn modified_ns(meta: &std::fs::Metadata) -> Option<i64> {
    let time = meta.modified().ok()?;
    let nanos = match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos()).ok()?,
        Err(before) => -i64::try_from(before.duration().as_nanos()).ok()?,
    };
    Some(nanos)
}

/// Copies one file (or link) with the part file, sync, hash check and rename.
pub fn copy_one(source: &Path, target: &Path, file: &PlannedFile) -> Result<CopiedFile, String> {
    let from = file.rel.join_to(source);
    let to = file.rel.join_to(target);
    let dir = to.parent().ok_or("no parent folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make the folder: {e}"))?;
    if let Some(link) = &file.link {
        return copy_link(link, &to);
    }
    let part = part_path(&to);
    let _ = std::fs::remove_file(&part);
    let mut last = String::new();
    for _ in 0..2 {
        let modified = std::fs::metadata(&from).map_err(|e| format!("cannot read the source: {e}"))?;
        let modified = modified_ns(&modified);
        let (source_size, source_hash) = sha256_file(&from).map_err(|e| format!("cannot read the source: {e}"))?;
        if let Err(error) = std::fs::copy(&from, &part) {
            let _ = std::fs::remove_file(&part);
            return Err(format!("cannot copy: {error}"));
        }
        if let Err(error) = sync_file(&part) {
            let _ = std::fs::remove_file(&part);
            return Err(format!("cannot sync the copy: {error}"));
        }
        let (copy_size, copy_hash) = sha256_file(&part).map_err(|e| format!("cannot read the copy: {e}"))?;
        if copy_size == source_size && copy_hash == source_hash {
            std::fs::rename(&part, &to).map_err(|e| format!("cannot rename the copy: {e}"))?;
            sync_dir(dir).map_err(|e| format!("cannot sync the folder: {e}"))?;
            return Ok(CopiedFile { size: copy_size, sha256: copy_hash, source_modified: modified });
        }
        last = format!("the copy differs from the source ({copy_size} of {source_size} bytes)");
        let _ = std::fs::remove_file(&part);
    }
    Err(last)
}

/// Syncs a file's data to disk. Unix syncs through a read handle (the copy keeps the source's mode, which may be
/// read only); Windows needs write access and gives up quietly on a read-only file (the rename stays atomic).
fn sync_file(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(path)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        match std::fs::OpenOptions::new().write(true).open(path) {
            Ok(file) => file.sync_all(),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => Ok(()),
            Err(error) => Err(error),
        }
    }
}

#[cfg(unix)]
fn copy_link(link: &str, to: &Path) -> Result<CopiedFile, String> {
    let _ = std::fs::remove_file(to);
    std::os::unix::fs::symlink(link, to).map_err(|e| format!("cannot make the link: {e}"))?;
    Ok(CopiedFile { size: 0, sha256: crate::fsutil::sha256_bytes(link.as_bytes()), source_modified: None })
}

#[cfg(not(unix))]
fn copy_link(_link: &str, _to: &Path) -> Result<CopiedFile, String> {
    Err("links are not copied on this system".to_owned())
}

/// Removes part files that a stopped run left in the target (they are the migration's own files).
pub fn remove_parts(target: &Path) -> usize {
    let mut removed = 0;
    let mut stack = vec![target.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(_) if entry.file_name().to_string_lossy().ends_with(PART_SUFFIX) => {
                    if std::fs::remove_file(&path).is_ok() {
                        removed += 1;
                    }
                }
                _ => {}
            }
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Recorder {
        stop_after: Option<usize>,
        seen: usize,
    }

    impl CopyObserver for Recorder {
        fn verified(&mut self, _state: &CopyState, _rel: &RelPath) -> Result<(), String> {
            self.seen += 1;
            if self.stop_after == Some(self.seen) { Err("stopped".to_owned()) } else { Ok(()) }
        }
    }

    fn tree(root: &Path) {
        for (name, body) in [("a.json", "{}"), ("dir/b.bin", "bbbb"), ("dir/ünï 😀.txt", "u"), ("skip/x", "x"), ("dir/deep/c", "c")] {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
    }

    #[test]
    fn copies_verifies_and_resumes_after_a_stop() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        tree(source.path());
        let (planned, skipped) = plan(source.path(), &|rel, _| rel.first() != "skip").unwrap();
        assert!(skipped.is_empty());
        assert_eq!(planned.len(), 4);
        let mut state = CopyState { planned, ..CopyState::default() };
        let mut stopper = Recorder { stop_after: Some(2), seen: 0 };
        assert!(run(source.path(), target.path(), &mut state, &mut stopper).is_err());
        assert_eq!(state.done.len(), 2);
        std::fs::write(target.path().join("dir").join(format!(".b.bin{PART_SUFFIX}")), "half").unwrap();
        assert_eq!(remove_parts(target.path()), 1);
        let mut rest = Recorder { stop_after: None, seen: 0 };
        run(source.path(), target.path(), &mut state, &mut rest).unwrap();
        assert!(state.is_complete());
        assert!(state.failed.is_empty());
        assert_eq!(rest.seen, 2);
        assert_eq!(std::fs::read_to_string(target.path().join("dir/ünï 😀.txt")).unwrap(), "u");
        assert!(!target.path().join("skip").exists());
    }

    #[test]
    fn a_changed_copy_is_made_again() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        tree(source.path());
        let (planned, _) = plan(source.path(), &|_, _| true).unwrap();
        let mut state = CopyState { planned, ..CopyState::default() };
        let mut observer = Recorder { stop_after: None, seen: 0 };
        run(source.path(), target.path(), &mut state, &mut observer).unwrap();
        std::fs::write(target.path().join("a.json"), "tampered").unwrap();
        let mut again = Recorder { stop_after: None, seen: 0 };
        run(source.path(), target.path(), &mut state, &mut again).unwrap();
        assert_eq!(again.seen, 1);
        assert_eq!(std::fs::read_to_string(target.path().join("a.json")).unwrap(), "{}");
        std::fs::write(source.path().join("dir/b.bin"), "BBBB").unwrap();
        let file = std::fs::File::options().write(true).open(source.path().join("dir/b.bin")).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000)).unwrap();
        drop(file);
        let mut changed = Recorder { stop_after: None, seen: 0 };
        run(source.path(), target.path(), &mut state, &mut changed).unwrap();
        assert_eq!(changed.seen, 1);
        assert_eq!(std::fs::read_to_string(target.path().join("dir/b.bin")).unwrap(), "BBBB");
    }

    #[cfg(unix)]
    #[test]
    fn links_are_copied_as_links_and_unreadable_files_fail_alone() {
        use std::os::unix::fs::PermissionsExt;
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        tree(source.path());
        std::os::unix::fs::symlink("dir/b.bin", source.path().join("alias")).unwrap();
        let locked = source.path().join("locked.json");
        std::fs::write(&locked, "secret").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let (planned, _) = plan(source.path(), &|_, _| true).unwrap();
        let mut state = CopyState { planned, ..CopyState::default() };
        let mut observer = Recorder { stop_after: None, seen: 0 };
        run(source.path(), target.path(), &mut state, &mut observer).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read_link(target.path().join("alias")).unwrap(), Path::new("dir/b.bin"));
        let running_as_root = nix::unistd::Uid::effective().is_root();
        if !running_as_root {
            assert_eq!(state.failed.len(), 1, "{:?}", state.failed);
            assert!(state.failed.contains_key(&RelPath("locked.json".into())));
        }
        assert!(state.is_complete());
    }
}
