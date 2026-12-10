use crate::effects::EffectSlot;
use crate::http::{Fetch, NetFetch};
use crate::service::CloudSync;
use crate::shares::Shares;
use crate::store::{SharedCipher, Store};
use std::path::PathBuf;
use std::sync::Arc;

pub const CLOUD_SYNC_FILE: &str = "codebot-cloud-sync-v1.json";
pub const LIVE_PAGE_KEYS_FILE: &str = "codebot-live-page-keys-v1.json";
pub const LIVE_PAGE_PREVIEWS_DIRECTORY: &str = "live-page-previews";

pub struct AppConfig {
    pub user_data: PathBuf,
    pub cipher: SharedCipher,
    pub fetch: Option<Arc<dyn Fetch>>,
    pub effects: EffectSlot,
}

impl AppConfig {
    pub fn new(user_data: PathBuf, cipher: SharedCipher) -> Self {
        Self { user_data, cipher, fetch: None, effects: EffectSlot::default() }
    }
}

pub struct App {
    pub user_data: PathBuf,
    pub cipher: SharedCipher,
    pub effects: EffectSlot,
    pub cloud_sync: Arc<CloudSync>,
    pub shares: Arc<Shares>,
    ready: tokio::sync::OnceCell<()>,
}

impl App {
    pub fn new(config: AppConfig) -> Arc<Self> {
        let cipher = config.cipher;
        let fetch = config.fetch.unwrap_or_else(|| Arc::new(NetFetch));
        let store = Store::new(config.user_data.join(CLOUD_SYNC_FILE), Arc::clone(&cipher));
        let cloud_sync = CloudSync::new(store, fetch, config.effects.clone());
        let shares = Arc::new(Shares::new(Arc::clone(&cloud_sync)));
        Arc::new(Self {
            user_data: config.user_data,
            cipher,
            effects: config.effects,
            cloud_sync,
            shares,
            ready: tokio::sync::OnceCell::new(),
        })
    }

    pub async fn ready(&self) {
        self.ready.get_or_init(|| async { self.cloud_sync.load().await }).await;
    }

    pub fn stop(&self) {
        self.cloud_sync.dispose();
    }
}
