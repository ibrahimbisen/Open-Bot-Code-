//! `VoiceSpeechService` (src/main/voice-speech-service.ts): the speech settings, the Supertonic model and its host,
//! and the cloud voices.
use crate::contract::{self, SPEECH_MODEL_ID, SpeechSettings};
use crate::error::{VoiceError, VoiceResult};
use crate::events::{self, Events};
use crate::host::Failure;
use crate::hostproc::{AskError, HostClient};
use crate::models::{ModelService, ModelStatus, Phase};
use crate::prefs::{ApiKeyStore, SpeechPreferenceStore, saved_key_error};
use crate::text::{text, text_with};
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SPEECH_TIMEOUT: Duration = Duration::from_secs(120);
pub const SPEECH_HOST_THREADS: u32 = 4;
pub const SPEECH_SESSION_CONFIG: &str = "no-arena.cfg";

/// Speech audio: 16-bit PCM and its sample rate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechAudio {
    pub pcm: Vec<u8>,
    pub sample_rate: u32,
}

impl SpeechAudio {
    pub fn to_json(&self) -> Value {
        json!({ "pcm": crate::bytes::encode(&self.pcm), "sampleRate": self.sample_rate })
    }
}

enum Cause {
    Ask(AskError),
}

impl Cause {
    fn category(&self) -> &'static str {
        match self {
            Cause::Ask(AskError::Failure(failure)) => failure.name(),
            Cause::Ask(AskError::HostExited) => "host-exited",
            Cause::Ask(AskError::TimedOut) => "timeout",
        }
    }

    /// `userFacingError(error)`.
    fn user_facing(&self) -> VoiceError {
        match self {
            Cause::Ask(AskError::TimedOut) => VoiceError::text("error.voice.speech.timedOut"),
            Cause::Ask(AskError::Failure(Failure::RuntimeUnavailable)) => {
                VoiceError::text("error.voice.speech.runtimeUnavailable")
            }
            Cause::Ask(_) => VoiceError::text("error.voice.speech.failed"),
        }
    }
}

pub struct Speech {
    library: PathBuf,
    model: Arc<ModelService>,
    pub preferences: Arc<SpeechPreferenceStore>,
    pub elevenlabs_keys: Arc<ApiKeyStore>,
    pub xai_keys: Arc<ApiKeyStore>,
    host: Arc<HostClient>,
    events: Events,
    requests: tokio::sync::Semaphore,
}

