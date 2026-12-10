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

use crate::fsutil::{RelPath, sha256_file};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlannedFile {
    pub rel: RelPath,
    pub size: u64,
    /// A symbolic link (Unix): the link is made again with the same target, not followed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// The source's modification time when the file was planned (nanoseconds since 1970).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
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
/// refuses is not entered). Sockets and other special files are skipped. Only an unreadable `root` is an error: a
/// folder or an entry below it that cannot be read is listed in the second value and left out, so one unreadable
/// folder never stops the whole copy.
pub fn plan(root: &Path, include: &dyn Fn(&RelPath, bool) -> bool) -> std::io::Result<(Vec<PlannedFile>, Vec<String>)> {
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    let mut stack: Vec<(PathBuf, Vec<std::ffi::OsString>)> = vec![(root.to_path_buf(), Vec::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let folder = || RelPath::from_components(prefix.iter().map(std::ffi::OsString::as_os_str));
        let listing = match std::fs::read_dir(&dir) {
            Ok(listing) => listing,
            Err(error) if prefix.is_empty() => return Err(error),
            Err(error) => {
                skipped.push(format!("{}: the folder cannot be read: {error}", folder().as_str()));
                continue;
            }
        };
        let mut entries = Vec::new();
        for entry in listing {
            match entry {
                Ok(entry) => entries.push(entry),
                Err(error) => skipped.push(format!("{}: an entry cannot be read: {error}", folder().as_str())),
            }
        }
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let mut parts = prefix.clone();
            parts.push(entry.file_name());
            let rel = RelPath::from_components(parts.iter().map(std::ffi::OsString::as_os_str));
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) => {
                    skipped.push(format!("{}: {error}", rel.as_str()));
                    continue;
                }
            };
            if kind.is_dir() {
                if include(&rel, true) {
                    stack.push((entry.path(), parts));
                }
                continue;
            }
            if !include(&rel, false) {
                continue;
            }
            if !kind.is_symlink() && !kind.is_file() {
                skipped.push(format!("{}: not a regular file", rel.as_str()));
                continue;
            }
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(error) => {
                    skipped.push(format!("{}: {error}", rel.as_str()));
                    continue;
                }
            };
            if kind.is_symlink() {
                match std::fs::read_link(entry.path()).map(|t| t.to_str().map(str::to_owned)) {
                    Ok(Some(text)) if cfg!(unix) => {
                        out.push(PlannedFile { rel, size: 0, link: Some(text), modified: modified_ns(&meta) });
                    }
                    Ok(_) => skipped.push(format!("{}: a link that cannot be copied here", rel.as_str())),
                    Err(error) => skipped.push(format!("{}: {error}", rel.as_str())),
                }
            } else {
                out.push(PlannedFile { rel, size: meta.len(), link: None, modified: modified_ns(&meta) });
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
    fn verified(&mut self, state: &CopyState, rel: &RelPath) -> Result<(), Stop>;
}

/// Why a copy stopped before its end. Files copied so far stay verified in the state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The observer stopped it (its journal could not be written, or a test hook).
    Observer(String),
    /// The disk (or the user's quota) is full: copying more files cannot work.
    DiskFull(String),
    /// The target folder cannot be made.
    Target(String),
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Observer(text) | Self::DiskFull(text) | Self::Target(text) => f.write_str(text),
        }
    }
}

/// Why one file was not copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyFailure {
    pub text: String,
    /// The disk or the quota is full.
    pub disk_full: bool,
}

impl CopyFailure {
    fn new(context: &str, error: &std::io::Error) -> Self {
        Self { text: format!("{context}: {error}"), disk_full: is_disk_full(error) }
    }
    fn other(text: String) -> Self {
        Self { text, disk_full: false }
    }
}

impl std::fmt::Display for CopyFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// True for "no space left on the disk" and "disk quota exceeded" (ENOSPC, EDQUOT, `ERROR_DISK_FULL`, ...).
pub fn is_disk_full(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded)
}

const PART_SUFFIX: &str = ".cbmigrate-part";

fn part_path(target: &Path) -> PathBuf {
    let mut name = std::ffi::OsString::from(".");
    name.push(target.file_name().unwrap_or_default());
    name.push(PART_SUFFIX);
    target.with_file_name(name)
}

