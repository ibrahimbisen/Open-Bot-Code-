//! The app's secrets stay where they are, sealed as they are: the Tauri app reads them with the same keys
//! (`codebot_os::safe_storage`: the Keychain item "OpenBot Code Safe Storage" on macOS, the `Local State` key under
//! DPAPI on Windows, the libsecret or KWallet password or the fixed key on Linux, and `secret-storage.key` for
//! "obk1" blobs). Nothing is sealed again, so the Electron app can still read every secret after a rollback.
//!
//! This step proves that: it finds each sealed value in the data folder (base64 text of a blob that starts with
//! "v10", "v11" or "obk1", inside a JSON store or as a whole file) and opens it with the keys, read only. Plain
//! text is dropped at once; the report has counts per file, never a value.
use std::collections::BTreeMap;
use std::path::Path;

use base64::Engine;
use codebot_os::safe_storage::{OsCryptKeys, crypto};

use crate::fsutil::RelPath;

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileSecrets {
    pub sealed: u32,
    pub opened: u32,
    /// Why some could not be opened (one line per kind of failure).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SecretsCheck {
    /// Whether the OS key was available (None: no key source was given, so "v10"/"v11" blobs were only counted).
    pub os_key: Option<Result<(), String>>,
    pub key_file: Option<Result<(), String>>,
    pub files: BTreeMap<RelPath, FileSecrets>,
}

impl SecretsCheck {
    pub fn sealed(&self) -> u32 {
        self.files.values().map(|f| f.sealed).sum()
    }
    pub fn opened(&self) -> u32 {
        self.files.values().map(|f| f.opened).sum()
    }
}

/// The keys the check uses: the OS keys (`Err` with the reason when they could not be read) and the key file.
pub struct Keys {
    pub os: Option<Result<OsCryptKeys, String>>,
}

const KEY_FILE: &str = "secret-storage.key";
/// Files larger than this are not scanned (no store of the app is near it).
const MAX_SCAN_BYTES: u64 = 64 * 1024 * 1024;
/// The first bytes of a file tell whether it can hold a sealed value (a raw blob, or text); pictures, media and
/// other binary files are not read further.
const SNIFF_BYTES: usize = 4096;

/// Sealed values stored in database columns (raw bytes): table and column.
pub const SEALED_COLUMNS: &[(&str, &str)] = &[("browser_proxies", "password")];

/// Scans the given files (paths below `root`) for sealed values and opens them; `from_databases` adds the raw
/// values read from database columns (by database file).
pub fn check(root: &Path, files: &[RelPath], from_databases: &[(RelPath, Vec<Vec<u8>>)], keys: &Keys) -> SecretsCheck {
    let key_file = read_key_file(&root.join(KEY_FILE));
    let mut out = SecretsCheck {
        os_key: keys.os.as_ref().map(|k| k.as_ref().map(|_| ()).map_err(Clone::clone)),
        key_file: key_file.as_ref().map(|k| k.as_ref().map(|_| ()).map_err(Clone::clone)),
        files: BTreeMap::new(),
    };
    for rel in files {
        let path = rel.join_to(root);
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if !meta.is_file() || meta.len() > MAX_SCAN_BYTES || meta.len() == 0 || !may_hold_sealed(&path) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else { continue };
        let mut blobs = Vec::new();
        collect_blobs(&bytes, &mut blobs);
        if !blobs.is_empty() {
            out.files.insert(rel.clone(), open_all(&blobs, keys, key_file.as_ref()));
        }
    }
    for (rel, blobs) in from_databases {
        let blobs: Vec<Vec<u8>> = blobs.iter().filter(|b| looks_sealed(b)).cloned().collect();
        if !blobs.is_empty() {
            out.files.insert(rel.clone(), open_all(&blobs, keys, key_file.as_ref()));
        }
    }
    out
}

fn open_all(blobs: &[Vec<u8>], keys: &Keys, key_file: Option<&Result<[u8; 32], String>>) -> FileSecrets {
    let mut result = FileSecrets::default();
    for blob in blobs {
        result.sealed += 1;
        match open(blob, keys, key_file) {
            Ok(()) => result.opened += 1,
            Err(reason) => {
                if !result.failures.contains(&reason) {
                    result.failures.push(reason);
                }
            }
        }
    }
    result
}

