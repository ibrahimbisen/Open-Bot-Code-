//! The files of an agent that go into a transfer file (`workspaceFiles`, `walk` and `skillFolders` of
//! `instance-transfer-service.ts`): the workspace without `.codebot` and the managed skill folders, and the skills
//! (a folder with a `SKILL.md` and no ownership marker, the children of a pack inside the pack), sorted as
//! `localeCompare` sorts.
use std::cmp::Ordering;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use codebot_catalog::skills::is_unsafe_archive_path;
use icu_collator::options::CollatorOptions;
use icu_collator::{Collator, CollatorBorrowed};

/// `MANAGED_SKILL_FOLDERS` of `@codebot/contracts/agent-providers`.
pub const MANAGED_SKILL_FOLDERS: [&str; 2] = [".agents/skills", ".claude/skills"];
const WORKSPACE_SKIPPED: [&str; 3] = [".codebot", ".agents/skills", ".claude/skills"];
const OWNERSHIP_MARKER: &str = ".codebot-managed.json";

/// A file to export (`FileEntry`): its name in the folder (with `/`), its path, size and whether it can run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub executable: bool,
}

/// `String.prototype.localeCompare` without a locale (ICU root collation).
pub fn locale_compare(left: &str, right: &str) -> Ordering {
    static ROOT: LazyLock<Option<CollatorBorrowed<'static>>> =
        LazyLock::new(|| Collator::try_new(Default::default(), CollatorOptions::default()).ok());
    match ROOT.as_ref() {
        Some(collator) => collator.compare(left, right),
        None => left.encode_utf16().cmp(right.encode_utf16()),
    }
}

fn missing(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
}

/// `isWorkspaceSkipped(name)`.
pub fn is_workspace_skipped(name: &str) -> bool {
    let lower = name.to_lowercase();
    WORKSPACE_SKIPPED.iter().any(|skipped| lower == *skipped || lower.starts_with(&format!("{skipped}/")))
}

#[cfg(unix)]
fn executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_metadata: &std::fs::Metadata) -> bool {
    // libuv's `lstat` on Windows gives a file the read and write bits only (not verified on Windows yet).
    false
}

/// `walk(root, skip)`: every file under `root` that is not skipped and has a safe archive name. A folder or file
/// that is gone during the walk is left out; other errors stop it. Links are neither followed nor exported.
pub fn walk(root: &Path, skip: &dyn Fn(&str) -> bool) -> io::Result<Vec<FileEntry>> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let listed = match std::fs::read_dir(&directory) {
            Ok(listed) => listed,
            Err(error) if missing(&error) => continue,
            Err(error) => return Err(error),
        };
        let mut entries = Vec::new();
        for entry in listed {
            entries.push(entry?);
        }
        // Node's `readdir` gives the names in the order of the file system; only the final sort matters here.
        for entry in entries {
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(root) else { continue };
            let name = relative.components().map(|part| part.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            if skip(&name) || is_unsafe_archive_path(&name) {
                continue;
            }
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) if missing(&error) => continue,
                Err(error) => return Err(error),
            };
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                match std::fs::symlink_metadata(&path) {
                    Ok(info) => files.push(FileEntry { name, path, size: info.len(), executable: executable(&info) }),
                    Err(error) if missing(&error) => {}
                    Err(error) => return Err(error),
                }
            }
        }
    }
    files.sort_by(|a, b| locale_compare(&a.name, &b.name));
    Ok(files)
}

/// `workspaceFiles(root)`.
pub fn workspace_files(root: &Path) -> io::Result<Vec<FileEntry>> {
    walk(root, &is_workspace_skipped)
}

/// A skill of the workspace: its folder name and files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillFolder {
    pub slug: String,
    pub files: Vec<FileEntry>,
}

/// `skillFolders(workspace)`.
pub fn skill_folders(workspace: &Path) -> io::Result<Vec<SkillFolder>> {
    let mut skills: Vec<(String, Vec<FileEntry>)> = Vec::new();
    for folder in MANAGED_SKILL_FOLDERS {
        let root = folder.split('/').fold(workspace.to_path_buf(), |path, part| path.join(part));
        let listed = match std::fs::read_dir(&root) {
            Ok(listed) => listed,
            Err(error) if missing(&error) => continue,
            Err(error) => return Err(error),
        };
        let mut slugs = Vec::new();
        for entry in listed {
            slugs.push(entry?.file_name().to_string_lossy().into_owned());
        }
        for slug in slugs {
            if skills.iter().any(|(known, _)| *known == slug) || is_unsafe_archive_path(&slug) {
                continue;
            }
            let directory = root.join(&slug);
            match std::fs::metadata(&directory) {
                Ok(info) if info.is_dir() => {}
                Ok(_) => continue,
                Err(error) if missing(&error) => continue,
                Err(error) => return Err(error),
            }
            let files = walk(&directory, &|_| false)?;
            if files.iter().any(|file| file.name == OWNERSHIP_MARKER) || !files.iter().any(|file| file.name == "SKILL.md") {
                continue;
            }
            skills.push((slug, files));
        }
    }
    let packs = codebot_services::skill_install::read_pack_folders(workspace).unwrap_or_default();
    for (slug, children) in packs {
        let Some(pack) = skills.iter().position(|(known, _)| *known == slug) else { continue };
        for child in children {
            // A pack that lists itself would loop for ever in the TS; it is left as it is here.
            if child == slug {
                continue;
            }
            let Some(index) = skills.iter().position(|(known, _)| *known == child) else { continue };
            let (_, files) = skills.remove(index);
            let pack = if index < pack { pack - 1 } else { pack };
            let moved = files.into_iter().map(|file| FileEntry { name: format!("skills/{child}/{}", file.name), ..file });
            skills[pack].1.extend(moved);
        }
    }
    skills.sort_by(|(a, _), (b, _)| locale_compare(a, b));
    Ok(skills.into_iter().map(|(slug, files)| SkillFolder { slug, files }).collect())
}
