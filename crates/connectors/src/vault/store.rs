use crate::cipher::SecretCipher;
use crate::error::ConnError;
use crate::serde_js::{js_number, nullable, present};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

pub const MAX_VAULT_ENVELOPE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredLogin {
    pub id: String,
    pub website: String,
    pub username: String,
    pub password: String,
    pub notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub two_step_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub added_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub agents: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FillSite {
    pub page: String,
    pub frames: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredCard {
    pub id: String,
    pub label: String,
    pub name_on_card: String,
    pub number: String,
    #[serde(serialize_with = "js_number")]
    pub exp_month: f64,
    #[serde(serialize_with = "js_number")]
    pub exp_year: f64,
    pub security_code: String,
    #[serde(deserialize_with = "nullable")]
    pub billing_contact_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub fill_sites: Option<Vec<FillSite>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub added_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub agents: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredContact {
    pub id: String,
    pub label: String,
    pub full_name: String,
    pub address: String,
    pub address2: String,
    pub city: String,
    pub region: String,
    pub postal_code: String,
    pub country: String,
    pub phone: String,
    pub email: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub added_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub agents: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredApiKey {
    pub id: String,
    pub name: String,
    pub key: String,
    pub notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub added_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub agents: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultRecord {
    pub logins: Vec<StoredLogin>,
    pub cards: Vec<StoredCard>,
    pub contacts: Vec<StoredContact>,
    #[serde(default)]
    pub api_keys: Vec<StoredApiKey>,
}

#[derive(Debug, Deserialize)]
struct Envelope {
    version: serde_json::Value,
    record: String,
}

pub enum Change {
    Same,
    Next(VaultRecord),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Open,
    Envelope,
    Decrypt,
    Items,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Envelope => "envelope",
            Self::Decrypt => "decrypt",
            Self::Items => "items",
        }
    }
}

struct Unreadable {
    step: Step,
    kind: String,
}

pub fn lenient_base64(text: &str) -> Vec<u8> {
    let clean: String = text
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .filter(|c| c.is_ascii_alphanumeric() || *c == '+' || *c == '/' || *c == '=')
        .collect();
    let body = clean.split('=').next().unwrap_or_default();
    let usable = if body.len() % 4 == 1 { &body[..body.len() - 1] } else { body };
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    engine.decode(usable).unwrap_or_default()
}

pub struct VaultStore {
    path: PathBuf,
    cipher: Arc<dyn SecretCipher>,
    record: Mutex<Arc<VaultRecord>>,
    queue: tokio::sync::Mutex<()>,
    problem: Mutex<Option<String>>,
}

impl VaultStore {
    pub fn new(path: PathBuf, cipher: Arc<dyn SecretCipher>) -> Self {
        Self { path, cipher, record: Mutex::default(), queue: tokio::sync::Mutex::new(()), problem: Mutex::default() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn read(&self) -> Arc<VaultRecord> {
        Arc::clone(&self.record.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn set(&self, record: VaultRecord) -> Arc<VaultRecord> {
        let record = Arc::new(record);
        *self.record.lock().unwrap_or_else(PoisonError::into_inner) = Arc::clone(&record);
        record
    }

    pub fn load(&self) -> bool {
        self.set(VaultRecord::default());
        match self.read_file() {
            Ok(record) => {
                *self.problem.lock().unwrap_or_else(PoisonError::into_inner) = None;
                self.set(record.unwrap_or_default());
                true
            }
            Err(Unreadable { step, kind }) => {
                let problem = format!("{}:{kind}", step.name());
                let mut last = self.problem.lock().unwrap_or_else(PoisonError::into_inner);
                if last.as_deref() != Some(problem.as_str()) {
                    *last = Some(problem);
                    tracing::warn!(target: "vault", step = step.name(), error = %kind, "CodeBot cannot read the Vault file.");
                }
                false
            }
        }
    }

    fn read_file(&self) -> Result<Option<VaultRecord>, Unreadable> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                let kind = crate::error::errno(&error).map_or_else(|| "Error".to_owned(), |(code, _)| code.to_owned());
                return Err(Unreadable { step: Step::Open, kind });
            }
        };
        let source = String::from_utf8_lossy(&bytes);
        if codebot_services::js_len(&source) > MAX_VAULT_ENVELOPE_BYTES {
            return Err(Unreadable { step: Step::Envelope, kind: "Error".to_owned() });
        }
        let envelope = serde_json::from_str::<Envelope>(&source)
            .ok()
            .filter(|envelope| envelope.version.as_f64() == Some(1.0))
            .ok_or_else(|| Unreadable { step: Step::Envelope, kind: "SchemaError".to_owned() })?;
        let text = self
            .cipher
            .decrypt(&lenient_base64(&envelope.record))
            .map_err(|_| Unreadable { step: Step::Decrypt, kind: "Error".to_owned() })?;
        serde_json::from_str::<VaultRecord>(&text).map(Some).map_err(|_| Unreadable { step: Step::Items, kind: "SchemaError".to_owned() })
    }

    pub async fn update<F>(self: &Arc<Self>, change: F) -> Result<Option<Arc<VaultRecord>>, ConnError>
    where
        F: FnOnce(&VaultRecord) -> Result<Change, ConnError> + Send + 'static,
    {
        let store = Arc::clone(self);
        let task = tokio::spawn(async move {
            let _turn = store.queue.lock().await;
            let current = store.read();
            let next = match change(&current)? {
                Change::Same => return Ok(None),
                Change::Next(next) => next,
            };
            let writer = Arc::clone(&store);
            tokio::task::spawn_blocking(move || {
                writer.write(&next)?;
                Ok(Some(writer.set(next)))
            })
            .await
            .map_err(|error| ConnError::new(error.to_string()))?
        });
        task.await.map_err(|error| ConnError::new(error.to_string()))?
    }

    fn write(&self, next: &VaultRecord) -> Result<(), ConnError> {
        let plain = serde_json::to_string(next).map_err(|error| ConnError::new(error.to_string()))?;
        let sealed = self.cipher.encrypt(&plain).map_err(|error| ConnError::new(error.message))?;
        let encrypted = base64::engine::general_purpose::STANDARD.encode(sealed);
        if encrypted.len() + 32 > MAX_VAULT_ENVELOPE_BYTES {
            return Err(ConnError::text("error.vault.tooLarge"));
        }
        let content = format!("{}\n", serde_json::json!({ "version": 1, "record": encrypted }));
        crate::files::write_json_atomically(&self.path, &content)
    }

    pub async fn clear(self: &Arc<Self>) -> Result<(), ConnError> {
        let store = Arc::clone(self);
        let task = tokio::spawn(async move {
            let _turn = store.queue.lock().await;
            let remover = Arc::clone(&store);
            tokio::task::spawn_blocking(move || crate::files::remove_forced(&remover.path))
                .await
                .map_err(|error| ConnError::new(error.to_string()))??;
            store.set(VaultRecord::default());
            Ok(())
        });
        task.await.map_err(|error| ConnError::new(error.to_string()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_reads_like_buffer_from() {
        assert_eq!(lenient_base64("aGk="), b"hi");
        assert_eq!(lenient_base64("aGk"), b"hi");
        assert_eq!(lenient_base64("a G\nk"), b"hi");
        assert_eq!(lenient_base64("aGk=garbage"), b"hi");
        assert_eq!(lenient_base64("a"), b"");
    }

    #[test]
    fn records_need_the_typescript_schema() {
        let strict = |text: &str| serde_json::from_str::<VaultRecord>(text).is_ok();
        assert!(strict(r#"{"logins":[],"cards":[],"contacts":[]}"#));
        assert!(!strict(r#"{"logins":[],"cards":[]}"#));
        assert!(!strict(r#"{"logins":[{"id":"a","website":"w","username":"u","password":"p","notes":"","twoStepKey":null}],"cards":[],"contacts":[]}"#));
        assert!(strict(r#"{"logins":[{"id":"a","website":"w","username":"u","password":"p","notes":"","extra":1}],"cards":[],"contacts":[]}"#));
        assert!(!strict(r#"{"logins":[],"cards":[{"id":"c","label":"","nameOnCard":"","number":"4","expMonth":1,"expYear":2030,"securityCode":""}],"contacts":[]}"#));
        assert!(strict(r#"{"logins":[],"cards":[{"id":"c","label":"","nameOnCard":"","number":"4","expMonth":1,"expYear":2030,"securityCode":"","billingContactId":null}],"contacts":[]}"#));
    }
}