/// Copies every planned file that is not done yet. A file that cannot be copied is put in `failed` and the run goes
/// on; `Err` when the observer stops the run, the target folder cannot be made, or the disk is full (then copying
/// more is useless). A file copied before stays done while its source has the same size and time; `rehash_done`
/// (after a restart, when the copies may have changed since) also checks the SHA-256 of each copy again.
/// `disk_full_after` (tests) makes the copy after that many verified files fail as a full disk.
pub fn run(
    source: &Path,
    target: &Path,
    state: &mut CopyState,
    observer: &mut dyn CopyObserver,
    disk_full_after: Option<usize>,
    rehash_done: bool,
) -> Result<(), Stop> {
    std::fs::create_dir_all(target).map_err(|e| Stop::Target(format!("cannot make {}: {e}", target.display())))?;
    let planned = state.planned.clone();
    let mut copied = 0usize;
    for file in &planned {
        if state.failed.contains_key(&file.rel) {
            continue;
        }
        if let Some(done) = state.done.get(&file.rel) {
            if still_valid(source, target, file, done, rehash_done) {
                continue;
            }
            state.done.remove(&file.rel);
        }
        let result = if disk_full_after.is_some_and(|n| copied >= n) {
            Err(CopyFailure::new("cannot copy", &std::io::Error::from(std::io::ErrorKind::StorageFull)))
        } else {
            copy_one(source, target, file)
        };
        match result {
            Ok(done) => {
                copied += 1;
                state.done.insert(file.rel.clone(), done);
                observer.verified(state, &file.rel)?;
            }
            Err(failure) => {
                let full = failure.disk_full;
                state.failed.insert(file.rel.clone(), failure.text.clone());
                if full {
                    return Err(Stop::DiskFull(format!("{}: {}", file.rel.as_str(), failure.text)));
                }
            }
        }
    }
    Ok(())
}

/// The planned files whose source changed (size, time or link target) since they were copied, or that are gone.
pub fn changed_sources(source: &Path, state: &CopyState) -> Vec<RelPath> {
    let mut out = Vec::new();
    for file in &state.planned {
        let Some(done) = state.done.get(&file.rel) else { continue };
        let path = file.rel.join_to(source);
        let same = match &file.link {
            Some(link) => std::fs::read_link(&path).is_ok_and(|t| t.to_str() == Some(link.as_str())),
            None => std::fs::metadata(&path).is_ok_and(|m| m.len() == done.size && modified_ns(&m) == done.source_modified),
        };
        if !same {
            out.push(file.rel.clone());
        }
    }
    out
}

