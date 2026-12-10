//! The renderer events of the voice group. They go out at once and in order through the app's event function (the
//! core's `Context::emit`: Electron's `sendToRenderer`, the main and chat windows), so the events of a call reach the
//! renderer before its answer, as Electron's `webContents.send` does.
use serde_json::Value;
use std::sync::Arc;

pub const MODEL_STATUS: &str = "voice:model-status";
pub const STREAM_TRANSCRIPT: &str = "voice:stream-transcript";
pub const SPEECH_MODEL_STATUS: &str = "voice:speech-model-status";
pub const SERVER_SETTINGS: &str = "voice:server-settings";
pub const LIVE_EVENT: &str = "voice:live-event";

pub type Emit = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// Where the voice events go. [`Events::new`] drops them (the services without a renderer, tests that do not look).
#[derive(Clone, Default)]
pub struct Events {
    emit: Option<Emit>,
}

impl Events {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn to(emit: Emit) -> Self {
        Self { emit: Some(emit) }
    }

    pub fn emit(&self, event: &'static str, payload: Value) {
        if let Some(emit) = &self.emit {
            emit(event, payload);
        }
    }
}
