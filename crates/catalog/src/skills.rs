//! Skills: port of `skill-frontmatter.ts`, `skill-package.ts`, `home-skills.ts`, `skill-folder-discovery.ts`.
use crate::{CatalogError, js_len};
use regex::Regex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

pub const SKILL_DESCRIPTION_MAX_LENGTH: usize = 1024;
pub const HOME_SKILL_ID_PREFIX: &str = "home:";
pub const HOME_SKILL_FOLDER: &str = ".agents/skills";
pub const SKILL_OWNERSHIP_MARKER: &str = ".codebot-managed.json";
pub const MAX_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_FILES: usize = 200;
const MAX_SKILLS_PER_FOLDER: usize = 200;
const MAX_HOME_SKILLS: usize = 200;
const MAX_SKILL_FILE_BYTES: u64 = 256 * 1024;

static FRONTMATTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)^\x{FEFF}?---\r?\n(.*?)\r?\n---(?:\r?\n|$)").expect("regex"));
/// `SKILL_FRONTMATTER` in skill-package.ts (note: `---\s*` after the opening dashes).
static PACKAGE_FRONTMATTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)^---\s*\r?\n(.*?)\r?\n---(?:\r?\n|$)").expect("regex"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FrontmatterProblem {
    FrontmatterMissing,
    FrontmatterInvalid,
    DescriptionLength,
    NameMismatch,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FrontmatterCheck {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<FrontmatterProblem>,
}

fn yaml_mapping(text: &str) -> Option<serde_yaml_ng::Mapping> {
    match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(text) {
        Ok(serde_yaml_ng::Value::Mapping(map)) => Some(map),
        _ => None,
    }
}

fn yaml_string(map: &serde_yaml_ng::Mapping, key: &str) -> Option<String> {
    map.get(key).and_then(|v| v.as_str()).map(str::to_owned)
}

/// `readSkillFrontmatter(text, slug)`.
pub fn read_skill_frontmatter(text: &str, slug: &str) -> FrontmatterCheck {
    let problem = |p| FrontmatterCheck { description: None, problem: Some(p) };
    let Some(frontmatter) = FRONTMATTER.captures(text).and_then(|c| c.get(1)) else {
        return problem(FrontmatterProblem::FrontmatterMissing);
    };
    let Some(metadata) = yaml_mapping(frontmatter.as_str()) else {
        return problem(FrontmatterProblem::FrontmatterInvalid);
    };
    let description = yaml_string(&metadata, "description").map(|d| js_trim(&d).to_owned()).unwrap_or_default();
    if description.is_empty() || js_len(&description) > SKILL_DESCRIPTION_MAX_LENGTH {
        return problem(FrontmatterProblem::DescriptionLength);
    }
    if yaml_string(&metadata, "name").as_deref() != Some(slug) {
        return FrontmatterCheck { description: Some(description), problem: Some(FrontmatterProblem::NameMismatch) };
    }
    FrontmatterCheck { description: Some(description), problem: None }
}

/// JavaScript `String.prototype.trim` (Unicode White_Space plus BOM).
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}')
}

// ---- package inspection -------------------------------------------------------------------

pub fn is_unsafe_archive_path(name: &str) -> bool {
    static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)private.*key").expect("regex"));
    static ARCHIVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\.(?:zip|tar|tgz|gz|7z|rar)$").expect("regex"));
    let parts: Vec<&str> = name.split('/').collect();
    let file = parts.last().map(|p| p.to_lowercase()).unwrap_or_default();
    name.is_empty()
        || name.starts_with('/')
        || parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..")
        || parts.contains(&".git")
        || parts.contains(&"node_modules")
        || file.starts_with(".env")
        || PRIVATE_KEY.is_match(&file)
        || ARCHIVE.is_match(&file)
}

pub fn slugify(name: &str) -> Result<String, CatalogError> {
    static NON_ALNUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9]+").expect("regex"));
    let lowered: String = name.to_lowercase().nfkd().collect();
    let dashed = NON_ALNUM.replace_all(&lowered, "-");
    let trimmed = dashed.strip_prefix('-').unwrap_or(&dashed);
    let trimmed = trimmed.strip_suffix('-').unwrap_or(trimmed);
    let value: String = trimmed.chars().take(64).collect();
    if !value.is_empty() {
        return Ok(value);
    }
    let trimmed = js_trim(name);
    if trimmed.is_empty() {
        return Err(CatalogError::failed("The skill name cannot form a valid slug."));
    }
    let digest = Sha256::digest(trimmed.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("skill-{}", &hex[..12]))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkillPreview {
    pub name: String,
    pub description: String,
    pub slug: String,
    pub files: Vec<String>,
}

