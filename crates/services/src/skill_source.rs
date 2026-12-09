//! Building a skill bundle from a workspace folder (`archiveDirectory` in `skill-package.ts`, `sourceEffect`,
//! `withQuotedFrontmatter` and `quotedSkillMarkdown` in `local-skill-library.ts`). File based only.
use crate::ServiceError;
use codebot_catalog::skills as catalog;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;

pub const FINDER_METADATA_FILE: &str = ".DS_Store";
const MAX_BYTES: u64 = 10 * 1024 * 1024;
const MAX_FILES: usize = 200;

/// `SKILL_FRONTMATTER` in skill-package.ts.
pub(crate) static SKILL_FRONTMATTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)^---\s*\r?\n(.*?)\r?\n---(?:\r?\n|$)").expect("regex"));
static TOP_LEVEL_VALUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([A-Za-z][A-Za-z0-9_-]*):[ \t]+(\S[^\n\r\x{2028}\x{2029}]*)$").expect("regex"));
static NOT_PLAIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^["'|>\[{&*!%@`#]"#).expect("regex"));
static COLON_SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r":(?:\s|$)").expect("regex"));

fn fail(text: impl Into<String>) -> ServiceError {
    ServiceError::failed(text)
}

pub fn is_runtime_cache_file(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    parts[..parts.len() - 1].iter().any(|part| catalog::is_runtime_cache_folder(part))
}

fn parses_as_yaml(text: &str) -> bool {
    serde_yaml_ng::from_str::<serde_yaml_ng::Value>(text).is_ok()
}

/// `quotedSkillMarkdown(skillFile)`: when the frontmatter is not valid YAML only because a plain value holds
/// `: `, quote those values; `None` when nothing needs or can be fixed.
pub fn quoted_skill_markdown(skill_file: &[u8]) -> Result<Option<Vec<u8>>, ServiceError> {
    let text = std::str::from_utf8(skill_file).map_err(|_| fail("The encoded data was not valid for encoding utf-8"))?;
    let Some(found) = SKILL_FRONTMATTER.captures(text) else { return Ok(None) };
    let whole = found.get(0).expect("whole match");
    let frontmatter = found.get(1).map_or("", |m| m.as_str());
    if parses_as_yaml(frontmatter) {
        return Ok(None);
    }
    let quoted = frontmatter
        .split('\n')
        .map(|line| {
            let trimmed = line.trim_end();
            let Some(value) = TOP_LEVEL_VALUE.captures(trimmed) else { return line.to_owned() };
            let (key, plain) = (&value[1], &value[2]);
            if NOT_PLAIN.is_match(plain) || !COLON_SPACE.is_match(plain) {
                return line.to_owned();
            }
            format!("{key}: {}", serde_json::to_string(plain).expect("string"))
        })
        .collect::<Vec<_>>()
        .join("\n");
    if !parses_as_yaml(&quoted) {
        return Ok(None);
    }
    let head = whole.as_str().replacen(frontmatter, &quoted, 1);
    Ok(Some(format!("{head}{}", &text[whole.end()..]).into_bytes()))
}

/// `zipSync(skillZippable(files, executable), { level: 6 })`.
pub fn zip_files(files: &BTreeMap<String, Vec<u8>>, executable: &BTreeSet<String>) -> Result<Vec<u8>, ServiceError> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in files {
        let mode = if executable.contains(name) { 0o100755 } else { 0o100644 };
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .compression_level(Some(6))
            .unix_permissions(mode);
        writer.start_file(name.as_str(), options).map_err(|e| fail(e.to_string()))?;
        writer.write_all(bytes)?;
    }
    Ok(writer.finish().map_err(|e| fail(e.to_string()))?.into_inner())
}

/// `archiveDirectory(root)`: the folder as zip bytes. No links, no cache folders, limits on size and count.
pub fn archive_directory(root: &Path) -> Result<Vec<u8>, ServiceError> {
    let mut files = BTreeMap::new();
    let mut executable = BTreeSet::new();
    let mut expanded: u64 = 0;
    visit(root, root, &mut files, &mut executable, &mut expanded)?;
    let bytes = zip_files(&files, &executable)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(fail("The skill package must be under 10 MB."));
    }
    Ok(bytes)
}

fn visit(
    root: &Path,
    directory: &Path,
    files: &mut BTreeMap<String, Vec<u8>>,
    executable: &mut BTreeSet<String>,
    expanded: &mut u64,
) -> Result<(), ServiceError> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name == ".git" || file_name == "node_modules" || file_name == FINDER_METADATA_FILE {
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Err(fail("Skill packages cannot contain symbolic links."));
        }
        if kind.is_dir() {
            if !catalog::is_runtime_cache_folder(&file_name) {
                visit(root, &path, files, executable, expanded)?;
            }
        } else if kind.is_file() {
            let name = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            let meta = std::fs::symlink_metadata(&path)?;
            *expanded += meta.len();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if meta.permissions().mode() & 0o111 != 0 {
                    executable.insert(name.clone());
                }
            }
            if *expanded > MAX_BYTES {
                return Err(fail("The expanded skill must be under 10 MB."));
            }
            files.insert(name, std::fs::read(&path)?);
            if files.len() > MAX_FILES {
                return Err(fail(format!("A skill can contain at most {MAX_FILES} files.")));
            }
        } else {
            return Err(fail("Skill packages can contain only regular files and folders."));
        }
    }
    Ok(())
}

/// `withQuotedFrontmatter(bytes)`.
fn with_quoted_frontmatter(bytes: Vec<u8>) -> Result<Vec<u8>, ServiceError> {
    let archive = catalog::read_skill_archive(&bytes).map_err(|e| fail(e.message))?;
    let Some(skill_file) = archive.files.get("SKILL.md") else { return Ok(bytes) };
    match quoted_skill_markdown(skill_file)? {
        Some(quoted) => {
            let mut files = archive.files.clone();
            files.insert("SKILL.md".to_owned(), quoted);
            zip_files(&files, &archive.executable)
        }
        None => Ok(bytes),
    }
}

/// The checked bundle of a skill folder inside a workspace (`sourceEffect` after the agent lookup).
pub fn source_bundle(workspace: &Path, source_path: &str) -> Result<Vec<u8>, ServiceError> {
    if source_path.is_empty()
        || source_path.starts_with('/')
        || source_path.contains('\\')
        || source_path.split('/').any(|part| part == ".." || part.is_empty())
    {
        return Err(fail("Use a relative skill folder inside the current agent workspace."));
    }
    let root = std::fs::canonicalize(workspace)?;
    let mut path = root.clone();
    for part in source_path.split('/').filter(|part| *part != ".") {
        path.push(part);
    }
    if !path.starts_with(&root) || path == root {
        return Err(fail("Skill source must be inside the agent workspace."));
    }
    crate::skill_state::reject_links(&root, &path)?;
    if !std::fs::symlink_metadata(&path)?.is_dir() {
        return Err(fail("Skill source must be a folder."));
    }
    if !std::fs::symlink_metadata(path.join("SKILL.md"))?.is_file() {
        return Err(fail("The skill folder needs SKILL.md at its root."));
    }
    let bytes = with_quoted_frontmatter(archive_directory(&path)?)?;
    catalog::inspect_archive(&bytes).map_err(|e| fail(e.message))?;
    Ok(bytes)
}
