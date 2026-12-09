//! Skill install tracking from the lock file `.codebot/skills-lock.json` (`skill-marketplace-service.ts`):
//! reading and checking the lock, the installed / modified / needs-repair state of each locked skill (also when it
//! is disabled and kept in `.codebot/skills-disabled`), and the installed list. File based only; the newest
//! version the catalog offers is passed in by the caller.
use crate::skill_source::{FINDER_METADATA_FILE, SKILL_FRONTMATTER, is_runtime_cache_file};
use crate::skill_state::MANAGED_SKILL_FOLDERS;
use crate::{ServiceError, js_len};
use codebot_catalog::skills as catalog;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

static SKILL_FOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,63}$").expect("regex"));
const LOCK_INVALID: &str = "The installed skill record is invalid. It was left unchanged.";

#[derive(Debug, Clone)]
pub struct LockEntry {
    pub skill_id: String,
    pub slug: String,
    pub name: String,
    pub version: serde_json::Number,
    pub files: BTreeMap<String, String>,
    pub enabled: Option<bool>,
    pub description: Option<String>,
    pub folders: Option<Vec<String>>,
}

impl LockEntry {
    fn is_enabled(&self) -> bool {
        self.enabled != Some(false)
    }

    fn version_f64(&self) -> f64 {
        self.version.as_f64().unwrap_or(0.0)
    }

    /// `entryFolders(entry)`.
    pub fn all_folders(&self) -> Vec<String> {
        std::iter::once(self.slug.clone()).chain(self.folders.clone().unwrap_or_default()).collect()
    }
}

#[derive(Debug, Clone, Default)]
pub struct SkillsLock {
    /// In file order, like `Object.values(lock.skills)`.
    pub skills: Vec<(String, LockEntry)>,
}

/// A JSON object whose members stay in file order (a later duplicate replaces the value at the first position).
struct Ordered(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = Ordered;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Ordered, A::Error> {
                let mut out: Vec<(String, Value)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    match out.iter_mut().find(|(k, _)| *k == key) {
                        Some(slot) => slot.1 = value,
                        None => out.push((key, value)),
                    }
                }
                Ok(Ordered(out))
            }
        }
        deserializer.deserialize_map(Visit)
    }
}

#[derive(Deserialize)]
struct Top {
    skills: Option<Ordered>,
}

/// `isLockEntry(value)`.
fn lock_entry(value: &Value) -> Option<LockEntry> {
    let object = value.as_object()?;
    let text = |name: &str| object.get(name).and_then(Value::as_str).map(str::to_owned);
    if object.get("versionId").is_some_and(|v| !v.is_string()) {
        return None;
    }
    let (skill_id, slug, name) = (text("skillId")?, text("slug")?, text("name")?);
    text("bundleSha256")?;
    text("receiptId")?;
    let Some(Value::Number(version)) = object.get("version") else { return None };
    let mut files = BTreeMap::new();
    for (key, hash) in object.get("files")?.as_object()? {
        files.insert(key.clone(), hash.as_str()?.to_owned());
    }
    let enabled = match object.get("enabled") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return None,
    };
    let description = match object.get("description") {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return None,
    };
    let folders = match object.get("folders") {
        None => None,
        Some(Value::Array(list)) => {
            let mut out = Vec::new();
            for item in list {
                let folder = item.as_str()?;
                if !folder.starts_with(&format!("{slug}-")) || !SKILL_FOLDER.is_match(folder) {
                    return None;
                }
                out.push(folder.to_owned());
            }
            Some(out)
        }
        Some(_) => return None,
    };
    Some(LockEntry { skill_id, slug, name, version: version.clone(), files, enabled, description, folders })
}

fn parse_lock(text: &str) -> Result<SkillsLock, ServiceError> {
    let invalid = || ServiceError::failed(LOCK_INVALID);
    // A file that is not JSON fails with the parser's own text, like `JSON.parse`.
    let value: Value = serde_json::from_str(text).map_err(|e| ServiceError::failed(e.to_string()))?;
    let valid_head = value.get("version").and_then(Value::as_f64) == Some(1.0) && value.get("skills").is_some_and(Value::is_object);
    if !valid_head {
        return Err(invalid());
    }
    let top: Top = serde_json::from_str(text).map_err(|_| invalid())?;
    let mut skills = Vec::new();
    for (key, value) in top.skills.ok_or_else(invalid)?.0 {
        skills.push((key, lock_entry(&value).ok_or_else(invalid)?));
    }
    Ok(SkillsLock { skills })
}

