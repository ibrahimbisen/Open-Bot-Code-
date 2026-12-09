//! Where the tokens of direct connections are kept.
//!
//! [`KeyringVault`] (feature `keyring`) uses the operating system's secret store through `codebot-os`: Keychain on
//! macOS, Credential Manager on Windows, the Secret Service on Linux (the kernel keyring, which forgets at reboot,
//! when no Secret Service answers). One entry per connection, account = connection id, value = the tokens as JSON.
//! [`MemoryVault`] is for tests. No vault logs a token.
use super::{DirectError, DirectErrorCode, DirectTokens};
use async_trait::async_trait;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;

/// The keyring service name of the direct-connection tokens.
pub const KEYRING_SERVICE: &str = "CodeBot Messaging";

/// Whether the tokens of a connection can be read (the `MessagingCredentialState` of the TypeScript side).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VaultState {
    Saved,
    Missing,
    Unreadable,
}

#[async_trait]
pub trait TokenVault: Send + Sync {
    async fn get(&self, connection_id: &str) -> Result<Option<DirectTokens>, DirectError>;
    async fn set(&self, connection_id: &str, tokens: &DirectTokens) -> Result<(), DirectError>;
    /// Returns whether there were tokens.
    async fn delete(&self, connection_id: &str) -> Result<bool, DirectError>;

    async fn state(&self, connection_id: &str) -> VaultState {
        match self.get(connection_id).await {
            Ok(Some(_)) => VaultState::Saved,
            Ok(None) => VaultState::Missing,
            Err(_) => VaultState::Unreadable,
        }
    }
}

fn unavailable(detail: impl std::fmt::Display) -> DirectError {
    DirectError::new(
        DirectErrorCode::SecretStorageUnavailable,
        format!("The secret store of this computer did not work: {detail}"),
    )
}

fn decode(text: &str) -> Result<DirectTokens, DirectError> {
    serde_json::from_str(text).map_err(|_| unavailable("the saved tokens are not readable"))
}

fn encode(tokens: &DirectTokens) -> String {
    serde_json::to_string(tokens).unwrap_or_default()
}

/// Tokens in memory, for tests. `fail` makes every call fail like a locked keychain.
#[derive(Default)]
pub struct MemoryVault {
    entries: Mutex<HashMap<String, String>>,
    fail: Mutex<bool>,
}

impl MemoryVault {
    pub fn set_failing(&self, fail: bool) {
        *self.fail.lock().unwrap() = fail;
    }

    pub fn len(&self) -> usize {
        self.entries.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn check(&self) -> Result<(), DirectError> {
        if *self.fail.lock().unwrap() {
            Err(unavailable("locked"))
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl TokenVault for MemoryVault {
    async fn get(&self, connection_id: &str) -> Result<Option<DirectTokens>, DirectError> {
        self.check()?;
        let entries = self.entries.lock().unwrap();
        entries
            .get(connection_id)
            .map(|text| decode(text))
            .transpose()
    }

    async fn set(&self, connection_id: &str, tokens: &DirectTokens) -> Result<(), DirectError> {
        self.check()?;
        self.entries
            .lock()
            .unwrap()
            .insert(connection_id.to_string(), encode(tokens));
        Ok(())
    }

    async fn delete(&self, connection_id: &str) -> Result<bool, DirectError> {
        self.check()?;
        Ok(self.entries.lock().unwrap().remove(connection_id).is_some())
    }
}

/// The operating system's secret store.
#[cfg(feature = "keyring")]
pub struct KeyringVault {
    service: String,
}

#[cfg(feature = "keyring")]
impl KeyringVault {
    pub fn new() -> Self {
        Self::with_service(KEYRING_SERVICE)
    }

    /// Another service name (a test profile, or a second app copy).
    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }
}

#[cfg(feature = "keyring")]
impl Default for KeyringVault {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "keyring")]
#[async_trait]
impl TokenVault for KeyringVault {
    async fn get(&self, connection_id: &str) -> Result<Option<DirectTokens>, DirectError> {
        codebot_os::secrets::keyring_get(&self.service, connection_id)
            .await
            .map_err(unavailable)?
            .map(|text| decode(&text))
            .transpose()
    }

    async fn set(&self, connection_id: &str, tokens: &DirectTokens) -> Result<(), DirectError> {
        codebot_os::secrets::keyring_set(&self.service, connection_id, &encode(tokens))
            .await
            .map_err(unavailable)
    }

    async fn delete(&self, connection_id: &str) -> Result<bool, DirectError> {
        codebot_os::secrets::keyring_delete(&self.service, connection_id)
            .await
            .map_err(unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn memory_vault_round_trip_and_failures() {
        let vault = MemoryVault::default();
        let tokens = DirectTokens {
            bot_token: "xoxb-1".into(),
            app_token: Some("xapp-1".into()),
        };
        assert_eq!(vault.state("c1").await, VaultState::Missing);
        vault.set("c1", &tokens).await.unwrap();
        assert_eq!(vault.get("c1").await.unwrap(), Some(tokens.clone()));
        assert_eq!(vault.state("c1").await, VaultState::Saved);
        vault.set_failing(true);
        assert_eq!(vault.state("c1").await, VaultState::Unreadable);
        assert_eq!(
            vault.set("c1", &tokens).await.unwrap_err().code,
            DirectErrorCode::SecretStorageUnavailable
        );
        vault.set_failing(false);
        assert!(vault.delete("c1").await.unwrap());
        assert!(!vault.delete("c1").await.unwrap());
        assert!(vault.is_empty());
    }
}
