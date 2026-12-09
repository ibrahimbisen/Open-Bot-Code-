//! Windows: the `safeStorage` master key in `<userData>/Local State` (`OSCryptImpl::Init` and
//! `InitWithExistingKey`, os_crypt_win.cc).
//!
//! `os_crypt.encrypted_key` is base64("DPAPI" + DPAPI blob of 32 random bytes); `os_crypt.audit_enabled` records
//! that the blob was made with `CRYPTPROTECT_AUDIT`. Chromium's rules:
//! - no key (or the empty default): make a new key and store it;
//! - not base64 or no "DPAPI" header: encryption is not available (nothing is written);
//! - DPAPI cannot open it (the user's password was reset by an administrator): make a new key;
//! - opened, `audit_enabled` not true: wrap the key again (with the audit flag) and set `audit_enabled`.
//!
//! In hosted mode (`create` false) Rust only reads. Differences, both harmless for reading: Rust wraps a new key
//! without a description and without `CRYPTPROTECT_AUDIT` (it uses `crate::windows::dpapi_protect`), so it writes
//! `audit_enabled: false` and Electron re-wraps the key with the audit flag at its next start; and Rust does not
//! re-wrap an old key itself. A `Local State` that is not JSON is left as it is (Chromium would start again with
//! empty prefs): Rust reports the key as missing instead of overwriting the user's file.
use base64::Engine;
use serde_json::{Map, Value};
use std::path::Path;

pub const LOCAL_STATE_FILE: &str = "Local State";
const DPAPI_HEADER: &[u8] = b"DPAPI";

/// DPAPI for the current user.
pub trait Dpapi: Send + Sync {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>, String>;
    fn unprotect(&self, blob: &[u8]) -> Result<Vec<u8>, String>;
}

/// `CryptProtectData` / `CryptUnprotectData` (crate::windows).
#[cfg(windows)]
pub struct SystemDpapi;

#[cfg(windows)]
impl Dpapi for SystemDpapi {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>, String> {
        crate::windows::dpapi_protect(plain).map_err(|e| e.to_string())
    }
    fn unprotect(&self, blob: &[u8]) -> Result<Vec<u8>, String> {
        crate::windows::dpapi_unprotect(blob).map_err(|e| e.to_string())
    }
}

/// No DPAPI (tests and other systems): every call fails.
pub struct NoDpapi;

impl Dpapi for NoDpapi {
    fn protect(&self, _plain: &[u8]) -> Result<Vec<u8>, String> {
        Err("DPAPI is not available.".to_owned())
    }
    fn unprotect(&self, _blob: &[u8]) -> Result<Vec<u8>, String> {
        Err("DPAPI is not available.".to_owned())
    }
}

/// `OSCrypt::InitResult` of `InitWithExistingKey`.
#[derive(Debug, PartialEq, Eq)]
pub enum ExistingKey {
    Found { key: [u8; 32], audit_enabled: bool },
    Missing,
    InvalidFormat,
    DecryptionFailed,
}

/// The `os_crypt` dictionary of a parsed `Local State`.
fn os_crypt(state: &Value) -> Option<&Map<String, Value>> {
    state.get("os_crypt").and_then(Value::as_object)
}

/// `InitWithExistingKey`, reading only. A value of another type than text counts as missing (PrefService falls back
/// to the default for a value of the wrong type), and so does the empty default.
pub fn existing_key(state: &Value, dpapi: &dyn Dpapi) -> ExistingKey {
    let section = os_crypt(state);
    let Some(encoded) = section.and_then(|s| s.get("encrypted_key")).and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return ExistingKey::Missing;
    };
    // `base::Base64Decode` (strict): a bad value leaves the output empty, which then has no header.
    let decoded = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap_or_default();
    let Some(blob) = decoded.strip_prefix(DPAPI_HEADER) else {
        return ExistingKey::InvalidFormat;
    };
    let Ok(plain) = dpapi.unprotect(blob) else {
        return ExistingKey::DecryptionFailed;
    };
    // `GetRawEncryptionKey` hands the bytes to the AES-256 AEAD, which takes 32 bytes; any other length would fail
    // every call, so it counts as a failed decryption here.
    let Ok(key) = <[u8; 32]>::try_from(plain.as_slice()) else {
        return ExistingKey::DecryptionFailed;
    };
    let audit_enabled = section.and_then(|s| s.get("audit_enabled")).and_then(Value::as_bool) == Some(true);
    ExistingKey::Found { key, audit_enabled }
}