impl Speech {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        library: PathBuf,
        model_directory: PathBuf,
        preferences: Arc<SpeechPreferenceStore>,
        elevenlabs_keys: Arc<ApiKeyStore>,
        xai_keys: Arc<ApiKeyStore>,
        host: Arc<HostClient>,
        events: Events,
        rewrite: Option<crate::models::UrlRewrite>,
    ) -> Self {
        let forward = events.clone();
        let selected = Arc::clone(&preferences);
        let listener: crate::models::StatusListener = Arc::new(move |status: &ModelStatus| {
            if selected.get().model_id == SPEECH_MODEL_ID {
                forward.emit(events::SPEECH_MODEL_STATUS, status.to_json());
            }
        });
        let model = ModelService::new(SPEECH_MODEL_ID, model_directory, listener, rewrite);
        Self {
            library,
            model,
            preferences,
            elevenlabs_keys,
            xai_keys,
            host,
            events,
            requests: tokio::sync::Semaphore::new(1),
        }
    }

    pub fn model(&self) -> &Arc<ModelService> {
        &self.model
    }

    pub fn host(&self) -> &Arc<HostClient> {
        &self.host
    }

    pub fn get_settings(&self) -> SpeechSettings {
        self.preferences.get()
    }

    pub async fn set_settings(&self, settings: SpeechSettings) -> VoiceResult<SpeechSettings> {
        let before = self.preferences.get().model_id;
        let saved = self.preferences.set(settings).await?;
        if saved.model_id != before {
            if before == SPEECH_MODEL_ID {
                self.model.cancel().await?;
            }
            self.announce_status().await?;
        }
        Ok(saved)
    }

    pub async fn get_model_status(&self) -> VoiceResult<ModelStatus> {
        if let Some(status) = self.cloud_status() {
            return Ok(status);
        }
        if let Some(status) = self.runtime_missing() {
            return Ok(status);
        }
        self.model.get_status().await
    }

    pub async fn announce_status(&self) -> VoiceResult<ModelStatus> {
        let status = self.get_model_status().await?;
        self.events.emit(events::SPEECH_MODEL_STATUS, status.to_json());
        Ok(status)
    }

    pub async fn set_xai_api_key(&self, key: Option<String>) -> VoiceResult<ModelStatus> {
        self.xai_keys.set(key).await.map_err(|failure| saved_key_error(&failure, "xai"))?;
        self.announce_status().await
    }

    pub async fn download_model(&self) -> VoiceResult<ModelStatus> {
        if let Some(status) = self.cloud_status().or_else(|| self.runtime_missing()) {
            return Ok(status);
        }
        self.model.prepare().await
    }

    pub async fn cancel_model_download(&self) -> VoiceResult<ModelStatus> {
        if let Some(status) = self.cloud_status().or_else(|| self.runtime_missing()) {
            return Ok(status);
        }
        self.model.cancel().await
    }

    pub async fn remove_model(&self) -> VoiceResult<ModelStatus> {
        let removed = {
            let _permit = self.requests.acquire().await;
            let host = Arc::clone(&self.host);
            self.model.remove(Box::pin(async move { host.end_host().await })).await?
        };
        Ok(self.cloud_status().unwrap_or(removed))
    }

    /// The cloud model of the settings and the key of its provider, or the error when the key is missing; `None`
    /// for the local model.
    pub fn cloud_target(&self) -> Option<VoiceResult<(&'static contract::CloudSpeechModel, String, SpeechSettings)>> {
        let settings = self.preferences.get();
        let cloud = contract::cloud_speech_model(&settings.model_id)?;
        Some(match self.keys(cloud.provider).get().filter(|key| !key.is_empty()) {
            Some(key) => Ok((cloud, key, settings)),
            None => Err(VoiceError::text_with(
                "error.voice.cloud.keyRequired",
                &[("provider", contract::provider_name(cloud.provider))],
            )),
        })
    }

    /// `speak(input)`: the chosen cloud model, else the model on this computer.
    pub async fn speak(
        &self,
        endpoints: &crate::cloud_speech::Endpoints,
        input_text: &str,
        language: Option<&str>,
    ) -> VoiceResult<SpeechAudio> {
        let Some(target) = self.cloud_target() else { return self.speak_local(input_text, language).await };
        let (model, key, settings) = target?;
        let started = Instant::now();
        let request = crate::cloud_speech::CloudSpeechRequest {
            model,
            key: &key,
            text: input_text,
            language,
            eleven_labs_voice: &settings.eleven_labs_voice,
            xai_voice: &settings.xai_voice,
        };
        match crate::cloud_speech::speak_in_cloud(endpoints, &request).await {
            Ok((pcm, sample_rate)) => Ok(SpeechAudio { pcm, sample_rate }),
            Err(error) => {
                tracing::warn!(
                    "{} speech of {} characters failed after {}ms.",
                    model.provider,
                    crate::js::length(input_text),
                    started.elapsed().as_millis()
                );
                Err(error)
            }
        }
    }

    /// `speak(input)` with the local model.
    pub async fn speak_local(&self, input_text: &str, language: Option<&str>) -> VoiceResult<SpeechAudio> {
        let settings = self.preferences.get();
        let Some(language) = language else { return Err(VoiceError::text("error.voice.speech.failed")) };
        let speaker_id = contract::SPEECH_VOICES.iter().position(|voice| *voice == settings.voice).map_or(-1, |index| index as i64);
        let started = Instant::now();
        let characters = crate::js::length(input_text);
        let audio = {
            let _permit = self.requests.acquire().await;
            let status = self.get_model_status().await?;
            if status.phase != Phase::Ready {
                return Err(VoiceError::new(status.message.unwrap_or_else(|| text("error.voice.speech.modelRequired"))));
            }
            self.request(input_text, language, speaker_id, false).await.map_err(|cause| {
                tracing::error!(category = cause.category(), "Speech of {characters} characters failed after {}ms.", started.elapsed().as_millis());
                cause.user_facing()
            })?
        };
        let seconds = if audio.sample_rate == 0 { f64::INFINITY } else { audio.pcm.len() as f64 / 2.0 / f64::from(audio.sample_rate) };
        tracing::info!(
            "Speech of {characters} characters ({}s) completed in {}ms.",
            crate::js::fixed1(seconds),
            started.elapsed().as_millis()
        );
        Ok(audio)
    }

    /// `warm()`: loads the local model ahead of the first reply.
    pub async fn warm(&self) -> VoiceResult<()> {
        if self.preferences.get().model_id != SPEECH_MODEL_ID {
            return Ok(());
        }
        let started = Instant::now();
        let _permit = self.requests.acquire().await;
        let status = self.get_model_status().await?;
        if status.phase != Phase::Ready {
            return Ok(());
        }
        match self.request("", "en", 0, true).await {
            Ok(_) => tracing::info!("Speech model loaded in {}ms.", started.elapsed().as_millis()),
            Err(cause) => tracing::warn!(category = cause.category(), "Could not load the speech model in advance."),
        }
        Ok(())
    }

    pub async fn shutdown(&self) {
        self.host.shutdown();
        self.model.shutdown().await;
    }

    fn keys(&self, provider: &str) -> &Arc<ApiKeyStore> {
        if provider == "xai" { &self.xai_keys } else { &self.elevenlabs_keys }
    }

    /// `#cloudStatus()`.
    fn cloud_status(&self) -> Option<ModelStatus> {
        let model_id = self.preferences.get().model_id;
        let cloud = contract::cloud_speech_model(&model_id)?;
        Some(if self.keys(cloud.provider).get().is_some() {
            ModelStatus::new(&model_id, Phase::Ready, Some(100), None)
        } else {
            let message = text_with("error.voice.cloud.keyRequired", &[("provider", contract::provider_name(cloud.provider))]);
            ModelStatus::new(&model_id, Phase::Missing, None, Some(message))
        })
    }

    /// `#runtimeMissing()`.
    fn runtime_missing(&self) -> Option<ModelStatus> {
        if self.library.exists() {
            return None;
        }
        let status =
            ModelStatus::new(SPEECH_MODEL_ID, Phase::Error, None, Some(text("error.voice.speech.runtimeUnavailable")));
        self.events.emit(events::SPEECH_MODEL_STATUS, status.to_json());
        Some(status)
    }

    async fn request(&self, input_text: &str, language: &str, speaker_id: i64, load_only: bool) -> Result<SpeechAudio, Cause> {
        let mut question = Map::new();
        question.insert("library".into(), json!(self.library.to_string_lossy()));
        question.insert("modelDirectory".into(), json!(self.model.directory().to_string_lossy()));
        question.insert("text".into(), json!(input_text));
        question.insert("language".into(), json!(language));
        question.insert("speakerId".into(), json!(speaker_id));
        question.insert("loadOnly".into(), json!(load_only));
        question.insert("numThreads".into(), json!(SPEECH_HOST_THREADS));
        question.insert("sessionConfig".into(), json!(SPEECH_SESSION_CONFIG));
        let answer = self.host.ask(question, None, SPEECH_TIMEOUT).await.map_err(Cause::Ask)?;
        let pcm = answer.get("pcm").and_then(Value::as_str).map(crate::bytes::node_base64).unwrap_or_default();
        let sample_rate = answer.get("sampleRate").and_then(Value::as_u64).unwrap_or(0) as u32;
        Ok(SpeechAudio { pcm, sample_rate })
    }
}