/// A copy stays valid while the source has the same size and time and (`rehash`) the copy the same hash.
fn still_valid(source: &Path, target: &Path, file: &PlannedFile, done: &CopiedFile, rehash: bool) -> bool {
    let path = file.rel.join_to(target);
    if let Some(link) = &file.link {
        return std::fs::read_link(&path).is_ok_and(|t| t.to_str() == Some(link.as_str()));
    }
    let Ok(meta) = std::fs::metadata(file.rel.join_to(source)) else { return false };
    if meta.len() != done.size || modified_ns(&meta) != done.source_modified {
        return false;
    }
    if !rehash {
        return std::fs::metadata(&path).is_ok_and(|m| m.len() == done.size);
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
pub fn copy_one(source: &Path, target: &Path, file: &PlannedFile) -> Result<CopiedFile, CopyFailure> {
    let from = file.rel.join_to(source);
    let to = file.rel.join_to(target);
    let dir = to.parent().ok_or_else(|| CopyFailure::other("no parent folder".to_owned()))?;
    std::fs::create_dir_all(dir).map_err(|e| CopyFailure::new("cannot make the folder", &e))?;
    if let Some(link) = &file.link {
        return copy_link(link, &to);
    }
    let part = part_path(&to);
    let _ = std::fs::remove_file(&part);
    let mut last = String::new();
    for _ in 0..2 {
        let modified = std::fs::metadata(&from).map_err(|e| CopyFailure::new("cannot read the source", &e))?;
        let modified = modified_ns(&modified);
        let (source_size, source_hash) = sha256_file(&from).map_err(|e| CopyFailure::new("cannot read the source", &e))?;
        if let Err(error) = std::fs::copy(&from, &part) {
            let _ = std::fs::remove_file(&part);
            return Err(CopyFailure::new("cannot copy", &error));
        }
        if let Err(error) = sync_file(&part) {
            let _ = std::fs::remove_file(&part);
            return Err(CopyFailure::new("cannot sync the copy", &error));
        }
        let (copy_size, copy_hash) = match sha256_file(&part) {
            Ok(read) => read,
            Err(error) => {
                let _ = std::fs::remove_file(&part);
                return Err(CopyFailure::new("cannot read the copy", &error));
            }
        };
        if copy_size == source_size && copy_hash == source_hash {
            if let Err(error) = replace(&part, &to) {
                let _ = std::fs::remove_file(&part);
                return Err(CopyFailure::new("cannot rename the copy", &error));
            }
            sync_folder(dir).map_err(|e| CopyFailure::new("cannot sync the folder", &e))?;
            return Ok(CopiedFile { size: copy_size, sha256: copy_hash, source_modified: modified });
        }
        last = format!("the copy differs from the source ({copy_size} of {source_size} bytes)");
        let _ = std::fs::remove_file(&part);
    }
    Err(CopyFailure::other(last))
}

/// Renames `part` over `to`. Windows refuses to replace a read-only file (a copy keeps the read-only attribute of
/// its source), so there an older copy of the migration's own is made writable first.
fn replace(part: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(part, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied && to.is_file() => {
            set_writable(to)?;
            std::fs::rename(part, to)
        }
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
#[allow(clippy::permissions_set_readonly_false)]
fn set_writable(path: &Path) -> std::io::Result<()> {
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_readonly(false);
    std::fs::set_permissions(path, permissions)
}

/// Syncs a file's data to disk. Unix syncs through a read handle (the copy keeps the source's mode, which may be
/// read only). Windows needs write access: a read-only copy is made writable for the sync and read only again.
fn sync_file(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        push_to_drive(path)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::fs::File::open(path)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        match std::fs::OpenOptions::new().write(true).open(path) {
            Ok(file) => file.sync_all(),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                let original = std::fs::metadata(path)?.permissions();
                if !original.readonly() {
                    return Err(error);
                }
                set_writable(path)?;
                let synced = std::fs::OpenOptions::new().write(true).open(path).and_then(|file| file.sync_all());
                std::fs::set_permissions(path, original)?;
                synced
            }
            Err(error) => Err(error),
        }
    }
}

fn sync_folder(dir: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        push_to_drive(dir)
    }
    #[cfg(not(target_os = "macos"))]
    {
        crate::fsutil::sync_dir(dir)
    }
}

/// Sends a file's or folder's data to the drive with a plain `fsync`. On macOS `sync_all` is `F_FULLFSYNC`, which
/// also empties the drive's cache and takes about 4 ms: two per file made a snapshot of 5 000 files take 40 s. The
/// copy needs that only once: every journal save is an `F_FULLFSYNC` ([`crate::fsutil::write_atomic`]), and a file
/// counts as verified only in a journal saved after its copy, so its data is on the disk first. A restore ends with
/// [`flush_to_disk`].
#[cfg(target_os = "macos")]
fn push_to_drive(path: &Path) -> std::io::Result<()> {
    nix::unistd::fsync(std::fs::File::open(path)?).map_err(std::io::Error::from)
}

/// Puts everything written before on the disk (on macOS `F_FULLFSYNC`, which empties the drive's cache).
pub fn flush_to_disk(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        crate::fsutil::sync_dir(dir)
    }
}

#[cfg(unix)]
fn copy_link(link: &str, to: &Path) -> Result<CopiedFile, CopyFailure> {
    let _ = std::fs::remove_file(to);
    std::os::unix::fs::symlink(link, to).map_err(|e| CopyFailure::new("cannot make the link", &e))?;
    Ok(CopiedFile { size: 0, sha256: crate::fsutil::sha256_bytes(link.as_bytes()), source_modified: None })
}