/// The `os_crypt.encrypted_key` value for a key.
pub fn wrapped_key(key: &[u8; 32], dpapi: &dyn Dpapi) -> Result<String, String> {
    let mut blob = DPAPI_HEADER.to_vec();
    blob.extend(dpapi.protect(key)?);
    Ok(base64::engine::general_purpose::STANDARD.encode(blob))
}

/// `OSCryptImpl::Init` on the file at `path`: the key, or why encryption is not available. Writes the file (a new
/// key) only when `create` is true.
pub fn master_key(path: &Path, dpapi: &dyn Dpapi, create: bool) -> Result<[u8; 32], String> {
    let state = match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(value) if value.is_object() => Some(value),
            _ if create => return Err("Local State is not a JSON object; it was not changed.".to_owned()),
            _ => None,
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("Local State could not be read: {error}")),
    };
    match state.as_ref().map_or(ExistingKey::Missing, |s| existing_key(s, dpapi)) {
        ExistingKey::Found { key, .. } => return Ok(key),
        ExistingKey::InvalidFormat => return Err("The Local State key has an unknown format.".to_owned()),
        ExistingKey::Missing | ExistingKey::DecryptionFailed if !create => {
            return Err("Local State has no key that DPAPI can open.".to_owned());
        }
        ExistingKey::Missing | ExistingKey::DecryptionFailed => {}
    }
    let key = super::crypto::random_key32();
    let mut state = state.unwrap_or_else(|| Value::Object(Map::new()));
    set_key(&mut state, wrapped_key(&key, dpapi)?, false);
    write_state(path, &state)?;
    Ok(key)
}

/// Sets `os_crypt.encrypted_key` and `os_crypt.audit_enabled`, keeping every other value.
pub fn set_key(state: &mut Value, encrypted_key: String, audit_enabled: bool) {
    let Value::Object(root) = state else { return };
    let section = root.entry("os_crypt").or_insert_with(|| Value::Object(Map::new()));
    if !section.is_object() {
        *section = Value::Object(Map::new());
    }
    if let Value::Object(section) = section {
        section.insert("encrypted_key".to_owned(), Value::String(encrypted_key));
        section.insert("audit_enabled".to_owned(), Value::Bool(audit_enabled));
    }
}

