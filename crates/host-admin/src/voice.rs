//! `HostVoiceModelService` (src/main/host-voice-model.ts): the speech recognition model of the host, over the voice
//! service of the app (`VoiceModels`, owner VOICE). Also `parseHostVoiceModelChange` and `decodeHostVoiceModel`
//! (ipc-voice.ts).
use async_trait::async_trait;
use serde_json::{Value, json};

use codebot_app_services::RemoteServers;

use crate::HostAdmin;
use crate::fail::{Failure, Outcome};
use crate::remote::{self, capability as cap, route};
use crate::texts;
use crate::values::{number, one_of, record};

/// `LOCAL_VOICE_MODEL_IDS`.
pub const LOCAL_VOICE_MODEL_IDS: [&str; 5] =
    ["parakeet-tdt-0.6b-v3", "parakeet-unified-en-0.6b", "bark-3.0-plus", "whisper-turbo", "cohere-transcribe-03-2026"];
/// `VOICE_MODEL_IDS`: the local models, ElevenLabs and Groq.
pub const VOICE_MODEL_IDS: [&str; 8] = [
    "parakeet-tdt-0.6b-v3",
    "parakeet-unified-en-0.6b",
    "bark-3.0-plus",
    "whisper-turbo",
    "cohere-transcribe-03-2026",
    "elevenlabs-scribe-v2-realtime",
    "groq-whisper-large-v3-turbo",
    "groq-whisper-large-v3",
];
/// `HOST_VOICE_MODEL_ACTIONS`.
pub const HOST_VOICE_MODEL_ACTIONS: [&str; 4] = ["select", "download", "cancel", "remove"];
const VOICE_MODEL_PHASES: [&str; 4] = ["missing", "downloading", "ready", "error"];

/// The voice service of the app as `HostVoiceModelService` uses it (`VoiceModels` of host-voice-model.ts). Values are
/// the TS shapes (`VoiceModelStatus`, `VoiceSettings`). Not ready (the default): every call fails with
/// `error.app.notReady`.
#[async_trait]
#[allow(unused_variables)]
pub trait VoiceModels: Send + Sync {
    /// `getModelStatuses(): VoiceModelStatus[]`.
    async fn get_model_statuses(&self) -> Outcome<Vec<Value>> {
        Err(Failure::text(texts::NOT_READY))
    }

    /// `getSettings(): VoiceSettings`.
    async fn get_settings(&self) -> Outcome<Value> {
        Err(Failure::text(texts::NOT_READY))
    }

    /// `setSettings(settings): VoiceSettings`.
    async fn set_settings(&self, settings: Value) -> Outcome<Value> {
        Err(Failure::text(texts::NOT_READY))
    }

    /// `#download(modelId)` of `HostVoiceModelService`: `downloadModel(modelId)` raced with the first `modelStatus`
    /// event of this model whose phase is not `missing`; it ends with the first of the two (an error of the download
    /// before that event is the error), and the listener is removed.
    async fn start_download(&self, model_id: &str) -> Outcome<()> {
        Err(Failure::text(texts::NOT_READY))
    }

    /// `cancelModelDownload(modelId): VoiceModelStatus`.
    async fn cancel_model_download(&self, model_id: &str) -> Outcome<Value> {
        Err(Failure::text(texts::NOT_READY))
    }

    /// `removeModel(modelId): VoiceModelStatus`.
    async fn remove_model(&self, model_id: &str) -> Outcome<Value> {
        Err(Failure::text(texts::NOT_READY))
    }
}

pub struct NoVoice;

impl VoiceModels for NoVoice {}

/// `parseHostVoiceModelChange` (`(action, modelId)`).
pub fn parse_host_voice_model_change(value: &Value) -> Outcome<(String, String)> {
    let invalid = || Failure::invalid("Invalid server voice model change.");
    let fields = record(value).ok_or_else(invalid)?;
    let action = fields.get("action").and_then(|v| one_of(&HOST_VOICE_MODEL_ACTIONS, v)).ok_or_else(invalid)?;
    let model = fields.get("modelId").and_then(|v| one_of(&LOCAL_VOICE_MODEL_IDS, v)).ok_or_else(invalid)?;
    Ok((action.to_owned(), model.to_owned()))
}

/// `snapshot()`: the chosen model and the status of each local model.
pub async fn snapshot(voice: &dyn VoiceModels) -> Outcome<Value> {
    let statuses = voice.get_model_statuses().await?;
    let settings = voice.get_settings().await?;
    let models: Vec<Value> = statuses
        .into_iter()
        .filter(|status| status.get("modelId").and_then(|id| one_of(&LOCAL_VOICE_MODEL_IDS, id)).is_some())
        .collect();
    let mut answer = serde_json::Map::new();
    if let Some(model_id) = settings.get("modelId") {
        answer.insert("modelId".into(), model_id.clone());
    }
    answer.insert("models".into(), Value::Array(models));
    Ok(Value::Object(answer))
}