pub fn lock_path(workspace: &Path) -> PathBuf {
    workspace.join(".codebot").join("skills-lock.json")
}

/// `readLock(workspace)`: a missing file is an empty lock; an invalid one fails.
pub fn read_lock(workspace: &Path) -> Result<SkillsLock, ServiceError> {
    let bytes = match std::fs::read(lock_path(workspace)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(SkillsLock::default()),
        Err(error) => return Err(error.into()),
    };
    parse_lock(&String::from_utf8_lossy(&bytes))
}

/// `readPackFolders(workspace)`: slug to extra folders of skill packs.
pub fn read_pack_folders(workspace: &Path) -> Result<BTreeMap<String, Vec<String>>, ServiceError> {
    Ok(read_lock(workspace)?
        .skills
        .into_iter()
        .filter_map(|(_, entry)| entry.folders.map(|folders| (entry.slug, folders)))
        .collect())
}

/// `lockedSlugs(lock)`.
pub fn locked_slugs(lock: &SkillsLock) -> BTreeSet<String> {
    lock.skills.iter().flat_map(|(_, entry)| entry.all_folders()).collect()
}

fn target_directories(workspace: &Path, slug: &str) -> [PathBuf; 2] {
    [workspace.join(MANAGED_SKILL_FOLDERS[0]).join(slug), workspace.join(MANAGED_SKILL_FOLDERS[1]).join(slug)]
}

fn disabled_directory(workspace: &Path, slug: &str) -> PathBuf {
    workspace.join(".codebot").join("skills-disabled").join(slug)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// `skillFolders(slug, files, children)`: the locked files grouped by the folder they are installed in.
fn skill_folders(slug: &str, files: &BTreeMap<String, String>, children: &[String]) -> Vec<(String, BTreeMap<String, String>)> {
    let mut folders: Vec<(String, BTreeMap<String, String>)> = vec![(slug.to_owned(), BTreeMap::new())];
    for (path, value) in files {
        let parts: Vec<&str> = path.split('/').collect();
        let child = parts.get(1).copied().unwrap_or("");
        let nested = parts[0] == "skills" && children.iter().any(|c| c == child);
        let folder = if nested { child.to_owned() } else { slug.to_owned() };
        let key = if nested { parts[2.min(parts.len())..].join("/") } else { path.clone() };
        match folders.iter_mut().find(|(name, _)| *name == folder) {
            Some((_, bucket)) => bucket.insert(key, value.clone()),
            None => {
                folders.push((folder, BTreeMap::from([(key, value.clone())])));
                None
            }
        };
    }
    folders
}

/// `hasUnexpectedSkillFiles(root, expected)`: a link, an odd entry or a file the lock does not list.
fn has_unexpected_files(root: &Path, directory: &Path, expected: &BTreeMap<String, String>) -> std::io::Result<bool> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let name = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Ok(true);
        }
        if kind.is_dir() {
            if catalog::is_runtime_cache_folder(&file_name) {
                continue;
            }
            if has_unexpected_files(root, &path, expected)? {
                return Ok(true);
            }
        } else if !kind.is_file() || (!expected.contains_key(&name) && file_name != FINDER_METADATA_FILE) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FolderState {
    Installed,
    Modified,
    NeedsRepair,
}

/// `installedFolderState(workspace, folder, files, enabled)`.
fn folder_state(workspace: &Path, folder: &str, files: &BTreeMap<String, String>, enabled: bool) -> FolderState {
    let roots = if enabled { target_directories(workspace, folder).to_vec() } else { vec![disabled_directory(workspace, folder)] };
    let mut complete = 0;
    let mut missing = false;
    for target in &roots {
        if std::fs::symlink_metadata(target).is_err() {
            continue;
        }
        complete += 1;
        if has_unexpected_files(target, target, files).unwrap_or(true) {
            return FolderState::Modified;
        }
        for (name, hash) in files {
            if is_runtime_cache_file(name) {
                continue;
            }
            match std::fs::read(PathBuf::from(format!("{}/{name}", target.to_string_lossy()))) {
                Ok(bytes) => {
                    if sha256_hex(&bytes) != *hash {
                        return FolderState::Modified;
                    }
                }
                Err(error) if error.kind() == ErrorKind::NotFound => missing = true,
                Err(_) => return FolderState::Modified,
            }
        }
    }
    let expected = if enabled { 2 } else { 1 };
    if complete == expected && !missing { FolderState::Installed } else { FolderState::NeedsRepair }
}

