//! The renderer's own data: localStorage (94 keys of the app origin `codebot-app://app`, four of them user content:
//! composer drafts, queued edits, temporary projects) and the IndexedDB database `codebot-backdrops` (uploaded
//! backdrop files, no other copy). Chromium keeps both in LevelDB inside `userData`; the system webview of the Tauri
//! app (WKWebView, WebView2, WebKitGTK) has its own store, so the values must be carried over.
//!
//! Extraction (in the migration): the values go to `migration/renderer/` (`local-storage.jsonl`, and
//! `backdrops/manifest.json` with one file per backdrop), each checked against the source after writing.
//! Seeding (in the Tauri shell, at the first window): [`seed_script`] gives an initialization script that writes
//! the localStorage values that the new store does not have yet (synchronously, before the app's own scripts run)
//! and the backdrops (through the `migration_renderer_backdrop` command), then reports through
//! `migration_renderer_seeded`; [`confirm_seed`] records that report.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::chromium::local_storage;
use crate::fsutil::{sha256_bytes, sha256_file, write_atomic};
use crate::indexeddb;
use crate::js_string::JsString;

pub const RENDERER_DIR: &str = "renderer";
pub const LOCAL_STORAGE_FILE: &str = "local-storage.jsonl";
pub const BACKDROPS_DIR: &str = "backdrops";
pub const BACKDROP_MANIFEST: &str = "manifest.json";
pub const SEED_RECORD: &str = "seeded.json";
/// The localStorage key the seed script sets once the values are written (value: the migration id).
pub const SEED_MARK: &str = "codebot:migration:renderer-seed";
/// Tauri commands the shell registers for the seed script.
pub const BACKDROP_COMMAND: &str = "migration_renderer_backdrop";
pub const SEEDED_COMMAND: &str = "migration_renderer_seeded";

/// Keys whose loss loses what the user wrote; they are seeded first, so a full store (WebKit allows 5 MB per origin,
/// Chromium 10 MB) refuses only less important values.
pub const USER_CONTENT_KEYS: &[&str] =
    &["codebot:composer-drafts", "codebot:queue-edit", "codebot:thread-queue-edit", "codebot:projects-temporary:v2"];
