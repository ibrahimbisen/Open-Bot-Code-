//! The two CRM files in the data folder: the setting (`codebot-crm-v1.json`, crm-preference-store.ts on
//! `PreferenceStore`) and the Stripe key (`crm-stripe-key.json`, `VoiceApiKeyStore` with the app's secret cipher).
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine;
use serde_json::{Value, json};

use super::store::{CrmError, CrmFail};
use crate::sql::Fail;
use crate::error::ChannelError;
use crate::text::{self, crm as texts};

pub const SETTINGS_FILE: &str = "codebot-crm-v1.json";
pub const STRIPE_KEY_FILE: &str = "crm-stripe-key.json";

/// The app's secret cipher (`secretCipher` of application-services.ts). `None` until the app gives one: then no key
/// can be kept, as with an unavailable `safeStorage`.
pub type SharedCipher = Arc<Mutex<Option<Box<dyn codebot_services::Cipher + Send>>>>;

/// What `readFile(path, "utf8")` and `JSON.parse` give.
enum Read {
    Missing,
    NotJson,
    Failed(std::io::Error),
    Parsed(Value),
}

fn read(path: &Path) -> Read {
    match std::fs::read(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Read::Missing,
        Err(error) => Read::Failed(error),
        Ok(bytes) => match serde_json::from_str(&String::from_utf8_lossy(&bytes)) {
            Ok(parsed) => Read::Parsed(parsed),
            Err(_) => Read::NotJson,
        },
    }
}

fn read_failure(path: &Path, error: &std::io::Error) -> ChannelError {
    ChannelError::plain(format!("The preference file {} cannot be read: {error}", path.display()))
}

/// `{"version":1,...}` and a line end, written atomically (mode 0600).
fn write_file(path: &Path, fields: Value) -> std::io::Result<()> {
    let mut file = serde_json::Map::new();
    file.insert("version".into(), json!(1));
    if let Value::Object(fields) = fields {
        file.extend(fields);
    }
    codebot_services::fsutil::write_atomically(path, &format!("{}\n", Value::Object(file)), false)
}

/// The CRM setting (`createCrmPreferenceStore` and `crmSettingsStore`).
pub struct Settings {
    path: PathBuf,
    enabled: Mutex<Option<bool>>,
    writes: Mutex<()>,
}

impl Settings {
    pub fn new(folder: &Path) -> Self {
        Self { path: folder.join(SETTINGS_FILE), enabled: Mutex::new(None), writes: Mutex::new(()) }
    }

    /// `get().enabled`. The file is read at the first call (Electron reads it at its start); a missing, damaged or
    /// refused file keeps the default (off).
    pub fn enabled(&self) -> Result<bool, ChannelError> {
        let mut slot = self.enabled.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(enabled) = *slot {
            return Ok(enabled);
        }
        let enabled = match read(&self.path) {
            Read::Missing | Read::NotJson => false,
            Read::Failed(error) => return Err(read_failure(&self.path, &error)),
            Read::Parsed(parsed) => {
                let decoded = parsed.as_object().filter(|file| file.get("version") == Some(&json!(1)));
                decoded.and_then(|file| file.get("enabled")).and_then(Value::as_bool).unwrap_or(false)
            }
        };
        *slot = Some(enabled);
        Ok(enabled)
    }

    /// The value a failed start of the app would have: off.
    pub fn enabled_or_off(&self) -> bool {
        self.enabled().unwrap_or(false)
    }

    /// `set(settings)`: the new setting, or `CrmError` refused `error.crm.settingsSaveFailed`.
    pub fn set(&self, enabled: bool) -> Result<bool, CrmError> {
        let _serial = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        write_file(&self.path, json!({ "enabled": enabled }))
            .map_err(|_| CrmError::refused(texts::SETTINGS_SAVE_FAILED))?;
        *self.enabled.lock().unwrap_or_else(PoisonError::into_inner) = Some(enabled);
        Ok(enabled)
    }
}

/// The Stripe key (`VoiceApiKeyStore` on `crm-stripe-key.json`).
pub struct KeyStore {
    path: PathBuf,
    cipher: SharedCipher,
    key: Mutex<Option<Option<String>>>,
    writes: Mutex<()>,
}

impl KeyStore {
    pub fn new(folder: &Path, cipher: SharedCipher) -> Self {
        Self { path: folder.join(STRIPE_KEY_FILE), cipher, key: Mutex::new(None), writes: Mutex::new(()) }
    }

    /// `load()`: a key that cannot be decrypted is no key.
    fn load(&self) -> Result<Option<String>, ChannelError> {
        let sealed = match read(&self.path) {
            Read::Missing | Read::NotJson => return Ok(None),
            Read::Failed(error) => return Err(read_failure(&self.path, &error)),
            Read::Parsed(parsed) => {
                let file = parsed.as_object().filter(|file| file.get("version") == Some(&json!(1)));
                match file.and_then(|file| file.get("key")).and_then(Value::as_str) {
                    Some(sealed) => sealed.to_owned(),
                    None => return Ok(None),
                }
            }
        };
        let cipher = self.cipher.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(cipher) = cipher.as_ref() else { return Ok(None) };
        let bytes = base64_lenient(&sealed);
        Ok(cipher.decrypt(&bytes).ok().filter(|key| !key.is_empty()))
    }

