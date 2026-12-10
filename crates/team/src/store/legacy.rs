//! The import of the version 1 host file (`codebot-team-server-v1.json`) of `TeamStore.initialize` in
//! `src/main/team-store.ts` (owner: SRV2): `#readLegacyRecordEffect`, `reconcileHost` (a three-way merge of the
//! host that was imported before, the host of the version 2 file and the version 1 file of now) and
//! `#adoptLegacyLogoEffect`. The merge works on the JSON values, as TypeScript does (`JSON.stringify` comparisons).
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::{Result, StoreError, StoreIo, StoredTeam};

/// The version 1 file and the logo folder next to it.
pub(super) struct Legacy {
    pub io: Box<dyn StoreIo>,
    pub logo_root: Option<PathBuf>,
}

/// `#readLegacyRecordEffect`: the host of the version 1 file and the SHA-256 (hex) of its text; `None` when there is
/// no file, or its text is not a version 1 host.
pub(super) fn read_record(legacy: &Legacy) -> Result<Option<(Value, String)>> {
    let Some(raw) = legacy.io.read().map_err(|error| StoreError::io(&error))? else { return Ok(None) };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else { return Ok(None) };
    if !is_stored_team(&value) {
        return Ok(None);
    }
    let fingerprint = Sha256::digest(raw.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(Some((value, fingerprint)))
}

/// `isStoredTeam(value)`.
pub(super) fn is_stored_team(value: &Value) -> bool {
    let Some(record) = value.as_object() else { return false };
    let text = |key: &str| record.get(key).is_some_and(Value::is_string);
    let list = |key: &str| record.get(key).is_some_and(Value::is_array);
    let logo_ok = match record.get("serverLogo") {
        None => true,
        Some(Value::Object(logo)) => {
            logo.get("version").is_some_and(Value::is_string)
                && logo
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .is_some_and(|mime| super::account::avatar_file_extension(mime).is_some())
        }
        Some(_) => false,
    };
    let rotation_ok = match record.get("pendingKeyRotation") {
        None => true,
        Some(Value::Object(pending)) => {
            pending.get("publicKey").is_some_and(Value::is_string)
                && pending.get("privateKey").is_some_and(Value::is_string)
                && pending.get("handover").is_some_and(Value::is_object)
        }
        Some(_) => false,
    };
    record.get("version") == Some(&json!(1))
        && text("serverId")
        && text("serverName")
        && text("publicKey")
        && text("privateKey")
        && list("members")
        && list("invites")
        && list("sessions")
        && logo_ok
        && rotation_ok
}

/// The JSON value of a stored host.
pub(super) fn host_value(host: &StoredTeam) -> Value {
    serde_json::to_value(host).unwrap_or(Value::Null)
}

/// `sameValue(left, right)`: `JSON.stringify(left ?? null) === JSON.stringify(right ?? null)`.
fn same(left: Option<&Value>, right: Option<&Value>) -> bool {
    let text = |value: Option<&Value>| value.map_or_else(|| "null".to_string(), Value::to_string);
    text(left) == text(right)
}

/// `pickChanged(baseline, mine, theirs)`.
fn pick<'a>(baseline: Option<&'a Value>, mine: Option<&'a Value>, theirs: Option<&'a Value>) -> Option<&'a Value> {
    if same(theirs, baseline) { mine } else { theirs }
}

/// `reconcileHost(baseline, mine, theirs)`.
pub(super) fn reconcile_host(baseline: &Value, mine: &Value, theirs: &Value) -> Value {
    let field = |value: &Value, key: &str| value.get(key).cloned();
    let mut merged = mine.as_object().cloned().unwrap_or_default();
    let set = |merged: &mut Map<String, Value>, key: &str, value: Option<Value>| match value {
        Some(value) => {
            merged.insert(key.to_string(), value);
        }
        None => {
            merged.shift_remove(key);
        }
    };
    for key in ["serverName", "enabledOnLaunch"] {
        let value = pick(baseline.get(key), mine.get(key), theirs.get(key)).cloned();
        set(&mut merged, key, value);
    }
    let list = |value: &Value, key: &str| field(value, key).and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let members = reconcile_members(&list(baseline, "members"), &list(mine, "members"), &list(theirs, "members"));
    merged.insert("members".into(), Value::Array(members));
    for key in ["invites", "sessions"] {
        let entries = reconcile_entries(&list(baseline, key), &list(mine, key), &list(theirs, key));
        merged.insert(key.into(), Value::Array(entries));
    }
    for key in ["serverLogo", "serverAppearance"] {
        let value = pick(baseline.get(key), mine.get(key), theirs.get(key)).cloned();
        set(&mut merged, key, value);
    }
    Value::Object(merged)
}

fn id_of(entry: &Value) -> Option<&str> {
    entry.get("id").and_then(Value::as_str)
}

