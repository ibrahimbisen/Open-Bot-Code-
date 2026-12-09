//! Small file helpers shared by the services: atomic writes like `writeFileAtomically`, Node's `rm` with `force`
//! and `maxRetries`, the Windows "held target" test and lexical path resolution like `path.resolve`.
use std::collections::HashSet;
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

/// `HELD_TARGET_WAITS_MS` in atomic-json-file.ts: waits before another rename try when Windows holds the target.
const HELD_TARGET_WAITS_MS: [u64; 5] = [10, 50, 100, 250, 500];

/// Paths that once had to be written in place (`inPlacePaths`): every later write goes in place too.
static IN_PLACE_PATHS: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
/// In-place writes are serialized (`inPlaceWrites` chains them per path; one lock is enough for this rare case).
static IN_PLACE_WRITES: Mutex<()> = Mutex::new(());

/// `writeFileAtomically(path, content, { createDirectory })`: temp file in the same folder (mode 0600), flush, rename.
pub fn write_atomically(path: &Path, content: &str, create_directory: bool) -> std::io::Result<()> {
    write_bytes_atomically(path, content.as_bytes(), create_directory)
}

/// The same for bytes. On Windows a rename that a held target blocks is tried again after 10, 50, 100, 250 and
/// 500 ms; then the file is written in place, and every later write of that path goes in place as well.
pub fn write_bytes_atomically(path: &Path, content: &[u8], create_directory: bool) -> std::io::Result<()> {
    if create_directory && let Some(parent) = path.parent() {
        create_dir_private(parent)?;
    }
    if IN_PLACE_PATHS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(path) {
        return write_in_place(path, content);
    }
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let temporary = path.with_file_name(name);
    let result = (|| {
        write_and_flush(&temporary, content)?;
        let mut attempt = 0;
        loop {
            match std::fs::rename(&temporary, path) {
                Ok(()) => return Ok(()),
                Err(error) if !is_held_target_error(&error) => return Err(error),
                Err(_) => match HELD_TARGET_WAITS_MS.get(attempt) {
                    Some(ms) => std::thread::sleep(Duration::from_millis(*ms)),
                    None => return write_in_place(path, content),
                },
            }
            attempt += 1;
        }
    })();
    let _ = std::fs::remove_file(&temporary);
    result
}

/// `writeAndFlush(path, content)`: open for writing (created with mode 0600), write, fsync.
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

fn write_in_place(path: &Path, content: &[u8]) -> std::io::Result<()> {
    IN_PLACE_PATHS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(path.to_path_buf());
    let _serial = IN_PLACE_WRITES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    write_and_flush(path, content)
}

/// `mkdir(path, { recursive: true, mode: 0o700 })`.
pub fn create_dir_private(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path)
    }
}

/// `isPathInside(root, target)`.
pub fn is_path_inside(root: &Path, target: &Path) -> bool {
    target.strip_prefix(root).is_ok()
}

/// `isHeldTargetError(cause)`: on Windows, the codes Node reports as EPERM, EACCES or EBUSY (a file or folder that
/// another program holds open). Always false on other systems, like the TypeScript test.
pub fn is_held_target_error(error: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_BUSY, ERROR_PIPE_BUSY,
        // ERROR_ELEVATION_REQUIRED, ERROR_NOACCESS, ERROR_PRIVILEGE_NOT_HELD, ERROR_CANT_ACCESS_FILE.
        error.kind() == ErrorKind::PermissionDenied || matches!(error.raw_os_error(), Some(5 | 32 | 33 | 170 | 231 | 740 | 998 | 1314 | 1920))
    }
    #[cfg(not(windows))]
    {
        let _ = error;
        false
    }
}

