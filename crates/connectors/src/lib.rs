pub mod cipher;
pub mod effects;
pub mod error;
pub mod events;
pub mod files;
pub mod ipc;
pub mod serde_js;
pub mod text;
pub mod vault;

use cipher::SecretCipher;
use effects::{EffectSlot, Effects};
use events::Events;
use std::path::PathBuf;
use std::sync::Arc;
use vault::service::VaultService;
use vault::store::VaultStore;

pub use ipc::{RENDERER_EVENTS, RENDERER_METHODS, register};

pub const VAULT_FILE: &str = "codebot-vault-v1.json";
pub const GITHUB_CONNECTOR_FILE: &str = "codebot-github-connector-v1.json";
pub const ONEPASSWORD_CONNECTOR_FILE: &str = "codebot-onepassword-connector-v1.json";
pub const BITWARDEN_CONNECTOR_FILE: &str = "codebot-bitwarden-connector-v1.json";
pub const PROTONPASS_CONNECTOR_FILE: &str = "codebot-protonpass-connector-v1.json";

pub struct ConnectorsConfig {
    pub user_data: PathBuf,
    pub cipher: Option<Arc<dyn SecretCipher>>,
    pub events: Option<Arc<Events>>,
}

impl ConnectorsConfig {
    pub fn new(user_data: PathBuf) -> Self {
        Self { user_data, cipher: None, events: None }
    }
}

pub struct Connectors {
    user_data: PathBuf,
    events: Arc<Events>,
    effects: EffectSlot,
    vault: Arc<VaultService>,
}

impl Connectors {
    pub fn new(config: ConnectorsConfig) -> Arc<Self> {
        let cipher = config.cipher.unwrap_or_else(|| cipher::app_cipher(&config.user_data));
        let events = config.events.unwrap_or_default();
        let vault = VaultService::new(VaultStore::new(config.user_data.join(VAULT_FILE), Arc::clone(&cipher)), cipher, Arc::clone(&events));
        Arc::new(Self { user_data: config.user_data, events, effects: EffectSlot::default(), vault })
    }

    pub async fn start(self: &Arc<Self>) {
        self.vault.load_async().await;
    }

    pub fn stop(&self) {}

    pub fn user_data(&self) -> &PathBuf {
        &self.user_data
    }

    pub fn events(&self) -> &Arc<Events> {
        &self.events
    }

    pub fn set_effects(&self, effects: Arc<dyn Effects>) {
        self.effects.set(effects);
    }

    pub fn effects(&self) -> Arc<dyn Effects> {
        self.effects.get()
    }

    pub fn vault(&self) -> &Arc<VaultService> {
        &self.vault
    }
}