/// Prefixes of values that are only mirrors or caches of data the app has elsewhere; seeded last.
const CACHE_PREFIXES: &[&str] = &["codebot.", "codebot:remote-frame:"];

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LocalStorageResult {
    pub origin: String,
    pub keys: u32,
    pub utf16_bytes: u64,
    pub user_content_keys: Vec<String>,
    pub lone_surrogate_values: u32,
    pub other_origins: BTreeMap<String, u32>,
    pub used_manifest: bool,
    pub problems: Vec<String>,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackdropEntry {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub mime_type: String,
    pub created_at: f64,
    pub size: u64,
    pub sha256: String,
    pub file: String,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BackdropsResult {
    pub found: u32,
    pub extracted: u32,
    pub bytes: u64,
    pub problems: Vec<String>,
}

fn renderer_dir(migration_dir: &Path) -> PathBuf {
    migration_dir.join(RENDERER_DIR)
}

/// Order of seeding: user content, then other keys, then caches; each group in key order.
fn seed_rank(key: &JsString) -> u8 {
    let text = key.to_string_lossy();
    if USER_CONTENT_KEYS.contains(&text.as_str()) {
        0
    } else if CACHE_PREFIXES.iter().any(|p| text.starts_with(p)) {
        2
    } else {
        1
    }
}

/// Reads `Local Storage/leveldb` of `user_data` and writes the items of `origin` to the renderer folder.
pub fn extract_local_storage(user_data: &Path, migration_dir: &Path, origin: &str) -> Result<LocalStorageResult, String> {
    let dir = user_data.join("Local Storage").join("leveldb");
    let read = local_storage::read(&dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let empty = BTreeMap::new();
    let items = read.origin(origin).unwrap_or(&empty);
    let mut ordered: Vec<(&JsString, &JsString)> = items.iter().collect();
    ordered.sort_by_key(|(k, _)| seed_rank(k));
    let mut body = String::new();
    for (key, value) in &ordered {
        body.push('[');
        body.push_str(&key.to_json());
        body.push(',');
        body.push_str(&value.to_json());
        body.push_str("]\n");
    }
    let header = serde_json::json!({
        "format": 1,
        "origin": origin,
        "count": ordered.len(),
        "sha256": sha256_bytes(body.as_bytes()),
    });
    let text = format!("{header}\n{body}");
    let path = renderer_dir(migration_dir).join(LOCAL_STORAGE_FILE);
    write_atomic(&path, text.as_bytes()).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    let written = read_local_storage_file(&path)?;
    let source: Vec<(JsString, JsString)> = ordered.iter().map(|(k, v)| ((*k).clone(), (*v).clone())).collect();
    if written != source {
        return Err("the written localStorage file does not match the source".to_owned());
    }
    Ok(LocalStorageResult {
        origin: origin.to_owned(),
        keys: u32::try_from(source.len()).unwrap_or(u32::MAX),
        utf16_bytes: source.iter().map(|(k, v)| 2 * (k.len() + v.len()) as u64).sum(),
        user_content_keys: USER_CONTENT_KEYS
            .iter()
            .filter(|k| items.contains_key(&JsString::from_str_units(k)))
            .map(|k| (*k).to_owned())
            .collect(),
        lone_surrogate_values: u32::try_from(source.iter().filter(|(k, v)| k.has_lone_surrogate() || v.has_lone_surrogate()).count())
            .unwrap_or(u32::MAX),
        other_origins: read
            .origins
            .iter()
            .filter(|(o, _)| o.as_str() != origin)
            .map(|(o, items)| (o.clone(), u32::try_from(items.len()).unwrap_or(u32::MAX)))
            .collect(),
        used_manifest: read.used_manifest,
        problems: read.problems,
        sha256: sha256_bytes(body.as_bytes()),
    })
}

/// Reads a `local-storage.jsonl` file back (and checks its header).
pub fn read_local_storage_file(path: &Path) -> Result<Vec<(JsString, JsString)>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let (header, body) = text.split_once('\n').ok_or("the localStorage file has no header")?;
    let header: serde_json::Value = serde_json::from_str(header).map_err(|e| format!("bad header: {e}"))?;
    if header["sha256"].as_str() != Some(sha256_bytes(body.as_bytes()).as_str()) {
        return Err("the localStorage file is damaged (hash mismatch)".to_owned());
    }
    let mut out = Vec::new();
    for line in body.lines() {
        out.push(parse_pair(line).ok_or_else(|| "bad line in the localStorage file".to_owned())?);
    }
    if header["count"].as_u64() != Some(out.len() as u64) {
        return Err("the localStorage file has the wrong count".to_owned());
    }
    Ok(out)
}

fn parse_pair(line: &str) -> Option<(JsString, JsString)> {
    let inner = line.strip_prefix('[')?.strip_suffix(']')?;
    let split = string_end(inner)?;
    let (key, rest) = inner.split_at(split);
    let value = rest.strip_prefix(',')?;
    Some((JsString::from_json(key)?, JsString::from_json(value)?))
}

/// The byte length of the JSON string literal at the start of `text`.
fn string_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// Reads the `codebot-backdrops` IndexedDB database of `origin` and copies each backdrop file out.
pub fn extract_backdrops(user_data: &Path, migration_dir: &Path, origin: &str) -> BackdropsResult {
    let mut result = BackdropsResult::default();
    let records = match indexeddb::read_backdrops(user_data, origin) {
        Ok(read) => {
            result.problems.extend(read.problems);
            read.backdrops
        }
        Err(problem) => {
            result.problems.push(problem);
            return result;
        }
    };
    let dir = renderer_dir(migration_dir).join(BACKDROPS_DIR);
    let mut manifest = Vec::new();
    for (index, record) in records.into_iter().enumerate() {
        result.found += 1;
        let file = format!("{index:02}.bin");
        let bytes = match std::fs::read(&record.blob_path) {
            Ok(bytes) => bytes,
            Err(error) => {
                result.problems.push(format!("backdrop {:?}: cannot read its file: {error}", record.id));
                continue;
            }
        };
        if bytes.len() as u64 != record.size {
            result.problems.push(format!("backdrop {:?}: file has {} bytes, the record says {}", record.id, bytes.len(), record.size));
            continue;
        }
        let target = dir.join(&file);
        if let Err(error) = write_atomic(&target, &bytes) {
            result.problems.push(format!("backdrop {:?}: cannot write {}: {error}", record.id, target.display()));
            continue;
        }
        let hash = sha256_bytes(&bytes);
        match sha256_file(&target) {
            Ok((size, written)) if size == record.size && written == hash => {}
            _ => {
                result.problems.push(format!("backdrop {:?}: the copy does not match", record.id));
                continue;
            }
        }
        result.extracted += 1;
        result.bytes += record.size;
        manifest.push(BackdropEntry {
            id: record.id,
            name: record.name,
            kind: record.kind,
            mime_type: record.mime_type,
            created_at: record.created_at,
            size: record.size,
            sha256: hash,
            file,
        });
    }
    let text = serde_json::to_string_pretty(&manifest).unwrap_or_else(|_| "[]".to_owned());
    if let Err(error) = write_atomic(&dir.join(BACKDROP_MANIFEST), text.as_bytes()) {
        result.problems.push(format!("cannot write the backdrop list: {error}"));
    }
    result
}

pub fn read_backdrop_manifest(migration_dir: &Path) -> Vec<BackdropEntry> {
    let path = renderer_dir(migration_dir).join(BACKDROPS_DIR).join(BACKDROP_MANIFEST);
    std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The bytes of one extracted backdrop, checked against the manifest (for the `migration_renderer_backdrop`
/// command).
pub fn backdrop_bytes(migration_dir: &Path, id: &str) -> Result<Vec<u8>, String> {
    let entry = read_backdrop_manifest(migration_dir).into_iter().find(|b| b.id == id).ok_or("no such backdrop")?;
    let bytes = std::fs::read(renderer_dir(migration_dir).join(BACKDROPS_DIR).join(&entry.file))
        .map_err(|e| format!("cannot read the backdrop: {e}"))?;
    if sha256_bytes(&bytes) != entry.sha256 {
        return Err("the backdrop file is damaged".to_owned());
    }
    Ok(bytes)
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedReport {
    pub id: String,
    pub added: u32,
    pub kept: u32,
    pub failed: u32,
    #[serde(default)]
    pub failed_keys: Vec<String>,
    pub backdrops_added: u32,
    pub backdrops_kept: u32,
    pub backdrop_failures: u32,
    #[serde(default)]
    pub already_seeded: bool,
    /// The script reached localStorage and set its mark (false when the webview gave no localStorage).
    #[serde(default)]
    pub local_seeded: bool,
}

impl SeedReport {
    /// True when this report shows that the localStorage values were written (or were there already). A report of
    /// a window without localStorage (all counts zero) does not count, so a later window seeds them.
    pub fn local_done(&self) -> bool {
        self.local_seeded || self.already_seeded || self.added + self.kept + self.failed > 0
    }
}

/// Records the report of the seed script (`migration_renderer_seeded`). The backdrops count as done only when none
/// failed; the localStorage part is done once the script has written it ([`SeedReport::local_done`]; its mark
/// stops a second run).
pub fn confirm_seed(migration_dir: &Path, report: &SeedReport) -> Result<(), String> {
    let path = renderer_dir(migration_dir).join(SEED_RECORD);
    let mut history: Vec<SeedReport> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    history.push(report.clone());
    let text = serde_json::to_string_pretty(&history).map_err(|e| e.to_string())?;
    write_atomic(&path, text.as_bytes()).map_err(|e| e.to_string())
}

fn seed_history(migration_dir: &Path) -> Vec<SeedReport> {
    std::fs::read(renderer_dir(migration_dir).join(SEED_RECORD)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The initialization script for the app's windows, or None when there is nothing (left) to seed. `migration_id`
/// is the id of the finished migration (`engine::finished_run`); `origins` are the app's own origins in the
/// webview (for example `tauri://localhost`, `http://tauri.localhost`): on any other page the script does nothing.
pub fn seed_script(migration_dir: &Path, migration_id: &str, origins: &[&str]) -> Option<String> {
    let history = seed_history(migration_dir);
    let local_done = history.iter().any(|r| r.id == migration_id && r.local_done());
    let backdrops_done = history.iter().any(|r| r.id == migration_id && r.backdrop_failures == 0);
    let items = if local_done {
        Vec::new()
    } else {
        read_local_storage_file(&renderer_dir(migration_dir).join(LOCAL_STORAGE_FILE)).unwrap_or_default()
    };
    let backdrops = if backdrops_done { Vec::new() } else { read_backdrop_manifest(migration_dir) };
    if items.is_empty() && backdrops.is_empty() {
        return None;
    }
    let mut pairs = String::from("[");
    for (i, (key, value)) in items.iter().enumerate() {
        if i > 0 {
            pairs.push(',');
        }
        pairs.push('[');
        pairs.push_str(&key.to_json());
        pairs.push(',');
        pairs.push_str(&value.to_json());
        pairs.push(']');
    }
    pairs.push(']');
    let backdrop_list = serde_json::to_string(
        &backdrops
            .iter()
            .map(|b| serde_json::json!({"id": b.id, "name": b.name, "kind": b.kind, "mimeType": b.mime_type, "createdAt": b.created_at}))
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| "[]".to_owned());
    let origins = serde_json::to_string(origins).unwrap_or_else(|_| "[]".to_owned());
    let values = [
        ("__ORIGINS__", origins),
        ("__MIGRATION_ID__", JsString::from_str_units(migration_id).to_json()),
        ("__MARK__", JsString::from_str_units(SEED_MARK).to_json()),
        ("__LOCAL_DONE__", if local_done { "true" } else { "false" }.to_owned()),
        ("__BACKDROP_COMMAND__", JsString::from_str_units(BACKDROP_COMMAND).to_json()),
        ("__SEEDED_COMMAND__", JsString::from_str_units(SEEDED_COMMAND).to_json()),
        ("__BACKDROPS__", backdrop_list),
        ("__ITEMS__", pairs),
    ];
    Some(fill(SEED_SCRIPT_TEMPLATE, &values))
}

/// Puts the values in place of the placeholders in one pass over the template, so a value that holds a
/// placeholder's name is never changed.
fn fill(template: &str, values: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(template.len() + values.iter().map(|(_, v)| v.len()).sum::<usize>());
    let mut rest = template;
    'outer: while !rest.is_empty() {
        for (name, value) in values {
            if let Some(after) = rest.strip_prefix(name) {
                out.push_str(value);
                rest = after;
                continue 'outer;
            }
        }
        let mut chars = rest.chars();
        if let Some(c) = chars.next() {
            out.push(c);
        }
        rest = chars.as_str();
    }
    out
}

const SEED_SCRIPT_TEMPLATE: &str = include_str!("seed-script.js");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_parse_back_with_commas_quotes_and_lone_surrogates() {
        let key = JsString::from_str_units("k,\"],[");
        let value = JsString(vec![0x61, 0xd800, 0x5c, 0x22]);
        let line = format!("[{},{}]", key.to_json(), value.to_json());
        assert_eq!(parse_pair(&line), Some((key, value)));
        assert_eq!(parse_pair("[\"a\"]"), None);
    }

    #[test]
    fn placeholders_inside_values_stay_as_they_are() {
        let out = fill("a __X__ b __Y__", &[("__X__", "__Y__".to_owned()), ("__Y__", "y".to_owned())]);
        assert_eq!(out, "a __Y__ b y");
    }

    #[test]
    fn a_window_without_local_storage_does_not_end_the_seed() {
        let dir = tempfile::tempdir().unwrap();
        let file = renderer_dir(dir.path()).join(LOCAL_STORAGE_FILE);
        let body = format!("[{},{}]\n", JsString::from_str_units("codebot:composer-drafts").to_json(), JsString::from_str_units("draft").to_json());
        let header = serde_json::json!({"format": 1, "origin": "codebot-app://app", "count": 1, "sha256": sha256_bytes(body.as_bytes())});
        write_atomic(&file, format!("{header}\n{body}").as_bytes()).unwrap();
        assert!(seed_script(dir.path(), "m1", &["tauri://localhost"]).is_some());
        confirm_seed(dir.path(), &SeedReport { id: "m1".into(), ..SeedReport::default() }).unwrap();
        assert!(seed_script(dir.path(), "m1", &["tauri://localhost"]).is_some(), "no localStorage in that window");
        confirm_seed(dir.path(), &SeedReport { id: "m1".into(), local_seeded: true, added: 1, ..SeedReport::default() }).unwrap();
        assert!(seed_script(dir.path(), "m1", &["tauri://localhost"]).is_none());
        assert!(seed_script(dir.path(), "m2", &["tauri://localhost"]).is_some(), "a follow-up run seeds again");
        let quota = SeedReport { id: "m3".into(), local_seeded: true, failed: 1, failed_keys: vec!["k".into()], ..SeedReport::default() };
        assert!(quota.local_done());
    }

    #[test]
    fn user_content_comes_first_and_caches_last() {
        let mut keys: Vec<JsString> =
            ["codebot.appearance", "codebot:left-panel-width", "codebot:composer-drafts", "zzz"].map(JsString::from_str_units).to_vec();
        keys.sort_by_key(seed_rank);
        let order: Vec<String> = keys.iter().map(JsString::to_string_lossy).collect();
        assert_eq!(order, ["codebot:composer-drafts", "codebot:left-panel-width", "zzz", "codebot.appearance"]);
    }
}
