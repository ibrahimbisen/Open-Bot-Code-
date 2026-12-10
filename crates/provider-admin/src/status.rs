//! `ProviderRuntimeStatus` of `@codebot/contracts/ipc`.
use serde_json::{Map, Value};

/// `ProviderRuntimeStatus.phase`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    NotDownloaded,
    Downloading,
    Finishing,
    Ready,
    DownloadError,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::NotDownloaded => "not-downloaded",
            Phase::Downloading => "downloading",
            Phase::Finishing => "finishing",
            Phase::Ready => "ready",
            Phase::DownloadError => "download-error",
        }
    }
}

/// `ProviderRuntimeStatus`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub phase: Phase,
    pub progress: Option<u32>,
    pub message: Option<String>,
    pub version: Option<String>,
}

impl Status {
    /// `emptyStatus(message)`.
    pub fn empty(message: Option<String>) -> Self {
        Self { phase: Phase::NotDownloaded, progress: None, message, version: None }
    }

    /// `NOT_DOWNLOADED`.
    pub fn not_downloaded() -> Self {
        Self::empty(None)
    }

    /// `readyStatus(version)`.
    pub fn ready(version: String) -> Self {
        Self { phase: Phase::Ready, progress: Some(100), message: None, version: Some(version) }
    }

    /// The status as JSON, in the key order of the TypeScript objects (`phase`, `progress`, `message`, `version`).
    pub fn to_json(&self) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert("phase".into(), Value::from(self.phase.as_str()));
        out.insert("progress".into(), self.progress.map_or(Value::Null, Value::from));
        out.insert("message".into(), self.message.clone().map_or(Value::Null, Value::from));
        out.insert("version".into(), self.version.clone().map_or(Value::Null, Value::from));
        out
    }
}