/// `change({ action, modelId })`, then the snapshot.
pub async fn change(voice: &dyn VoiceModels, action: &str, model_id: &str) -> Outcome<Value> {
    match action {
        "select" => {
            let mut settings = voice.get_settings().await?;
            if let Some(fields) = settings.as_object_mut() {
                fields.insert("modelId".into(), Value::String(model_id.to_owned()));
            }
            voice.set_settings(settings).await?;
        }
        "download" => voice.start_download(model_id).await?,
        "cancel" => {
            voice.cancel_model_download(model_id).await?;
        }
        _ => {
            voice.remove_model(model_id).await?;
        }
    }
    snapshot(voice).await
}

fn status(value: &Value) -> Result<Option<Value>, String> {
    let message = "Invalid server voice model.";
    let fields = record(value).ok_or(message)?;
    let phase = fields.get("phase").and_then(|v| one_of(&VOICE_MODEL_PHASES, v)).ok_or(message)?;
    let progress = match fields.get("progress") {
        Some(Value::Null) => Value::Null,
        Some(progress) if number(progress).is_some() => crate::values::normalized(progress),
        _ => return Err(message.into()),
    };
    let text = match fields.get("message") {
        Some(Value::Null) => Value::Null,
        Some(Value::String(text)) => Value::String(text.clone()),
        _ => return Err(message.into()),
    };
    Ok(fields
        .get("modelId")
        .and_then(|id| one_of(&VOICE_MODEL_IDS, id))
        .map(|id| json!({ "modelId": id, "phase": phase, "progress": progress, "message": text })))
}

/// `decodeHostVoiceModel`.
pub fn decode_host_voice_model(value: &Value) -> Result<Value, String> {
    let message = "Invalid server voice model.";
    let fields = record(value).ok_or(message)?;
    let Some(Value::Array(models)) = fields.get("models") else { return Err(message.into()) };
    let model_id = fields.get("modelId").and_then(|id| one_of(&VOICE_MODEL_IDS, id)).map_or(Value::Null, |id| json!(id));
    let mut decoded = Vec::new();
    for model in models {
        if let Some(model) = status(model)? {
            decoded.push(model);
        }
    }
    Ok(json!({ "modelId": model_id, "models": decoded }))
}

impl HostAdmin {
    /// `getVoiceModel` and `changeVoiceModel`.
    pub(crate) async fn voice_model(
        &self,
        channel: &str,
        local: bool,
        servers: &dyn RemoteServers,
        server_id: &str,
        payload: Option<&Value>,
    ) -> Outcome<Value> {
        let unsupported = texts::HOST_VOICE_MODEL_UNSUPPORTED;
        if channel == "host-admin:get-voice-model" {
            if local {
                return snapshot(self.voice().as_ref()).await;
            }
            let settings = route::HOST_VOICE_MODEL_SETTINGS;
            return remote::admin(servers, server_id, cap::HOST_VOICE_MODEL, unsupported, settings, json!({}), decode_host_voice_model)
                .await;
        }
        let (action, model_id) = parse_host_voice_model_change(payload.unwrap_or(&Value::Null))?;
        if local {
            return change(self.voice().as_ref(), &action, &model_id).await;
        }
        let body = json!({ "action": action, "modelId": model_id });
        remote::admin(servers, server_id, cap::HOST_VOICE_MODEL, unsupported, route::HOST_VOICE_MODEL_CHANGE, body, decode_host_voice_model)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_are_those_of_the_contract() {
        let source =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/contracts/src/ipc-voice.ts"))
                .unwrap();
        for id in VOICE_MODEL_IDS {
            assert!(source.contains(&format!("\"{id}\"")), "{id}");
        }
        assert!(source.contains("HOST_VOICE_MODEL_ACTIONS = [\"select\", \"download\", \"cancel\", \"remove\"] as const"));
        assert!(source.contains("VOICE_MODEL_PHASES = [\"missing\", \"downloading\", \"ready\", \"error\"] as const"));
    }

    #[test]
    fn remote_models_keep_known_ids_only() {
        let decoded = decode_host_voice_model(&json!({
            "modelId": "unknown",
            "models": [
                { "modelId": "whisper-turbo", "phase": "ready", "progress": null, "message": null },
                { "modelId": "other", "phase": "missing", "progress": 0, "message": null },
            ],
        }))
        .unwrap();
        assert_eq!(decoded["modelId"], Value::Null);
        assert_eq!(decoded["models"].as_array().unwrap().len(), 1);
        assert!(decode_host_voice_model(&json!({ "models": [{ "phase": "x" }] })).is_err());
    }
}
