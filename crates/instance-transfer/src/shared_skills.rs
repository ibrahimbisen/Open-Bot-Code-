//! The shared skills of the transfer (`#exportSharedSkills` and `#importSharedSkills` of
//! `instance-transfer-service.ts`): the skills of the library that no exported agent has, as `library/<slug>/...`.
//! Without the app's `SharedSkillsPort` there are none.
use std::collections::BTreeMap;

use codebot_app_catalog::agent_text::source_text;
use codebot_app_catalog::error::{ChannelError, Outcome};
use codebot_app_catalog::import::archive::{Archive, error_text, read_entries};
use codebot_catalog::skills::{is_unsafe_archive_path, read_skill_archive};
use serde_json::{Value, json};

use crate::manifest::{LIBRARY_FOLDER, SHARED_SKILL_BYTES, TRANSFER_SHARED_SKILLS};
use crate::parts::SharedSkillsPort;
use crate::zip::{ZipEntry, ZipStream, local_now_ms};

fn plain(message: impl Into<String>) -> ChannelError {
    ChannelError::plain(message)
}

/// `normalizedFiles(bytes)`: the files of a skill zip.
fn normalized_files(bytes: &[u8]) -> Outcome<BTreeMap<String, Vec<u8>>> {
    read_skill_archive(bytes).map(|archive| archive.files).map_err(|error| plain(error.to_string()))
}

/// `Object.keys(files).sort()`: by UTF-16 code units.
fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    names
}

/// `exportSharedSkills(agentIds, entries, warnings)`: the manifest list and the bytes. A failed read leaves them out
/// with a warning.
pub async fn export_shared_skills(
    port: Option<&dyn SharedSkillsPort>,
    agent_ids: &[String],
    entries: &mut Vec<ZipEntry>,
    warnings: &mut Vec<String>,
) -> (Vec<Value>, u64) {
    let Some(port) = port else { return (Vec::new(), 0) };
    let skipped = || source_text("error.import.transferSharedSkillsSkipped", &[]);
    let read: Outcome<(Vec<Value>, u64)> = async {
        let assigned = port.assigned(agent_ids).await.map_err(|error| plain(error.message))?;
        let listed = port.list().await.map_err(|error| plain(error.message))?;
        if !listed.unreadable.is_empty() {
            warnings.push(skipped());
        }
        let (mut shared, mut size) = (Vec::new(), 0u64);
        for skill in listed.skills.iter().filter(|skill| !assigned.contains(&skill.id)).take(TRANSFER_SHARED_SKILLS) {
            let bundle = port.bundle(&skill.id, skill.version).await.map_err(|error| plain(error.message))?;
            let mut files = normalized_files(&bundle)?;
            let names = sorted(files.keys().cloned().collect());
            let path = format!("{LIBRARY_FOLDER}/{}", skill.slug);
            if names.iter().any(|name| is_unsafe_archive_path(&format!("{path}/{name}"))) {
                warnings.push(skipped());
                continue;
            }
            shared.push(json!({ "slug": skill.slug, "name": skill.name, "path": path, "files": names }));
            for name in &names {
                let bytes = files.remove(name).unwrap_or_default();
                size += bytes.len() as u64;
                entries.push(ZipEntry { name: format!("{path}/{name}"), read: Box::new(move || Ok(bytes)), executable: None });
            }
        }
        Ok((shared, size))
    }
    .await;
    match read {
        Ok(found) => found,
        Err(_) => {
            warnings.push(skipped());
            (Vec::new(), 0)
        }
    }
}

fn same_files(a: &BTreeMap<String, Vec<u8>>, b: &BTreeMap<String, Vec<u8>>) -> bool {
    a.len() == b.len() && a.iter().all(|(name, bytes)| b.get(name) == Some(bytes))
}

/// `importSharedSkills(archive, values, warnings)`.
pub async fn import_shared_skills(
    port: Option<&dyn SharedSkillsPort>,
    archive: &Archive,
    values: &[Value],
    warnings: &mut Vec<String>,
) {
    let Some(port) = port else { return };
    let Ok(listed) = port.list().await else {
        warnings.push(source_text("error.import.transferSharedSkillsNotAdded", &[]));
        return;
    };
    let existing: std::collections::HashMap<&str, (&str, u64)> =
        listed.skills.iter().map(|skill| (skill.slug.as_str(), (skill.id.as_str(), skill.version))).collect();
    for value in values {
        let (Some(slug), Some(name), Some(folder), Some(list)) =
            (value["slug"].as_str(), value["name"].as_str(), value["path"].as_str(), value["files"].as_array())
        else {
            continue;
        };
        let names: Option<Vec<&str>> = list.iter().map(Value::as_str).collect();
        let Some(names) = names else { continue };
        if !folder.starts_with(&format!("{LIBRARY_FOLDER}/"))
            || is_unsafe_archive_path(folder)
            || names.iter().any(|file| is_unsafe_archive_path(&format!("{folder}/{file}")))
        {
            continue;
        }
        let name: String = {
            let units: Vec<u16> = name.encode_utf16().take(80).collect();
            String::from_utf16_lossy(&units)
        };
        let result: Outcome<()> = async {
            let paths: Vec<String> = names.iter().map(|file| format!("{folder}/{file}")).collect();
            let read = read_entries(archive, paths.iter().map(String::as_str), SHARED_SKILL_BYTES as u64)?;
            let mut zip = ZipStream::new(Vec::new(), Box::new(local_now_ms));
            let mut packed = std::collections::HashSet::new();
            for (file, path) in names.iter().zip(&paths) {
                let Some(bytes) = read.get(path) else {
                    return Err(plain(source_text("error.skill.zipInvalid", &[])));
                };
                if packed.insert(*file) {
                    zip.add(file, bytes, None).map_err(|error| plain(error.to_string()))?;
                }
            }
            let bytes = zip.finish().map_err(|error| plain(error.to_string()))?;
            let files = normalized_files(&bytes)?;
            if let Some((id, version)) = existing.get(slug) {
                let current = port.bundle(id, *version).await.map_err(|error| plain(error.message))?;
                if !same_files(&files, &normalized_files(&current)?) {
                    warnings.push(source_text(
                        "error.import.transferSettingSkipped",
                        &[("name", &name), ("reason", &source_text("error.import.transferSharedSkillExists", &[]))],
                    ));
                }
                return Ok(());
            }
            port.add(bytes).await.map_err(|error| plain(error.message))
        }
        .await;
        if let Err(error) = result {
            warnings.push(source_text(
                "error.import.transferSettingSkipped",
                &[("name", &name), ("reason", &error_text(&error))],
            ));
        }
    }
}