/// `installedState(workspace, entry)`: "installed", "modified" or "needs-repair".
pub fn installed_state(workspace: &Path, entry: &LockEntry) -> &'static str {
    let mut state = "installed";
    let children = entry.folders.clone().unwrap_or_default();
    for (folder, files) in skill_folders(&entry.slug, &entry.files, &children) {
        match folder_state(workspace, &folder, &files, entry.is_enabled()) {
            FolderState::Modified => return "modified",
            FolderState::NeedsRepair => state = "needs-repair",
            FolderState::Installed => {}
        }
    }
    state
}

/// `trimmedSkillDescription(value)`.
fn trimmed_description(value: &str) -> Option<String> {
    let description = catalog::js_trim(value);
    (!description.is_empty() && js_len(description) <= catalog::SKILL_DESCRIPTION_MAX_LENGTH).then(|| description.to_owned())
}

/// `parseSkillMarkdownDescription(text)`; an unreadable frontmatter counts as no description.
fn markdown_description(text: &str) -> Option<String> {
    let found = SKILL_FRONTMATTER.captures(text)?;
    let metadata: serde_yaml_ng::Value = serde_yaml_ng::from_str(found.get(1).map_or("", |m| m.as_str())).ok()?;
    let description = metadata.as_mapping()?.get("description")?.as_str()?;
    trimmed_description(description)
}

/// `installedSkillDescription(workspace, entry)`: the stored one, else the SKILL.md frontmatter of the first copy.
fn installed_description(workspace: &Path, entry: &LockEntry) -> Option<String> {
    if let Some(stored) = entry.description.as_deref().and_then(trimmed_description) {
        return Some(stored);
    }
    let roots = if entry.is_enabled() { target_directories(workspace, &entry.slug).to_vec() } else { vec![disabled_directory(workspace, &entry.slug)] };
    roots.iter().find_map(|root| {
        let bytes = std::fs::read(root.join("SKILL.md")).ok()?;
        markdown_description(&String::from_utf8_lossy(&bytes))
    })
}

/// `toInstalledSkill(entry, availableVersion, state, description)`.
fn to_installed_skill(entry: &LockEntry, available: f64, state: &str, description: Option<String>) -> Value {
    let resolved = if state == "installed" && available > entry.version_f64() { "update-available" } else { state };
    let shown = description.as_deref().and_then(trimmed_description).or_else(|| entry.description.as_deref().and_then(trimmed_description));
    let mut skill = Map::new();
    skill.insert("skillId".into(), json!(entry.skill_id));
    skill.insert("slug".into(), json!(entry.slug));
    skill.insert("name".into(), json!(entry.name));
    skill.insert("installedVersion".into(), Value::Number(entry.version.clone()));
    skill.insert("availableVersion".into(), serde_json::Number::from_f64(available).map_or(Value::Null, Value::Number));
    skill.insert("state".into(), json!(resolved));
    skill.insert("enabled".into(), json!(entry.is_enabled()));
    skill.insert("origin".into(), json!(if entry.skill_id.starts_with("local-skill-") { "local" } else { "marketplace" }));
    if let Some(text) = shown {
        skill.insert("description".into(), json!(text));
    }
    Value::Object(skill)
}

/// `listInstalled(agentId)`: locked skills with their state, then skills found in folders. `available` tells the
/// newest version the catalog offers for a skill id (`None`: unknown, so the installed version counts).
pub fn list_installed(
    workspace: &Path,
    provider: &catalog::FolderProvider,
    available: &dyn Fn(&str) -> Option<f64>,
) -> Result<Vec<Value>, ServiceError> {
    let lock = read_lock(workspace)?;
    let mut installed: Vec<Value> = Vec::new();
    for (_, entry) in &lock.skills {
        let newest = available(&entry.skill_id).unwrap_or_else(|| entry.version_f64());
        let state = installed_state(workspace, entry);
        installed.push(to_installed_skill(entry, newest, state, installed_description(workspace, entry)));
    }
    for skill in catalog::list_folder_skills(workspace, provider, &locked_slugs(&lock)) {
        installed.push(serde_json::to_value(skill).map_err(|e| ServiceError::failed(e.to_string()))?);
    }
    // `localeCompare` in TS is ICU based; this is the closest cheap match (case-insensitive, then case).
    let name = |v: &Value| v["name"].as_str().unwrap_or_default().to_owned();
    installed.sort_by(|a, b| name(a).to_lowercase().cmp(&name(b).to_lowercase()).then_with(|| name(b).cmp(&name(a))));
    Ok(installed)
}
