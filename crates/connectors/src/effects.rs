use crate::error::ConnError;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, PoisonError, RwLock};

pub type Pending<T> = Pin<Box<dyn Future<Output = T> + Send>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChoice {
    pub title: String,
    pub filter_name: String,
    pub extensions: Vec<String>,
}

pub trait Effects: Send + Sync {
    fn open_link(&self, url: String) -> Pending<Result<(), ConnError>>;
    fn write_clipboard(&self, text: String) -> Pending<Result<(), ConnError>>;
    fn choose_file(&self, choice: FileChoice) -> Pending<Result<Option<PathBuf>, ConnError>>;
}

struct NotReady;

fn not_ready<T: Send + 'static>() -> Pending<Result<T, ConnError>> {
    Box::pin(async { Err(ConnError::text("error.app.notReady")) })
}

impl Effects for NotReady {
    fn open_link(&self, _url: String) -> Pending<Result<(), ConnError>> {
        not_ready()
    }
    fn write_clipboard(&self, _text: String) -> Pending<Result<(), ConnError>> {
        not_ready()
    }
    fn choose_file(&self, _choice: FileChoice) -> Pending<Result<Option<PathBuf>, ConnError>> {
        not_ready()
    }
}

static INSTALLED: RwLock<Option<Arc<dyn Effects>>> = RwLock::new(None);

pub fn install(effects: Arc<dyn Effects>) {
    *INSTALLED.write().unwrap_or_else(PoisonError::into_inner) = Some(effects);
}

#[derive(Default)]
pub struct EffectSlot(RwLock<Option<Arc<dyn Effects>>>);

impl EffectSlot {
    pub fn set(&self, effects: Arc<dyn Effects>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Some(effects);
    }

    pub fn get(&self) -> Arc<dyn Effects> {
        let own = self.0.read().unwrap_or_else(PoisonError::into_inner).clone();
        own.or_else(|| INSTALLED.read().unwrap_or_else(PoisonError::into_inner).clone()).unwrap_or_else(|| Arc::new(NotReady))
    }
}