/// `reconcileMembers`: the merged members keep the account of this side.
fn reconcile_members(baseline: &[Value], mine: &[Value], theirs: &[Value]) -> Vec<Value> {
    reconcile_entries(baseline, mine, theirs)
        .into_iter()
        .map(|member| {
            let ours = mine.iter().find(|candidate| id_of(candidate) == id_of(&member));
            match ours.and_then(|ours| ours.get("accountId")).filter(|id| id.as_str().is_some_and(|id| !id.is_empty())) {
                Some(account) => {
                    let mut member = member.as_object().cloned().unwrap_or_default();
                    member.insert("accountId".into(), account.clone());
                    Value::Object(member)
                }
                None => member,
            }
        })
        .collect()
}

/// `reconcileEntries(baseline, mine, theirs)` of entries with an `id`.
fn reconcile_entries(baseline: &[Value], mine: &[Value], theirs: &[Value]) -> Vec<Value> {
    let mut merged = Vec::new();
    let mut seen: Vec<Option<&str>> = Vec::new();
    for entry in mine.iter().chain(theirs) {
        let id = id_of(entry);
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        let ours = mine.iter().find(|candidate| id_of(candidate) == id);
        let other = theirs.iter().find(|candidate| id_of(candidate) == id);
        let known = baseline.iter().rev().find(|candidate| id_of(candidate) == id);
        if known.is_some() && (ours.is_none() || other.is_none()) {
            continue;
        }
        match (known, ours, other) {
            (Some(known), Some(ours), Some(other)) => merged.push(reconcile_fields(known, ours, other)),
            _ => merged.push(ours.or(other).unwrap_or(entry).clone()),
        }
    }
    merged
}

/// `reconcileFields(baseline, mine, theirs)`: a field that the other side did not change keeps this side's value.
fn reconcile_fields(baseline: &Value, mine: &Value, theirs: &Value) -> Value {
    let empty = Map::new();
    let before = baseline.as_object().unwrap_or(&empty);
    let ours = mine.as_object().unwrap_or(&empty);
    let other = theirs.as_object().unwrap_or(&empty);
    let mut merged = ours.clone();
    for (key, value) in other {
        if same(Some(value), before.get(key)) {
            match ours.get(key) {
                Some(mine) => {
                    merged.insert(key.clone(), mine.clone());
                }
                None => {
                    merged.shift_remove(key);
                }
            }
        } else {
            merged.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in ours {
        if !other.contains_key(key) && before.contains_key(key) && same(Some(value), before.get(key)) {
            merged.shift_remove(key);
        }
    }
    Value::Object(merged)
}

/// `#adoptLegacyLogoEffect(record)`: the logo file of the imported host is copied next to the version 2 file (a
/// failed copy is ignored; a folder that cannot be made fails the start, as in TypeScript).
pub(super) fn adopt_logo(host: &StoredTeam, legacy_root: Option<&Path>, logo_root: Option<&Path>) -> Result<()> {
    let (Some(logo), Some(legacy_root), Some(logo_root)) = (host.server_logo.as_ref(), legacy_root, logo_root) else {
        return Ok(());
    };
    let (Some(version), Some(extension)) = (
        logo.get("version").and_then(Value::as_str),
        logo.get("mimeType").and_then(Value::as_str).and_then(super::account::avatar_file_extension),
    ) else {
        return Ok(());
    };
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(logo_root).map_err(|error| StoreError::io(&error))?;
    let name = format!("{version}.{extension}");
    let target = logo_root.join(&name);
    // `copyFile(from, to, COPYFILE_EXCL)`: never over an existing file.
    if !target.exists() {
        let _ = std::fs::copy(legacy_root.join(&name), &target);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_changed_on_one_side_wins_and_a_deleted_entry_stays_deleted() {
        let baseline = json!({ "serverName": "one", "enabledOnLaunch": false, "members": [{ "id": "a", "name": "x" }, { "id": "b" }], "invites": [], "sessions": [] });
        let mine = json!({ "serverName": "mine", "enabledOnLaunch": false, "members": [{ "id": "a", "name": "x", "accountId": "acc" }], "invites": [], "sessions": [] });
        let theirs = json!({ "serverName": "one", "enabledOnLaunch": true, "members": [{ "id": "a", "name": "y" }, { "id": "b" }, { "id": "c" }], "invites": [], "sessions": [], "serverLogo": { "version": "v", "mimeType": "image/png" } });
        let merged = reconcile_host(&baseline, &mine, &theirs);
        assert_eq!(merged["serverName"], json!("mine"));
        assert_eq!(merged["enabledOnLaunch"], json!(true));
        assert_eq!(merged["members"], json!([{ "id": "a", "name": "y", "accountId": "acc" }, { "id": "c" }]));
        assert_eq!(merged["serverLogo"], json!({ "version": "v", "mimeType": "image/png" }));
    }
}
