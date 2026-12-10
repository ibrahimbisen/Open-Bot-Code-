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

pub struct ShellAdapter(codebot_app_services::AppServices);

impl ShellAdapter {
    pub fn new(services: codebot_app_services::AppServices) -> Self {
        Self(services)
    }
}

fn shell_error(error: codebot_app_services::ServiceError) -> ConnError {
    ConnError { message: error.message, reference: error.reference }
}

impl Effects for ShellAdapter {
    fn open_link(&self, url: String) -> Pending<Result<(), ConnError>> {
        let shell = self.0.shell();
        Box::pin(async move { shell.open_link(&url).await.map_err(shell_error) })
    }

    fn write_clipboard(&self, text: String) -> Pending<Result<(), ConnError>> {
        let shell = self.0.shell();
        Box::pin(async move { shell.write_clipboard_text(&text).await.map_err(shell_error) })
    }

    fn choose_file(&self, choice: FileChoice) -> Pending<Result<Option<PathBuf>, ConnError>> {
        let shell = self.0.shell();
        Box::pin(async move {
            let options = serde_json::json!({
                "title": choice.title,
                "properties": ["openFile"],
                "filters": [{ "name": choice.filter_name, "extensions": choice.extensions }],
            });
            let result = shell.show_open_dialog(options).await.map_err(shell_error)?;
            let canceled = result.get("canceled").and_then(serde_json::Value::as_bool).unwrap_or(false);
            let first = result.get("filePaths").and_then(serde_json::Value::as_array).and_then(|paths| paths.first()).and_then(serde_json::Value::as_str).filter(|path| !path.is_empty());
            Ok(if canceled { None } else { first.map(PathBuf::from) })
        })
    }
}

#[derive(Default)]
pub struct EffectSlot(RwLock<Option<Arc<dyn Effects>>>);

impl EffectSlot {
    pub fn set(&self, effects: Arc<dyn Effects>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Some(effects);
    }

    pub fn get(&self) -> Arc<dyn Effects> {
        let own = self.0.read().unwrap_or_else(PoisonError::into_inner).clone();
        own.unwrap_or_else(|| Arc::new(NotReady))
    }
}