#[cfg(not(unix))]
fn copy_link(_link: &str, _to: &Path) -> Result<CopiedFile, CopyFailure> {
    Err(CopyFailure::other("links are not copied on this system".to_owned()))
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
                Ok(_) if entry.file_name().to_string_lossy().ends_with(PART_SUFFIX) && std::fs::remove_file(&path).is_ok() => {
                    removed += 1;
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
        fn verified(&mut self, _state: &CopyState, _rel: &RelPath) -> Result<(), Stop> {
            self.seen += 1;
            if self.stop_after == Some(self.seen) { Err(Stop::Observer("stopped".to_owned())) } else { Ok(()) }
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
        assert!(run(source.path(), target.path(), &mut state, &mut stopper, None, true).is_err());
        assert_eq!(state.done.len(), 2);
        std::fs::write(target.path().join("dir").join(format!(".b.bin{PART_SUFFIX}")), "half").unwrap();
        assert_eq!(remove_parts(target.path()), 1);
        let mut rest = Recorder { stop_after: None, seen: 0 };
        run(source.path(), target.path(), &mut state, &mut rest, None, true).unwrap();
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
        run(source.path(), target.path(), &mut state, &mut observer, None, true).unwrap();
        std::fs::write(target.path().join("a.json"), "tampered").unwrap();
        let mut again = Recorder { stop_after: None, seen: 0 };
        run(source.path(), target.path(), &mut state, &mut again, None, true).unwrap();
        assert_eq!(again.seen, 1);
        assert_eq!(std::fs::read_to_string(target.path().join("a.json")).unwrap(), "{}");
        std::fs::write(source.path().join("dir/b.bin"), "BBBB").unwrap();
        let file = std::fs::File::options().write(true).open(source.path().join("dir/b.bin")).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000)).unwrap();
        drop(file);
        let mut changed = Recorder { stop_after: None, seen: 0 };
        run(source.path(), target.path(), &mut state, &mut changed, None, true).unwrap();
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
        run(source.path(), target.path(), &mut state, &mut observer, None, true).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read_link(target.path().join("alias")).unwrap(), Path::new("dir/b.bin"));
        let running_as_root = nix::unistd::Uid::effective().is_root();
        if !running_as_root {
            assert_eq!(state.failed.len(), 1, "{:?}", state.failed);
            assert!(state.failed.contains_key(&RelPath("locked.json".into())));
        }
        assert!(state.is_complete());
    }
    #[cfg(unix)]
    #[test]
    fn an_unreadable_folder_is_skipped_and_the_rest_is_planned() {
        use std::os::unix::fs::PermissionsExt;
        let source = tempfile::tempdir().unwrap();
        tree(source.path());
        let closed = source.path().join("dir/deep");
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let planned = plan(source.path(), &|_, _| true);
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (planned, skipped) = planned.unwrap();
        if nix::unistd::Uid::effective().is_root() {
            return;
        }
        assert_eq!(skipped.len(), 1, "{skipped:?}");
        assert!(skipped[0].starts_with("dir/deep: the folder cannot be read"), "{skipped:?}");
        let names: Vec<&str> = planned.iter().map(|p| p.rel.as_str()).collect();
        assert_eq!(names, ["a.json", "dir/b.bin", "dir/ünï 😀.txt", "skip/x"]);
        assert!(planned.iter().all(|p| p.modified.is_some()));
        assert!(plan(&source.path().join("missing"), &|_, _| true).is_err());
    }

    #[test]
    fn a_full_disk_stops_the_copy_at_once_and_leaves_no_part_file() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        tree(source.path());
        let (planned, _) = plan(source.path(), &|_, _| true).unwrap();
        let mut state = CopyState { planned, ..CopyState::default() };
        let mut observer = Recorder { stop_after: None, seen: 0 };
        let stop = run(source.path(), target.path(), &mut state, &mut observer, Some(2), true).unwrap_err();
        assert!(matches!(&stop, Stop::DiskFull(text) if text.contains("cannot copy")), "{stop:?}");
        assert_eq!((state.done.len(), state.failed.len()), (2, 1));
        assert_eq!(observer.seen, 2);
        assert_eq!(remove_parts(target.path()), 0);
        assert!(is_disk_full(&std::io::Error::from(std::io::ErrorKind::StorageFull)));
        assert!(is_disk_full(&std::io::Error::from(std::io::ErrorKind::QuotaExceeded)));
        assert!(!is_disk_full(&std::io::Error::from(std::io::ErrorKind::PermissionDenied)));
    }

    #[test]
    fn changed_sources_are_found_by_size_and_time() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        tree(source.path());
        let (planned, _) = plan(source.path(), &|_, _| true).unwrap();
        let mut state = CopyState { planned, ..CopyState::default() };
        let mut observer = Recorder { stop_after: None, seen: 0 };
        run(source.path(), target.path(), &mut state, &mut observer, None, true).unwrap();
        assert!(changed_sources(source.path(), &state).is_empty());
        std::fs::write(source.path().join("a.json"), "{\"grown\":true}").unwrap();
        std::fs::remove_file(source.path().join("skip/x")).unwrap();
        let changed: Vec<String> = changed_sources(source.path(), &state).iter().map(|r| r.as_str().to_owned()).collect();
        assert_eq!(changed, ["a.json", "skip/x"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_source_is_copied_and_copied_again_after_a_change() {
        use std::os::unix::fs::PermissionsExt;
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let file = source.path().join("ro.json");
        std::fs::write(&file, "one").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
        let (planned, _) = plan(source.path(), &|_, _| true).unwrap();
        let mut state = CopyState { planned, ..CopyState::default() };
        let mut observer = Recorder { stop_after: None, seen: 0 };
        run(source.path(), target.path(), &mut state, &mut observer, None, true).unwrap();
        assert_eq!(std::fs::metadata(target.path().join("ro.json")).unwrap().permissions().mode() & 0o777, 0o444);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(&file, "two!").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
        let mut again = Recorder { stop_after: None, seen: 0 };
        run(source.path(), target.path(), &mut state, &mut again, None, true).unwrap();
        assert_eq!(again.seen, 1);
        assert_eq!(std::fs::read_to_string(target.path().join("ro.json")).unwrap(), "two!");
        assert!(state.failed.is_empty(), "{:?}", state.failed);
    }
}