pub struct SkillArchive {
    pub files: BTreeMap<String, Vec<u8>>,
    pub executable: BTreeSet<String>,
}

/// `readSkillArchive(bytes)`: unzip with limits, strip one wrapper folder, reject unsafe names.
pub fn read_skill_archive(bytes: &[u8]) -> Result<SkillArchive, CatalogError> {
    let too_large = || CatalogError::failed("The skill package must be under 10 MB.");
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(too_large());
    }
    let zip_invalid = || CatalogError::failed("The selected ZIP is invalid.");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|_| zip_invalid())?;
    let mut raw: Vec<(String, Vec<u8>, bool)> = Vec::new();
    let mut expanded: u64 = 0;
    if zip.len() > MAX_FILES {
        return Err(zip_invalid());
    }
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|_| zip_invalid())?;
        expanded += entry.size();
        if expanded > MAX_BYTES as u64 {
            return Err(zip_invalid());
        }
        let name = String::from_utf8_lossy(entry.name_raw()).into_owned();
        let executable = entry.unix_mode().is_some_and(|mode| mode & 0o111 != 0);
        let mut data = Vec::new();
        if !entry.is_dir() {
            entry.by_ref().take(MAX_BYTES as u64 + 1).read_to_end(&mut data).map_err(|_| zip_invalid())?;
        }
        raw.push((name, data, executable));
    }
    let entries: Vec<_> = raw.into_iter().filter(|(name, _, _)| !name.ends_with('/')).collect();
    if entries.is_empty() || entries.len() > MAX_FILES {
        return Err(CatalogError::failed("The skill package has an invalid number of files."));
    }
    let root_of = |name: &str| name.replace('\\', "/").split('/').next().unwrap_or_default().to_owned();
    let roots: BTreeSet<String> = entries.iter().map(|(name, _, _)| root_of(name)).collect();
    let wrapper = if roots.len() == 1 && entries.iter().all(|(name, _, _)| name.contains('/')) { roots.into_iter().next() } else { None };
    let mut files = BTreeMap::new();
    let mut executable = BTreeSet::new();
    let mut size = 0usize;
    for (raw_name, data, is_exec) in entries {
        let stripped = match &wrapper {
            Some(w) => raw_name.chars().skip(w.chars().count() + 1).collect::<String>(),
            None => raw_name.clone(),
        };
        let name = stripped.replace('\\', "/");
        if is_unsafe_archive_path(&name) {
            return Err(CatalogError::failed(format!("The skill package contains an unsafe file: {name}")));
        }
        size += data.len();
        if size > MAX_BYTES {
            return Err(CatalogError::failed("The expanded skill must be under 10 MB."));
        }
        if is_exec {
            executable.insert(name.clone());
        }
        files.insert(name, data);
    }
    Ok(SkillArchive { files, executable })
}

/// `inspectArchive(bytes)`.
pub fn inspect_archive(bytes: &[u8]) -> Result<SkillPreview, CatalogError> {
    let archive = read_skill_archive(bytes)?;
    let skill_file = archive.files.get("SKILL.md").ok_or_else(|| CatalogError::failed("The skill package must contain SKILL.md at its root."))?;
    let text = String::from_utf8(skill_file.clone()).map_err(|_| CatalogError::failed("The skill package could not be read."))?;
    inspect_markdown_text(&text, archive.files.keys().cloned().collect())
}

fn inspect_markdown_text(text: &str, mut files: Vec<String>) -> Result<SkillPreview, CatalogError> {
    let captures = PACKAGE_FRONTMATTER.captures(text).ok_or_else(|| CatalogError::failed("SKILL.md must begin with YAML frontmatter."))?;
    let metadata = yaml_mapping(captures.get(1).map_or("", |m| m.as_str())).ok_or_else(|| CatalogError::failed("SKILL.md metadata is invalid."))?;
    let name = yaml_string(&metadata, "name").map(|n| js_trim(&n).to_owned()).unwrap_or_default();
    let description = yaml_string(&metadata, "description").map(|n| js_trim(&n).to_owned()).unwrap_or_default();
    if name.is_empty() || js_len(&name) > 80 || description.is_empty() || js_len(&description) > SKILL_DESCRIPTION_MAX_LENGTH {
        return Err(CatalogError::failed("SKILL.md needs a valid name and description."));
    }
    files.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    Ok(SkillPreview { slug: slugify(&name)?, name, description, files })
}

