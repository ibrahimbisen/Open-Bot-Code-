use crate::texts;
use async_trait::async_trait;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveFile {
    pub title: String,
    pub default_path: PathBuf,
    pub filter_name: String,
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFile {
    pub title: String,
    pub filter_name: String,
    pub extensions: Vec<String>,
}

#[async_trait]
pub trait Effects: Send + Sync {
    async fn open_link(&self, url: &str) -> Result<(), String>;

    async fn choose_save_file(&self, request: SaveFile) -> Result<Option<PathBuf>, String> {
        let _ = request;
        Err(texts::APP_NOT_READY.to_owned())
    }

    async fn choose_open_file(&self, request: OpenFile) -> Result<Option<PathBuf>, String> {
        let _ = request;
        Err(texts::APP_NOT_READY.to_owned())
    }

    fn show_item_in_folder(&self, path: &std::path::Path) {
        let _ = path;
    }

    fn downloads_folder(&self) -> Option<PathBuf> {
        None
    }

    fn temp_folder(&self) -> PathBuf {
        std::env::temp_dir()
    }
}

struct NotReady;

#[async_trait]
impl Effects for NotReady {
    async fn open_link(&self, _url: &str) -> Result<(), String> {
        Err(texts::APP_NOT_READY.to_owned())
    }
}

#[derive(Clone, Default)]
pub struct EffectSlot(Arc<RwLock<Option<Arc<dyn Effects>>>>);

impl EffectSlot {
    pub fn set(&self, effects: Arc<dyn Effects>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Some(effects);
    }

    pub fn get(&self) -> Arc<dyn Effects> {
        let own = self.0.read().unwrap_or_else(PoisonError::into_inner).clone();
        own.unwrap_or_else(|| Arc::new(NotReady))
    }
}

pub struct AppShell(pub codebot_app_services::AppServices);

#[async_trait]
impl Effects for AppShell {
    async fn open_link(&self, url: &str) -> Result<(), String> {
        self.0.shell().open_link(url).await.map_err(|error| error.message)
    }
}
