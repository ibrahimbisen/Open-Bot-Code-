//! The folder helpers of `src/main/agent-folders.ts` (`isDirectory`, `realFolder`, `subfolders`, `volumes`,
//! `isProtectedFolder`) and the folder rules of the contracts (`folderInside`, `agentFolderCoverage`,
//! `agentExclusionCoverage`, `channelFolderCoverage`), with Node's file system results:
//! - `fs.stat` follows links; `fs.realpath` is `realpath(3)`, or on Windows the final path of the handle without the
//!   `\\?\` prefix (`\\?\UNC\` becomes `\\`), as libuv does;
//! - `fs.readdir` lists the names sorted by their bytes on Unix (libuv's `scandir` with `strcmp`), in the order of the
//!   file system on Windows; names are UTF-8 with U+FFFD for bad bytes.
//!
//! These calls block: run them on a blocking thread.
use crate::collate::FolderOrder;
use crate::node_path;
use serde_json::{Value, json};

/// `path.sep`.
pub const SEP: &str = if cfg!(windows) { "\\" } else { "/" };
/// `AGENT_FOLDER_VOLUME_LIMIT`.
pub const VOLUME_LIMIT: usize = 32;

/// `isDirectory(path)`.
pub fn is_directory(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// `fs.realpath(path)`, or `None` when it fails.
#[cfg(not(windows))]
pub fn real_path(path: &str) -> Option<String> {
    std::fs::canonicalize(path).ok().map(|real| real.to_string_lossy().into_owned())
}

/// `fs.realpath(path)`, or `None` when it fails (libuv's `fs__realpath_handle`: the final path name of the handle,
/// `\\?\UNC\server\share` as `\\server\share`, `\\?\C:\x` as `C:\x`, any other form an error).
#[cfg(windows)]
pub fn real_path(path: &str) -> Option<String> {
    let real = std::fs::canonicalize(path).ok()?;
    let text = real.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        Some(format!(r"\\{rest}"))
    } else {
        text.strip_prefix(r"\\?\").map(str::to_owned)
    }
}

fn is_bare_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// `realFolder(path)`: the real path, else `path.resolve(path)`; a bare drive (`C:`) gets the separator.
pub fn real_folder(path: &str) -> String {
    let real = real_path(path).unwrap_or_else(|| node_path::resolve(path));
    if is_bare_drive(&real) { format!("{real}{SEP}") } else { real }
}

/// The entries of `fs.readdir(folder, { withFileTypes: true })`: name, is a folder, is a link (types without following
/// links). `None` when the folder cannot be read.
fn read_dir(folder: &str) -> Option<Vec<(String, bool, bool)>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        let kind = entry.file_type().ok()?;
        entries.push((entry.file_name(), kind.is_dir(), kind.is_symlink()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    }
    Some(entries.into_iter().map(|(name, dir, link)| (name.to_string_lossy().into_owned(), dir, link)).collect())
}

/// `subfolders(folder)`: the names of the visible subfolders (links to folders too) in the browser's order, or `None`
/// when the folder cannot be read.
pub fn subfolders(folder: &str, order: &FolderOrder) -> Option<Vec<String>> {
    let mut names: Vec<String> = read_dir(folder)?
        .into_iter()
        .filter(|(name, _, _)| !name.starts_with('.'))
        .filter(|(name, dir, link)| *dir || (*link && is_directory(&node_path::join(&[folder, name]))))
        .map(|(name, _, _)| name)
        .collect();
    order.sort(&mut names);
    Some(names)
}

/// The folders that hold the mounted volumes of a Unix system (`volumes` in `agent-folders.ts`).
pub fn volume_holders(mac: bool, user: &str) -> Vec<String> {
    if mac {
        return vec!["/Volumes".to_owned()];
    }
    let mut holders = Vec::new();
    if !user.is_empty() {
        holders.push(format!("/media/{user}"));
        holders.push(format!("/run/media/{user}"));
    }
    holders.push("/media".to_owned());
    holders.push("/mnt".to_owned());
    holders
}

/// `volumes()` of a Unix system with these holder folders: `/` first, then each holder's subfolders (not the holders
/// themselves), one entry per real path (a later entry takes the place and path of `/`), at most 32.
pub fn unix_volumes(holders: &[String], order: &FolderOrder) -> Vec<Value> {
    let mut found = vec![("/".to_owned(), "/".to_owned())];
    for holder in holders {
        for name in subfolders(holder, order).unwrap_or_default() {
            let path = node_path::join(&[holder, &name]);
            if !holders.contains(&path) {
                found.push((name, path));
            }
        }
    }
    unique_volumes(found)
}

/// `volumes()` of Windows: the drive letters that are folders (`A:\` to `Z:\`).
pub fn windows_volumes() -> Vec<Value> {
    let found = (b'A'..=b'Z')
        .map(|letter| format!("{}:", letter as char))
        .filter(|letter| is_directory(&format!("{letter}\\")))
        .map(|letter| (letter.clone(), format!("{letter}\\")))
        .collect();
    unique_volumes(found)
}

fn unique_volumes(found: Vec<(String, String)>) -> Vec<Value> {
    // A `Map` of `realFolder(path)` to the entry: the first entry keeps the place; only `/` is replaced.
    let mut seen: Vec<(String, String)> = Vec::new();
    for (name, path) in found {
        let path = real_folder(&path);
        match seen.iter_mut().find(|(known, _)| *known == path) {
            None => seen.push((path, name)),
            Some(known) if known.1 == "/" => known.1 = name,
            Some(_) => {}
        }
    }
    seen.into_iter().take(VOLUME_LIMIT).map(|(path, name)| json!({ "name": name, "path": path })).collect()
}

/// `os.userInfo().username` (the effective user), or `""` when it cannot be read.
pub fn user_name() -> String {
    #[cfg(unix)]
    {
        use nix::unistd::{Uid, User};
        User::from_uid(Uid::effective()).ok().flatten().map(|user| user.name).unwrap_or_default()
    }
    #[cfg(not(unix))]
    {
        String::new()
    }
}

/// `os.homedir()`: `HOME` (Unix, even when empty) or `USERPROFILE` (Windows) when set, else the user's home folder.
pub fn home_dir() -> String {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    if let Some(home) = std::env::var_os(variable) {
        return home.to_string_lossy().into_owned();
    }
    #[cfg(unix)]
    {
        use nix::unistd::{Uid, User};
        User::from_uid(Uid::effective())
            .ok()
            .flatten()
            .map(|user| user.dir.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
    #[cfg(not(unix))]
    {
        #[allow(deprecated)]
        std::env::home_dir().map(|home| home.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

/// `isProtectedFolder(path, roots, sharedRoot, userDataPath)`: a file system root, a folder in the app's data or in
/// the agents' folder (the parent of the shared folder), or a folder that holds one of them or one of `roots`.
pub fn is_protected_folder(path: &str, roots: &[String], shared_root: &str, user_data: &str) -> bool {
    let codebot = real_folder(&node_path::dirname(shared_root));
    let user_data = real_folder(user_data);
    node_path::root(path) == path
        || folder_inside(&user_data, path)
        || folder_inside(&codebot, path)
        || [&codebot, &user_data].into_iter().chain(roots).any(|root| folder_inside(path, root))
}

fn separator_at(path: &str, index: Option<usize>) -> bool {
    index.and_then(|index| path.as_bytes().get(index)).is_some_and(|byte| *byte == b'/' || *byte == b'\\')
}

/// `folderInside(root, path)`: `path` is `root` or below it (either separator).
pub fn folder_inside(root: &str, path: &str) -> bool {
    if path == root {
        return true;
    }
    let trimmed = if separator_at(root, root.len().checked_sub(1)) { &root[..root.len() - 1] } else { root };
    path.starts_with(trimmed) && separator_at(path, Some(trimmed.len()))
}

/// `agentFolderCoverage(path, { workspace, shared, folders })`: `{ reason, folder }` when the agent reaches the folder
/// already.
pub fn agent_folder_coverage(path: &str, workspace: &str, shared: Option<&str>, folders: &[String]) -> Option<Value> {
    let covered = |reason: &str, folder: &str| Some(json!({ "reason": reason, "folder": folder }));
    if folders.iter().any(|folder| folder == path) {
        return covered("already-added", path);
    }
    if folder_inside(workspace, path) {
        return covered("in-workspace", workspace);
    }
    if let Some(shared) = shared.filter(|shared| folder_inside(shared, path)) {
        return covered("in-shared", shared);
    }
    folders.iter().find(|folder| folder_inside(folder, path)).and_then(|folder| covered("in-folder", folder))
}

/// `agentExclusionCoverage(path, excluded)` and `channelFolderCoverage(path, folders)`: the first folder that holds
/// `path`.
pub fn coverage<'a>(path: &str, folders: &'a [String]) -> Option<&'a String> {
    folders.iter().find(|folder| folder_inside(folder, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_inside_matches_the_contract() {
        assert!(folder_inside("/a", "/a"));
        assert!(folder_inside("/a", "/a/b"));
        assert!(folder_inside("/a/", "/a/b"));
        assert!(folder_inside("/a", "/a\\b"));
        assert!(!folder_inside("/a", "/ab"));
        assert!(!folder_inside("/a/b", "/a"));
        assert!(folder_inside("", "/x"));
        assert!(folder_inside("C:\\", "C:\\x"));
    }

    #[test]
    fn coverage_order() {
        let folders = vec!["/p".to_owned(), "/w/x".to_owned()];
        assert_eq!(
            agent_folder_coverage("/p", "/w", Some("/s"), &folders),
            Some(json!({ "reason": "already-added", "folder": "/p" }))
        );
        assert_eq!(
            agent_folder_coverage("/w/x/y", "/w", Some("/s"), &folders),
            Some(json!({ "reason": "in-workspace", "folder": "/w" }))
        );
        assert_eq!(agent_folder_coverage("/s/y", "/w", None, &folders), None);
        assert_eq!(
            agent_folder_coverage("/s/y", "/w", Some("/s"), &folders),
            Some(json!({ "reason": "in-shared", "folder": "/s" }))
        );
        assert_eq!(
            agent_folder_coverage("/p/q", "/w", None, &folders),
            Some(json!({ "reason": "in-folder", "folder": "/p" }))
        );
        assert_eq!(coverage("/p/q", &folders), Some(&"/p".to_owned()));
    }

    #[test]
    fn holders_of_each_system() {
        assert_eq!(volume_holders(true, "ada"), ["/Volumes"]);
        assert_eq!(volume_holders(false, "ada"), ["/media/ada", "/run/media/ada", "/media", "/mnt"]);
        assert_eq!(volume_holders(false, ""), ["/media", "/mnt"]);
    }
}