/// `inspectSkillMarkdown(markdown)`: the same as a one-file archive.
pub fn inspect_skill_markdown(markdown: &str) -> Result<SkillPreview, CatalogError> {
    if markdown.len() > MAX_BYTES {
        return Err(CatalogError::failed("The skill package must be under 10 MB."));
    }
    inspect_markdown_text(markdown, vec!["SKILL.md".to_owned()])
}

pub fn is_runtime_cache_folder(name: &str) -> bool {
    matches!(name, "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache")
}

// ---- ids ----------------------------------------------------------------------------------

pub fn home_skill_tag_id(slug: &str) -> String {
    format!("{HOME_SKILL_ID_PREFIX}{slug}")
}

fn is_home_skill_slug(slug: &str) -> bool {
    !slug.is_empty() && slug != "." && slug != ".." && !slug.contains(['/', '\\', '\0'])
}

pub fn home_skill_tag_slug(id: &str) -> Option<String> {
    let slug = id.strip_prefix(HOME_SKILL_ID_PREFIX)?;
    is_home_skill_slug(slug).then(|| slug.to_owned())
}

// ---- folders ------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct HomeSkill {
    pub slug: String,
    pub description: String,
    pub directory: PathBuf,
    pub file: PathBuf,
}

fn utf16_sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    names
}

/// `skillFolderNames(directory)`: visible child folders that hold a SKILL.md file, sorted.
pub fn skill_folder_names(directory: &Path) -> Vec<String> {
    let Ok(read) = std::fs::read_dir(directory) else { return Vec::new() };
    let names: Vec<String> = read.filter_map(Result::ok).filter_map(|e| e.file_name().into_string().ok()).filter(|n| !n.starts_with('.')).collect();
    utf16_sorted(names)
        .into_iter()
        .filter(|name| std::fs::metadata(directory.join(name).join("SKILL.md")).is_ok_and(|m| m.is_file()))
        .collect()
}

/// `userSkillFolderNames`: skill folders without the CodeBot marker file.
pub fn user_skill_folder_names(directory: &Path) -> Vec<String> {
    skill_folder_names(directory)
        .into_iter()
        .filter(|name| !name.contains(".codebot-") && std::fs::metadata(directory.join(name).join(SKILL_OWNERSHIP_MARKER)).is_err())
        .collect()
}