/// The errors Node's `rm` tries again when `maxRetries` is set: EBUSY, EMFILE, ENFILE, ENOTEMPTY and EPERM.
fn is_retryable_rm_error(error: &std::io::Error) -> bool {
    if matches!(error.kind(), ErrorKind::ResourceBusy | ErrorKind::DirectoryNotEmpty) {
        return true;
    }
    #[cfg(windows)]
    {
        // ERROR_TOO_MANY_OPEN_FILES, ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_BUSY,
        // ERROR_DIR_NOT_EMPTY, ERROR_PRIVILEGE_NOT_HELD.
        matches!(error.raw_os_error(), Some(4 | 5 | 32 | 33 | 145 | 170 | 1314))
    }
    #[cfg(not(windows))]
    {
        // EPERM, ENFILE, EMFILE (the same numbers on macOS and Linux).
        matches!(error.raw_os_error(), Some(1 | 23 | 24))
    }
}

/// `rm(path, { recursive: true, force: true })`: a missing path is fine; a link is removed, not followed.
pub fn remove_all(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(meta) if meta.is_dir() => match std::fs::remove_dir_all(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            other => other,
        },
        Ok(_) => remove_file(path),
    }
}

/// `rm(path, { force: true })` for a file or a link.
pub fn remove_file(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        #[cfg(windows)]
        Err(error) if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) => {
            // A link to a folder is removed as a folder on Windows.
            std::fs::remove_dir(path).map_err(|_| error)
        }
        other => other,
    }
}

/// `rm(path, { recursive, force: true, maxRetries: 5 })`: up to five more tries, 100 ms longer each time.
pub fn remove_retrying(path: &Path, recursive: bool) -> std::io::Result<()> {
    let mut attempt = 0u64;
    loop {
        let result = if recursive { remove_all(path) } else { remove_file(path) };
        match result {
            Err(error) if attempt < 5 && is_retryable_rm_error(&error) => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(100 * attempt));
            }
            other => return other,
        }
    }
}

/// `path.resolve(path)`: an absolute path with `.` and `..` removed by text, without reading links.
pub fn resolve(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map(|cwd| cwd.join(path)).unwrap_or_else(|_| path.to_path_buf())
    };
    normalize(&absolute)
}

/// `.` and `..` removed by text (`..` stops at the root), like Node's `path.normalize` for absolute paths.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                let at_root = matches!(out.components().next_back(), None | Some(Component::RootDir | Component::Prefix(_)));
                if !at_root {
                    out.pop();
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_removes_dot_segments_by_text() {
        let base = if cfg!(windows) { "C:\\w" } else { "/w" };
        let shown = |p: PathBuf| p.to_string_lossy().replace('\\', "/");
        assert_eq!(shown(normalize(&Path::new(base).join("a/./b/../c"))), format!("{}/a/c", base.replace('\\', "/")));
        assert_eq!(shown(normalize(&Path::new(base).join("../../x"))), format!("{}/x", base.replace('\\', "/").trim_end_matches("/w")));
    }

    #[test]
    fn remove_all_takes_files_folders_links_and_missing_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let folder = dir.path().join("f");
        std::fs::create_dir_all(folder.join("deep")).expect("mkdir");
        std::fs::write(folder.join("deep/x"), "1").expect("write");
        std::fs::write(dir.path().join("file"), "1").expect("write");
        remove_all(&folder).expect("folder");
        remove_all(&dir.path().join("file")).expect("file");
        remove_all(&dir.path().join("missing")).expect("missing");
        assert!(!folder.exists());
        #[cfg(unix)]
        {
            let target = dir.path().join("kept");
            std::fs::create_dir(&target).expect("mkdir");
            std::fs::write(target.join("y"), "2").expect("write");
            std::os::unix::fs::symlink(&target, dir.path().join("link")).expect("link");
            remove_all(&dir.path().join("link")).expect("link");
            assert!(target.join("y").exists(), "the link target stays");
        }
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("sub").join("a.json");
        write_atomically(&path, "one", true).expect("first");
        write_atomically(&path, "two", false).expect("second");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "two");
        let names: Vec<_> = std::fs::read_dir(dir.path().join("sub")).expect("dir").filter_map(Result::ok).map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(!is_held_target_error(&std::io::Error::from(ErrorKind::NotFound)));
    }
}