    /// `get()`: the kept key.
    pub fn get(&self) -> Result<Option<String>, ChannelError> {
        let mut slot = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(key) = slot.as_ref() {
            return Ok(key.clone());
        }
        let key = self.load()?;
        *slot = Some(key.clone());
        Ok(key)
    }

    /// `keys.set(kind, key)` of application-services.ts: a failed save is `CrmError` refused with the text of the
    /// failure; a cipher that throws is a defect, as in the TypeScript code.
    pub fn set(&self, key: Option<&str>) -> Result<(), CrmFail> {
        let _serial = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        let saved = match key {
            None => match std::fs::remove_file(&self.path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(SaveFail::Failed),
                _ => Ok(()),
            },
            Some(key) => self
                .seal(key)
                .and_then(|sealed| write_file(&self.path, json!({ "key": sealed })).map_err(|_| SaveFail::Failed)),
        };
        match saved {
            Ok(()) => {
                *self.key.lock().unwrap_or_else(PoisonError::into_inner) = Some(key.map(str::to_owned));
                Ok(())
            }
            Err(SaveFail::Unavailable) => Err(Fail::Expected(CrmError::refused(text::SECRET_STORAGE_UNAVAILABLE))),
            Err(SaveFail::Failed) => Err(Fail::Expected(CrmError::refused(texts::SOURCE_KEY_SAVE_FAILED))),
            Err(SaveFail::Cipher(message)) => Err(Fail::Defect(ChannelError::plain(message))),
        }
    }

    /// The key encrypted and in base64.
    fn seal(&self, key: &str) -> Result<String, SaveFail> {
        let cipher = self.cipher.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(cipher) = cipher.as_ref().filter(|cipher| cipher.can_persist()) else {
            return Err(SaveFail::Unavailable);
        };
        let sealed = cipher.encrypt(key).map_err(|error| SaveFail::Cipher(error.message))?;
        Ok(base64::engine::general_purpose::STANDARD.encode(sealed))
    }
}

enum SaveFail {
    Unavailable,
    Failed,
    Cipher(String),
}

/// `Buffer.from(text, "base64")`: both alphabets, the end at `=` or another character.
fn base64_lenient(text: &str) -> Vec<u8> {
    let clean: String = text
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '-' | '_'))
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(clean.trim_end_matches('='))
        .or_else(|_| {
            let cut = clean.len() - clean.len() % 4;
            base64::engine::general_purpose::STANDARD_NO_PAD.decode(&clean[..cut])
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use codebot_services::FakeCipher;

    #[test]
    fn the_setting_file_follows_the_preference_store() {
        let folder = tempfile::tempdir().unwrap();
        let settings = Settings::new(folder.path());
        assert!(!settings.enabled().unwrap());
        assert!(settings.set(true).unwrap());
        assert_eq!(std::fs::read_to_string(folder.path().join(SETTINGS_FILE)).unwrap(), "{\"version\":1,\"enabled\":true}\n");
        std::fs::write(folder.path().join(SETTINGS_FILE), "{\"version\":2,\"enabled\":true}").unwrap();
        assert!(!Settings::new(folder.path()).enabled().unwrap());
        std::fs::write(folder.path().join(SETTINGS_FILE), "not json").unwrap();
        assert!(!Settings::new(folder.path()).enabled().unwrap());
    }

    #[test]
    fn the_key_file_is_sealed_with_the_cipher() {
        let folder = tempfile::tempdir().unwrap();
        let cipher: SharedCipher = Arc::new(Mutex::new(Some(Box::new(FakeCipher { persist: true }))));
        let keys = KeyStore::new(folder.path(), cipher.clone());
        assert_eq!(keys.get().unwrap(), None);
        keys.set(Some("rk_test_abc")).unwrap();
        let file: Value = serde_json::from_str(&std::fs::read_to_string(folder.path().join(STRIPE_KEY_FILE)).unwrap()).unwrap();
        assert_eq!(file["version"], 1);
        assert_eq!(KeyStore::new(folder.path(), cipher).get().unwrap().as_deref(), Some("rk_test_abc"));
        keys.set(None).unwrap();
        assert!(!folder.path().join(STRIPE_KEY_FILE).exists());
        let none: SharedCipher = Arc::new(Mutex::new(None));
        let refused = KeyStore::new(folder.path(), none).set(Some("rk_test_abc")).unwrap_err();
        assert_eq!(refused, Fail::Expected(CrmError::refused(text::SECRET_STORAGE_UNAVAILABLE)));
    }
}