/// `listHomeSkills()` for the given home folder.
pub fn list_home_skills(home: &Path) -> Vec<HomeSkill> {
    let root = home.join(HOME_SKILL_FOLDER);
    let mut skills = Vec::new();
    for slug in skill_folder_names(&root).into_iter().take(MAX_HOME_SKILLS) {
        let directory = root.join(&slug);
        let file = directory.join("SKILL.md");
        let Ok(meta) = std::fs::metadata(&file) else { continue };
        if meta.len() > MAX_SKILL_FILE_BYTES {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let checked = read_skill_frontmatter(&text, &slug);
        if checked.problem.is_none() {
            skills.push(HomeSkill { slug, description: checked.description.unwrap_or_default(), directory, file });
        }
    }
    skills
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledSkill {
    pub skill_id: String,
    pub slug: String,
    pub name: String,
    pub installed_version: u32,
    pub available_version: u32,
    pub state: &'static str,
    pub enabled: bool,
    pub origin: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub location: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl InstalledSkill {
    fn workspace(slug: &str, location: String) -> Self {
        Self {
            skill_id: format!("workspace:{slug}"),
            slug: slug.to_owned(),
            name: slug.to_owned(),
            installed_version: 1,
            available_version: 1,
            state: "installed",
            enabled: true,
            origin: "workspace",
            description: None,
            location,
            problem: None,
        }
    }
}

/// `listHomeFolderSkills(exclude)`.
pub fn list_home_folder_skills(home: &Path, exclude: &BTreeSet<String>) -> Vec<InstalledSkill> {
    list_home_skills(home)
        .into_iter()
        .filter(|s| !exclude.contains(&s.slug))
        .map(|s| InstalledSkill {
            skill_id: home_skill_tag_id(&s.slug),
            location: format!("~/{HOME_SKILL_FOLDER}/{}", s.slug),
            description: Some(s.description),
            ..InstalledSkill::workspace(&s.slug, String::new())
        })
        .collect()
}

fn problem_text(problem: FrontmatterProblem, slug: &str) -> String {
    match problem {
        FrontmatterProblem::DescriptionLength => format!("SKILL.md needs a description of 1 to {SKILL_DESCRIPTION_MAX_LENGTH} characters."),
        FrontmatterProblem::NameMismatch => format!("SKILL.md needs \"name: {slug}\", the same as its folder name."),
        FrontmatterProblem::FrontmatterMissing => "SKILL.md must begin with YAML frontmatter.".to_owned(),
        FrontmatterProblem::FrontmatterInvalid => "The SKILL.md frontmatter is not valid YAML.".to_owned(),
    }
}

/// Provider facts the folder scan needs (from `AGENT_PROVIDER_DESCRIPTORS`).
#[derive(Debug, Clone)]
pub struct FolderProvider {
    /// Folders this provider reads, first one is where new skills go.
    pub reads: Vec<String>,
    /// Display name used in the "folder not read" problem text.
    pub cli_name: String,
    /// Union of `skillFolders` of all providers, in descriptor order.
    pub all_folders: Vec<String>,
}

fn workspace_skill_folders(all: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    all.iter().filter(|f| seen.insert((*f).clone())).cloned().collect()
}

fn scan_skill_folders(root: &Path, all: &[String], exclude: &BTreeSet<String>) -> BTreeMap<String, Vec<String>> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for folder in workspace_skill_folders(all) {
        let Ok(read) = std::fs::read_dir(root.join(&folder)) else { continue };
        let names: Vec<String> = read.filter_map(Result::ok).filter_map(|e| e.file_name().into_string().ok()).collect();
        let names = utf16_sorted(names.into_iter().filter(|n| !n.starts_with('.') && !n.contains(".codebot-") && !exclude.contains(n)).collect());
        for name in names.into_iter().take(MAX_SKILLS_PER_FOLDER) {
            let directory = root.join(&folder).join(&name);
            let Ok(meta) = std::fs::metadata(&directory) else { continue };
            if !meta.is_dir() || std::fs::symlink_metadata(directory.join(SKILL_OWNERSHIP_MARKER)).is_ok() {
                continue;
            }
            if std::fs::symlink_metadata(directory.join("SKILL.md")).is_err() {
                continue;
            }
            found.entry(name).or_default().push(folder.clone());
        }
    }
    found
}

fn read_folder_skill(workspace: &Path, folder: &str, slug: &str) -> InstalledSkill {
    let mut skill = InstalledSkill::workspace(slug, format!("{folder}/{slug}"));
    let file = workspace.join(folder).join(slug).join("SKILL.md");
    let text = match std::fs::metadata(&file) {
        Ok(meta) if meta.len() > MAX_SKILL_FILE_BYTES => {
            skill.problem = Some("SKILL.md is larger than 256 KB.".to_owned());
            return skill;
        }
        Ok(_) => std::fs::read_to_string(&file).ok(),
        Err(_) => None,
    };
    let Some(text) = text else {
        skill.problem = Some("SKILL.md could not be read.".to_owned());
        return skill;
    };
    let checked = read_skill_frontmatter(&text, slug);
    skill.description = checked.description;
    skill.problem = checked.problem.map(|p| problem_text(p, slug));
    skill
}

/// `listFolderSkills(agent, exclude)`: skills found in a workspace, sorted by name.
pub fn list_folder_skills(workspace: &Path, provider: &FolderProvider, exclude: &BTreeSet<String>) -> Vec<InstalledSkill> {
    let mut skills = Vec::new();
    for (slug, folders) in scan_skill_folders(workspace, &provider.all_folders, exclude) {
        let readable = folders.iter().find(|f| provider.reads.contains(f));
        let folder = readable.or(folders.first()).or(provider.reads.first()).cloned().unwrap_or_default();
        let mut skill = read_folder_skill(workspace, &folder, &slug);
        if readable.is_none() && skill.problem.is_none() {
            skill.problem = Some(format!(
                "{} does not read {folder}. Copy this folder to {}.",
                provider.cli_name,
                provider.reads.first().cloned().unwrap_or_default()
            ));
        }
        skills.push(skill);
    }
    // `localeCompare` in TS is ICU based; this is the closest cheap match (case-insensitive, then case).
    skills.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| b.name.cmp(&a.name)));
    skills
}
