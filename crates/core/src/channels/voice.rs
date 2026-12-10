//! `voice` (`IPC_ENDPOINTS.voice`), owner VOICE. Electron: `src/main/ipc/voice-handlers.ts`, with the services of
//! `crates/voice` (`codebot_voice`): dictation models and transcription, the Scribe stream, speech, the voice server.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group, SECRET_STORAGE_UNAVAILABLE};
use codebot_bridge::server::Registry;
use codebot_voice::{Voice, VoiceConfig};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

pub const GROUP: Group = Group {
    name: "voice",
    requests: &[
        "voice:get-model-status",
        "voice:get-model-statuses",
        "voice:prepare-model",
        "voice:download-model",
        "voice:cancel-model-download",
        "voice:remove-model",
        "voice:get-settings",
        "voice:set-settings",
        "voice:transcribe",
        "voice:set-api-key",
        "voice:start-stream",
        "voice:append-stream",
        "voice:finish-stream",
        "voice:cancel-stream",
        "voice:get-speech-settings",
        "voice:set-speech-settings",
        "voice:get-speech-model-status",
        "voice:set-speech-api-key",
        "voice:download-speech-model",
        "voice:cancel-speech-model-download",
        "voice:remove-speech-model",
        "voice:speak",
        "voice:warm-speech",
        "voice:keep-recording",
        "voice:get-server",
        "voice:probe-server",
        "voice:set-server",
        "voice:start-live",
        "voice:stop-live",
    ],
    remote: &["voice:start-live"],
    events: &[
        "voice:model-status",
        "voice:stream-transcript",
        "voice:speech-model-status",
        "voice:server-settings",
        "voice:live-event",
    ],
    register,
};

/// The windows close before the teardown of the Electron app; their live voice sessions stop then.
const LIVE_TEARDOWN_ORDER: f64 = 0.0;
/// `TEARDOWN_ORDER.voice` and `.speech` of `src/main/application-services.ts`.
const VOICE_TEARDOWN_ORDER: f64 = 70.0;
const SPEECH_TEARDOWN_ORDER: f64 = 71.0;

/// The voice resource folder (`resources/voice` when packaged, `.codebot-build/voice` of the repository in
/// development) and `app.isPackaged`, until the shell gives them to the core.
fn folders() -> (PathBuf, bool) {
    let packaged = !cfg!(debug_assertions);
    let development = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.codebot-build/voice");
    if !packaged {
        return (development, false);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let folder = exe.parent().map(PathBuf::from).unwrap_or_default();
    let resources = if cfg!(target_os = "macos") { folder.join("../Resources") } else { folder };
    (resources.join("voice"), true)
}

fn register(registry: &mut Registry, context: &Context) {
    let (resources, packaged) = folders();
    let windows = context.clone();
    let config = VoiceConfig {
        user_data: context.user_data.clone(),
        resources,
        packaged,
        cipher: Arc::new(context.cipher(SECRET_STORAGE_UNAVAILABLE)),
        services: context.services.clone(),
        system_locale: None,
        host_command: None,
        groq_address: None,
        model_downloads: None,
        emit: Some(Arc::new(move |event: &str, payload: Value| windows.emit(event, payload))),
        scribe: None,
        cloud_speech: None,
        secrets: None,
    };
    // Electron loads these stores before the window opens and does not start when one cannot be read.
    let voice = match Voice::new(config) {
        Ok(voice) => voice,
        Err(error) => {
            tracing::error!(error = %error.message, "The voice services could not start.");
            return;
        }
    };
    codebot_voice::register(registry, &voice);
    let live = Arc::clone(&voice);
    context.on_shutdown(LIVE_TEARDOWN_ORDER, "live voice", move || async move { live.live.stop_all().await });
    let transcription = Arc::clone(&voice);
    context.on_shutdown(VOICE_TEARDOWN_ORDER, "voice transcription", move || async move {
        transcription.stream.end();
        transcription.dictation.shutdown().await;
    });
    context.on_shutdown(SPEECH_TEARDOWN_ORDER, "speech", move || async move { voice.speech.shutdown().await });
}
