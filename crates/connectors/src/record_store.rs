use crate::cipher::SecretCipher;
use crate::error::ConnError;
use base64::Engine;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

pub const MAX_ENVELOPE_BYTES: usize = 64 * 1024;

#[derive(serde::Deserialize)]
struct Envelope {
    version: serde_json::Value,
    record: String,
}

pub struct RecordStore<A> {
    path: PathBuf,
    cipher: Arc<dyn SecretCipher>,
    unreadable: String,
    record: Mutex<Option<A>>,
    queue: Mutex<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<A: Serialize + DeserializeOwned + Clone> RecordStore<A> {
    pub fn new(path: PathBuf, cipher: Arc<dyn SecretCipher>, unreadable: String) -> Self {
        Self { path, cipher, unreadable, record: Mutex::new(None), queue: Mutex::new(()) }
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    pub fn load(&self) -> Option<ConnError> {
        *lock(&self.record) = None;
        match self.read_file() {
            Ok(record) => {
                *lock(&self.record) = record;
                None
            }
            Err(error) => Some(error),
        }
    }

    pub fn read(&self) -> Option<A> {
        lock(&self.record).clone()
    }

    pub fn write(&self, record: &A, current: &dyn Fn() -> bool) -> Result<bool, ConnError> {
        let _turn = lock(&self.queue);
        if !current() {
            return Ok(false);
        }
        self.write_file(record)?;
        if !current() {
            match lock(&self.record).clone() {
                None => crate::files::remove_forced(&self.path)?,
                Some(kept) => self.write_file(&kept)?,
            }
            return Ok(false);
        }
        *lock(&self.record) = Some(record.clone());
        Ok(true)
    }

    pub fn clear(&self) -> Result<(), ConnError> {
        *lock(&self.record) = None;
        let _turn = lock(&self.queue);
        crate::files::remove_forced(&self.path)?;
        *lock(&self.record) = None;
        Ok(())
    }

    fn write_file(&self, record: &A) -> Result<(), ConnError> {
        let plain = serde_json::to_string(record).map_err(|error| ConnError::new(error.to_string()))?;
        let sealed = self.cipher.encrypt(&plain).map_err(|error| ConnError::new(error.message))?;
        let encrypted = base64::engine::general_purpose::STANDARD.encode(sealed);
        let content = format!("{}\n", serde_json::json!({ "version": 1, "record": encrypted }));
        crate::files::write_json_atomically(&self.path, &content)
    }

    fn read_file(&self) -> Result<Option<A>, ConnError> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(ConnError::io(&error, "open", Some(&self.path))),
        };
        let source = String::from_utf8_lossy(&bytes);
        let unreadable = || ConnError::new(self.unreadable.clone());
        if codebot_services::js_len(&source) > MAX_ENVELOPE_BYTES {
            return Err(unreadable());
        }
        let envelope = serde_json::from_str::<Envelope>(&source).ok().filter(|envelope| envelope.version.as_f64() == Some(1.0)).ok_or_else(unreadable)?;
        let text = self.cipher.decrypt(&crate::vault::store::lenient_base64(&envelope.record)).map_err(|_| unreadable())?;
        serde_json::from_str::<A>(&text).map(Some).map_err(|_| unreadable())
    }
}
