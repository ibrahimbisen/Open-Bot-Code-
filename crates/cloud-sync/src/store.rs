use crate::js;
use crate::login::{Credentials, Failure};
use codebot_services::Cipher;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

const MAX_ENVELOPE_CHARS: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub server_url: String,
    pub login_name: String,
    pub user_id: String,
    pub app_password: String,
}

impl Record {
    pub fn credentials(&self) -> Credentials {
        Credentials { login_name: self.login_name.clone(), app_password: self.app_password.clone() }
    }

    pub fn same_account(&self, other: &Record) -> bool {
        self.server_url == other.server_url && self.login_name == other.login_name && self.app_password == other.app_password
    }

    fn json(&self) -> Value {
        json!({
            "serverUrl": self.server_url,
            "userId": self.user_id,
            "loginName": self.login_name,
            "appPassword": self.app_password,
        })
    }

    fn decode(value: &Value) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_owned);
        value.is_object().then_some(())?;
        Some(Self {
            server_url: text("serverUrl")?,
            login_name: text("loginName")?,
            user_id: text("userId")?,
            app_password: text("appPassword")?,
        })
    }
}

pub type SharedCipher = Arc<dyn Cipher + Sync>;

pub struct Store {
    path: PathBuf,
    cipher: SharedCipher,
    record: Mutex<Option<Arc<Record>>>,
    queue: tokio::sync::Mutex<()>,
}

impl Store {
    pub fn new(path: PathBuf, cipher: SharedCipher) -> Self {
        Self { path, cipher, record: Mutex::new(None), queue: tokio::sync::Mutex::new(()) }
    }

    pub fn read(&self) -> Option<Arc<Record>> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn load(&self) -> Result<(), Failure> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(Failure(js::io_message(&error, "open", &self.path))),
        };
        let source = String::from_utf8_lossy(&bytes);
        if js::length(&source) > MAX_ENVELOPE_CHARS {
            return Err(Failure::text("The Cloud Sync file is too large."));
        }
        let envelope: Value = serde_json::from_str(&source).map_err(|error| Failure(error.to_string()))?;
        let sealed = match (envelope.get("version").and_then(Value::as_f64), envelope.get("record").and_then(Value::as_str)) {
            (Some(version), Some(sealed)) if version == 1.0 && envelope.is_object() => sealed,
            _ => return Err(Failure::text("The Cloud Sync file has an unknown format.")),
        };
        let plain = self.cipher.decrypt(&js::node_base64(sealed)).map_err(|error| Failure(error.message))?;
        let value: Value = serde_json::from_str(&plain).map_err(|error| Failure(error.to_string()))?;
        let record = Record::decode(&value).ok_or_else(|| Failure::text("The Cloud Sync record has an unknown format."))?;
        *self.record.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(record));
        Ok(())
    }

    pub async fn write(&self, record: Record) -> Result<Arc<Record>, Failure> {
        let _turn = self.queue.lock().await;
        let sealed = self.cipher.encrypt(&record.json().to_string()).map_err(|error| Failure(error.message))?;
        let content = format!("{}\n", json!({ "version": 1, "record": js::base64(&sealed) }));
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            codebot_services::fsutil::write_atomically(&path, &content, true).map_err(|error| Failure(js::io_message(&error, "open", &path)))
        })
        .await
        .map_err(|error| Failure(error.to_string()))??;
        let record = Arc::new(record);
        *self.record.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&record));
        Ok(record)
    }

    pub async fn clear(&self) -> Result<(), Failure> {
        let _turn = self.queue.lock().await;
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Failure(js::io_message(&error, "rm", &path))),
        })
        .await
        .map_err(|error| Failure(error.to_string()))??;
        *self.record.lock().unwrap_or_else(PoisonError::into_inner) = None;
        Ok(())
    }
}