/// Reads the sealed columns of an open database (missing tables give nothing).
pub fn database_blobs(conn: &rusqlite::Connection) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for (table, column) in SEALED_COLUMNS {
        let sql = format!("SELECT \"{column}\" FROM \"{table}\" WHERE \"{column}\" IS NOT NULL");
        let Ok(mut statement) = conn.prepare(&sql) else { continue };
        let Ok(rows) = statement.query_map([], |row| row.get::<_, Vec<u8>>(0)) else { continue };
        out.extend(rows.flatten());
    }
    out
}

fn read_key_file(path: &Path) -> Option<Result<[u8; 32], String>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => return Some(Err(error.to_string())),
    };
    let key = crypto::node_base64_decode(&String::from_utf8_lossy(&bytes));
    Some(<[u8; 32]>::try_from(key.as_slice()).map_err(|_| "the key file does not hold a 32-byte key".to_owned()))
}

fn open(blob: &[u8], keys: &Keys, key_file: Option<&Result<[u8; 32], String>>) -> Result<(), String> {
    if blob.starts_with(crypto::OBK1) {
        let key = match key_file {
            Some(Ok(key)) => key,
            Some(Err(reason)) => return Err(format!("key file: {reason}")),
            None => return Err("an obk1 value but no secret-storage.key".to_owned()),
        };
        return crypto::obk1_open(key, blob).map(wipe).map_err(|e| format!("obk1: {e}"));
    }
    match &keys.os {
        None => Err("the OS key was not read".to_owned()),
        Some(Err(reason)) => Err(format!("OS key: {reason}")),
        Some(Ok(os)) => os.decrypt(blob).map(wipe).ok_or_else(|| "the OS key does not open this value".to_owned()),
    }
}

/// Overwrites opened plain text before its memory is freed (the check only needs to know that it opens).
pub fn wipe(mut plain: Vec<u8>) {
    plain.fill(0);
    std::hint::black_box(&plain);
}

/// True when the start of the file is a sealed blob or text (a JSON store, base64); false for binary files.
fn may_hold_sealed(path: &Path) -> bool {
    let mut head = vec![0u8; SNIFF_BYTES];
    let read = match std::fs::File::open(path).and_then(|mut f| read_up_to(&mut f, &mut head)) {
        Ok(read) => read,
        Err(_) => return false,
    };
    let head = &head[..read];
    if head.starts_with(crypto::V10) || head.starts_with(crypto::V11) || head.starts_with(crypto::OBK1) {
        return true;
    }
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(error) => error.error_len().is_none() && read == SNIFF_BYTES,
    }
}