/// Writes the whole file the way Chromium's JSON pref store does (compact JSON), through a temporary file.
fn write_state(path: &Path, state: &Value) -> Result<(), String> {
    let text = serde_json::to_string(state).map_err(|e| e.to_string())?;
    let temporary = path.with_file_name(format!("{LOCAL_STATE_FILE}.{}.tmp", std::process::id()));
    let result = (|| {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(&temporary, text.as_bytes())?;
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result.map_err(|e| format!("Local State could not be written: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A reversible stand-in for DPAPI: the blob is "blob:" + the bytes reversed.
    struct FakeDpapi;
    impl Dpapi for FakeDpapi {
        fn protect(&self, plain: &[u8]) -> Result<Vec<u8>, String> {
            let mut out = b"blob:".to_vec();
            out.extend(plain.iter().rev());
            Ok(out)
        }
        fn unprotect(&self, blob: &[u8]) -> Result<Vec<u8>, String> {
            blob.strip_prefix(b"blob:").map(|b| b.iter().rev().copied().collect()).ok_or_else(|| "bad blob".to_owned())
        }
    }

    fn state_with(encrypted_key: Value) -> Value {
        json!({ "browser": { "x": 1 }, "os_crypt": { "encrypted_key": encrypted_key, "audit_enabled": true } })
    }

    #[test]
    fn reads_a_wrapped_key() {
        let key = [5u8; 32];
        let state = state_with(Value::String(wrapped_key(&key, &FakeDpapi).unwrap()));
        assert_eq!(existing_key(&state, &FakeDpapi), ExistingKey::Found { key, audit_enabled: true });
        let encoded = state["os_crypt"]["encrypted_key"].as_str().unwrap();
        assert!(base64::engine::general_purpose::STANDARD.decode(encoded).unwrap().starts_with(b"DPAPIblob:"));
    }

    #[test]
    fn chromium_init_results() {
        assert_eq!(existing_key(&json!({}), &FakeDpapi), ExistingKey::Missing);
        assert_eq!(existing_key(&state_with(json!("")), &FakeDpapi), ExistingKey::Missing);
        assert_eq!(existing_key(&state_with(json!(7)), &FakeDpapi), ExistingKey::Missing);
        assert_eq!(existing_key(&state_with(json!("not base64!")), &FakeDpapi), ExistingKey::InvalidFormat);
        let no_header = base64::engine::general_purpose::STANDARD.encode(b"XXXXXblob:");
        assert_eq!(existing_key(&state_with(json!(no_header)), &FakeDpapi), ExistingKey::InvalidFormat);
        let unreadable = base64::engine::general_purpose::STANDARD.encode(b"DPAPIgarbage");
        assert_eq!(existing_key(&state_with(json!(unreadable)), &FakeDpapi), ExistingKey::DecryptionFailed);
        let short = base64::engine::general_purpose::STANDARD.encode(b"DPAPIblob:abc");
        assert_eq!(existing_key(&state_with(json!(short)), &FakeDpapi), ExistingKey::DecryptionFailed);
    }

    #[test]
    fn hosted_mode_never_writes() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(LOCAL_STATE_FILE);
        assert!(master_key(&path, &FakeDpapi, false).is_err());
        assert!(!path.exists());
        std::fs::write(&path, "{\"os_crypt\":{\"encrypted_key\":\"RFBBUElnYXJiYWdl\"}}").unwrap();
        assert!(master_key(&path, &FakeDpapi, false).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"os_crypt\":{\"encrypted_key\":\"RFBBUElnYXJiYWdl\"}}");
    }

    #[test]
    fn owner_mode_makes_a_key_and_keeps_other_prefs() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(LOCAL_STATE_FILE);
        std::fs::write(&path, r#"{"browser":{"enabled_labs_experiments":[]},"os_crypt":{"other":1}}"#).unwrap();
        let key = master_key(&path, &FakeDpapi, true).unwrap();
        let state: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(state["browser"], json!({ "enabled_labs_experiments": [] }));
        assert_eq!(state["os_crypt"]["other"], json!(1));
        assert_eq!(state["os_crypt"]["audit_enabled"], json!(false));
        assert_eq!(existing_key(&state, &FakeDpapi), ExistingKey::Found { key, audit_enabled: false });
        // The next start reads the same key and writes nothing.
        let before = std::fs::read(&path).unwrap();
        assert_eq!(master_key(&path, &FakeDpapi, true).unwrap(), key);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn owner_mode_replaces_a_key_dpapi_cannot_open_but_not_a_bad_format() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(LOCAL_STATE_FILE);
        let unreadable = base64::engine::general_purpose::STANDARD.encode(b"DPAPIgarbage");
        std::fs::write(&path, serde_json::to_string(&state_with(json!(unreadable))).unwrap()).unwrap();
        let key = master_key(&path, &FakeDpapi, true).unwrap();
        assert_eq!(master_key(&path, &FakeDpapi, false).unwrap(), key);
        std::fs::write(&path, serde_json::to_string(&state_with(json!("bad!"))).unwrap()).unwrap();
        assert!(master_key(&path, &FakeDpapi, true).is_err());
        std::fs::write(&path, "not json").unwrap();
        assert!(master_key(&path, &FakeDpapi, true).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");
    }
}
