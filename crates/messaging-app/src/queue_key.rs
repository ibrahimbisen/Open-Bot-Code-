//! The ingress queue key (src/main/ingress-queue-key.ts): a P-256 key pair the relay seals the deliveries it keeps
//! while this host sleeps to. The file `codebot-ingress-queue-key-v1.json` keeps the public key and the PKCS#8
//! private key, encrypted with the app's secret cipher:
//! `{"version":1,"publicKey":"<base64url>","privateKey":"<base64 of the cipher's bytes>"}` and a line break.
use base64::Engine as _;
use serde_json::{Map, Value};
use std::path::Path;

use crate::credentials::{SecretSink, SharedCipher};
use crate::grant::{GrantKey, INGRESS_QUEUE, is_raw_p256_public_key};

pub const INGRESS_QUEUE_KEY_FILE: &str = "codebot-ingress-queue-key-v1.json";

/// `IngressQueueKey`.
pub struct QueueKey {
    pub public_key: String,
    private_key: GrantKey,
}

impl std::fmt::Debug for QueueKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueueKey").field("public_key", &self.public_key).finish_non_exhaustive()
    }
}

impl QueueKey {
    /// `openQueuedDelivery`: the delivery frame the relay sealed for this host. The ingress checks the frame.
    pub fn open(&self, host_id: &str, sealed: &str) -> Option<Value> {
        self.private_key.open(INGRESS_QUEUE, host_id, sealed).ok()
    }
}

fn read_saved(path: &Path, cipher: &SharedCipher, secrets: &Option<SecretSink>) -> Option<QueueKey> {
    let text = std::fs::read_to_string(path).ok()?;
    let file: Value = serde_json::from_str(&text).ok()?;
    if file.get("version") != Some(&Value::from(1)) {
        return None;
    }
    let public_key = file.get("publicKey")?.as_str()?.to_string();
    let sealed = file.get("privateKey")?.as_str()?;
    let private_key = cipher.decrypt(&crate::credentials::node_base64(sealed)).ok()?;
    if !is_raw_p256_public_key(&public_key) {
        return None;
    }
    if let Some(sink) = secrets {
        sink(&private_key);
    }
    Some(QueueKey { public_key, private_key: GrantKey::from_pkcs8(&private_key).ok()? })
}

/// `loadIngressQueueKey`: the saved key, or a new one saved now. `None` when no key can be kept (the relay then keeps
/// no delivery for this host while it sleeps).
pub fn load(path: &Path, cipher: &SharedCipher, secrets: &Option<SecretSink>) -> Option<QueueKey> {
    if let Some(saved) = read_saved(path, cipher, secrets) {
        return Some(saved);
    }
    let created = (|| {
        let key = GrantKey::generate().ok()?;
        let private_key = key.to_pkcs8().ok()?;
        let public_key = key.public_key().ok()?;
        if let Some(sink) = secrets {
            sink(&private_key);
        }
        let sealed = cipher.encrypt(&private_key).ok()?;
        let mut file = Map::new();
        file.insert("version".into(), Value::from(1));
        file.insert("publicKey".into(), Value::String(public_key.clone()));
        file.insert("privateKey".into(), Value::String(base64::engine::general_purpose::STANDARD.encode(sealed)));
        Some((QueueKey { public_key, private_key: key }, format!("{}\n", Value::Object(file))))
    })();
    let Some((key, content)) = created else {
        tracing::warn!("The queue key cannot be encrypted. Signal keeps no event for this host while it sleeps.");
        return None;
    };
    if codebot_services::fsutil::write_atomically(path, &content, true).is_err() {
        tracing::warn!("The queue key could not be saved. Signal keeps no event for this host while it sleeps.");
        return None;
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grant::seal;
    use codebot_services::FakeCipher;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn makes_a_key_once_and_reads_it_back() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nested").join(INGRESS_QUEUE_KEY_FILE);
        let cipher: SharedCipher = Arc::new(FakeCipher { persist: true });
        let first = load(&path, &cipher, &None).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.ends_with('\n'));
        let second = load(&path, &cipher, &None).unwrap();
        assert_eq!(first.public_key, second.public_key);
        let sealed = seal(INGRESS_QUEUE, &first.public_key, "host-1", &json!({ "type": "x" })).unwrap();
        assert_eq!(second.open("host-1", &sealed), Some(json!({ "type": "x" })));
        assert_eq!(second.open("host-2", &sealed), None);
    }

    #[test]
    fn a_broken_file_is_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(INGRESS_QUEUE_KEY_FILE);
        std::fs::write(&path, r#"{"version":1,"publicKey":"x","privateKey":"y"}"#).unwrap();
        let cipher: SharedCipher = Arc::new(FakeCipher { persist: true });
        let key = load(&path, &cipher, &None).unwrap();
        assert!(is_raw_p256_public_key(&key.public_key));
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["publicKey"], json!(key.public_key));
    }
}