fn read_up_to(file: &mut std::fs::File, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match std::io::Read::read(file, &mut buffer[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

fn looks_sealed(bytes: &[u8]) -> bool {
    (bytes.starts_with(crypto::V10) || bytes.starts_with(crypto::V11)) && bytes.len() >= 3 + 16
        || bytes.starts_with(crypto::OBK1) && bytes.len() >= 4 + 12 + 16
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let compact: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.len() < 24 || !compact.len().is_multiple_of(4) {
        return None;
    }
    base64::engine::general_purpose::STANDARD.decode(compact).ok()
}

/// Sealed blobs in a file: the whole file (raw or as base64 text), or each string of a JSON document.
fn collect_blobs(bytes: &[u8], out: &mut Vec<Vec<u8>>) {
    if looks_sealed(bytes) {
        out.push(bytes.to_vec());
        return;
    }
    let Ok(text) = std::str::from_utf8(bytes) else { return };
    if let Some(blob) = decode_base64(text.trim()).filter(|b| looks_sealed(b)) {
        out.push(blob);
        return;
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
        walk(&value, out);
    }
}

fn walk(value: &serde_json::Value, out: &mut Vec<Vec<u8>>) {
    match value {
        serde_json::Value::String(text) => {
            if let Some(blob) = decode_base64(text).filter(|b| looks_sealed(b)) {
                out.push(blob);
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
        serde_json::Value::Object(map) => map.values().for_each(|v| walk(v, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codebot_os::safe_storage::{Platform, test_keys};

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn opens_values_in_json_stores_and_whole_files_and_counts_failures() {
        let dir = tempfile::tempdir().unwrap();
        let keys = test_keys(Platform::Mac, "mock_password");
        let other = test_keys(Platform::Mac, "another_password");
        let file_key = [7u8; 32];
        std::fs::write(dir.path().join(KEY_FILE), format!("{}\n", b64(&file_key))).unwrap();
        let sealed = keys.encrypt(br#"{"values":{"API_KEY":"sk-test-not-real"}}"#).unwrap();
        let wrong = other.encrypt(b"x").unwrap();
        let obk1 = crypto::obk1_seal(&file_key, b"token", None);
        let store = serde_json::json!({
            "version": 1,
            "agents": [{"id": "a", "sealed": b64(&sealed)}, {"id": "b", "sealed": b64(&wrong)}],
            "plain": "aGVsbG8gd29ybGQgdGhpcyBpcyBwbGFpbg==",
            "file": b64(&obk1),
        });
        std::fs::write(dir.path().join("custom-agents.json"), store.to_string()).unwrap();
        std::fs::write(dir.path().join("codebot-central-auth-v1.bin"), b64(&sealed)).unwrap();
        std::fs::write(dir.path().join("plain.json"), r#"{"a":"b"}"#).unwrap();
        std::fs::create_dir(dir.path().join("live-page-previews")).unwrap();
        std::fs::write(dir.path().join("live-page-previews/p1"), keys.encrypt(b"<html>").unwrap()).unwrap();
        let files = ["custom-agents.json", "codebot-central-auth-v1.bin", "plain.json", "missing.json", "live-page-previews/p1"]
            .map(|n| RelPath(n.into()));
        let proxy = keys.encrypt(b"proxy-password").unwrap();
        let from_db = vec![(RelPath("codebot.db".into()), vec![proxy, b"not sealed".to_vec()])];
        let check = check(dir.path(), &files, &from_db, &Keys { os: Some(Ok(keys)) });
        assert_eq!(check.files[&RelPath("codebot.db".into())].opened, 1);
        assert_eq!(check.files[&RelPath("live-page-previews/p1".into())].opened, 1);
        let agents = &check.files[&RelPath("custom-agents.json".into())];
        assert_eq!((agents.sealed, agents.opened), (3, 2));
        assert_eq!(agents.failures.len(), 1);
        let auth = &check.files[&RelPath("codebot-central-auth-v1.bin".into())];
        assert_eq!((auth.sealed, auth.opened), (1, 1));
        assert!(!check.files.contains_key(&RelPath("plain.json".into())));
        assert_eq!(check.key_file, Some(Ok(())));
        let text = serde_json::to_string(&check).unwrap();
        assert!(!text.contains("sk-test-not-real") && !text.contains("token") && !text.contains("proxy-password"));
    }

    #[test]
    fn binary_files_are_not_read_and_text_and_raw_blobs_are() {
        let dir = tempfile::tempdir().unwrap();
        let keys = test_keys(Platform::Mac, "mock_password");
        let sealed = keys.encrypt(b"inside a picture").unwrap();
        let mut picture = vec![0x89, b'P', b'N', b'G', 0, 0, 0, 13];
        picture.extend_from_slice(&serde_json::json!({ "x": b64(&sealed) }).to_string().into_bytes());
        std::fs::write(dir.path().join("avatar.png"), &picture).unwrap();
        let mut long = String::from("{\"kk\":\"");
        long.push_str(&"é".repeat(SNIFF_BYTES));
        long.push_str("\",\"v\":\"");
        long.push_str(&b64(&sealed));
        long.push_str("\"}");
        std::fs::write(dir.path().join("long.json"), &long).unwrap();
        std::fs::write(dir.path().join("raw.bin"), &sealed).unwrap();
        let files = ["avatar.png", "long.json", "raw.bin"].map(|n| RelPath(n.into()));
        let check = check(dir.path(), &files, &[], &Keys { os: Some(Ok(keys)) });
        assert!(!check.files.contains_key(&RelPath("avatar.png".into())));
        assert_eq!(check.files[&RelPath("long.json".into())].opened, 1);
        assert_eq!(check.files[&RelPath("raw.bin".into())].opened, 1);
        let mut plain = b"secret".to_vec();
        plain.reserve(10);
        wipe(plain);
    }

    #[test]
    fn without_keys_values_are_counted_and_not_opened() {
        let dir = tempfile::tempdir().unwrap();
        let sealed = test_keys(Platform::Linux, "pw").encrypt(b"secret").unwrap();
        std::fs::write(dir.path().join("v.json"), serde_json::json!({ "x": b64(&sealed) }).to_string()).unwrap();
        let check = check(dir.path(), &[RelPath("v.json".into())], &[], &Keys { os: None });
        assert_eq!(check.sealed(), 1);
        assert_eq!(check.opened(), 0);
        let denied = super::check(dir.path(), &[RelPath("v.json".into())], &[], &Keys { os: Some(Err("denied".into())) });
        assert_eq!(denied.files[&RelPath("v.json".into())].failures, vec!["OS key: denied".to_owned()]);
    }
}
