//! Owned by VOICE-B: speech from the cloud providers (`src/main/voice-cloud-speech.ts`, `speakInCloud`): xAI text to
//! speech and ElevenLabs text to speech, as 24 kHz mono 16-bit PCM. Same requests, time limit, size limits and texts.
use crate::bytes;
use crate::contract::{self, CloudSpeechModel};
use crate::error::{VoiceError, VoiceResult};
use crate::http;
use crate::js;
use crate::text;
use serde_json::{Map, Value, json};
use std::time::Duration;

const SPEECH_TIMEOUT: Duration = Duration::from_millis(60_000);
const SPEECH_BODY_LIMIT: usize = 16 * 1024 * 1024;
const ERROR_BODY_LIMIT: usize = 16 * 1024;
const REASON_MAX_LENGTH: usize = 300;
const SAMPLE_RATE: u32 = 24_000;

/// The provider addresses. Tests point them at a local server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    /// The xAI text to speech URL.
    pub xai: String,
    /// The ElevenLabs text to speech URL before the voice id.
    pub elevenlabs: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            xai: "https://api.x.ai/v1/tts".to_owned(),
            elevenlabs: "https://api.elevenlabs.io/v1/text-to-speech/".to_owned(),
        }
    }
}

/// `CloudSpeechRequest`.
pub struct CloudSpeechRequest<'a> {
    pub model: &'a CloudSpeechModel,
    pub key: &'a str,
    pub text: &'a str,
    /// A `SpeechLanguage`, or `None` (`null`).
    pub language: Option<&'a str>,
    pub eleven_labs_voice: &'a str,
    pub xai_voice: &'a str,
}

/// `ELEVENLABS_MODELS`: the provider's model id and whether it takes a language code.
fn elevenlabs_model(id: &str) -> Option<(&'static str, bool)> {
    Some(match id {
        "elevenlabs-flash-v2.5" => ("eleven_flash_v2_5", true),
        "elevenlabs-multilingual-v2" => ("eleven_multilingual_v2", false),
        "elevenlabs-v3" => ("eleven_v3", true),
        "elevenlabs-v4-turbo" => ("eleven_v4_turbo", true),
        "elevenlabs-v4" => ("eleven_v4", true),
        _ => return None,
    })
}

const ELEVENLABS_UNLISTED_LANGUAGES: [&str; 4] = ["et", "lt", "lv", "sl"];

/// `ELEVENLABS_VOICE_IDS[voice]`; an unknown voice gives `undefined` in the URL, as in TypeScript.
fn elevenlabs_voice_id(voice: &str) -> &'static str {
    match voice {
        "alice" => "Xb7hH8MSUJpSbSDYk0k2",
        "chris" => "iP95p4xoKVk53GoZ742B",
        "eric" => "cjVigY5qzO86Huf0OWal",
        "george" => "JBFqnCBsd6RMkjVDRZzb",
        "jessica" => "cgSgspJ2msm6clMCkdW9",
        "sarah" => "EXAVITQu4vr4xnSDxMaL",
        _ => "undefined",
    }
}

/// `XAI_LANGUAGES[language]`.
fn xai_language(language: &str) -> Option<&'static str> {
    Some(match language {
        "ar" => "ar-SA",
        "de" => "de",
        "en" => "en",
        "es" => "es-ES",
        "fr" => "fr",
        "hi" => "hi",
        "id" => "id",
        "it" => "it",
        "ja" => "ja",
        "ko" => "ko",
        "pt" => "pt-BR",
        "ru" => "ru",
        "tr" => "tr",
        "vi" => "vi",
        _ => return None,
    })
}

fn failure(request: &CloudSpeechRequest<'_>, key: &str) -> VoiceError {
    VoiceError::text_with(key, &[("provider", contract::provider_name(request.model.provider))])
}

/// `speakInCloud(fetcher, request)`: the PCM (an even byte count) and its sample rate (24 kHz).
pub async fn speak_in_cloud(endpoints: &Endpoints, request: &CloudSpeechRequest<'_>) -> VoiceResult<(Vec<u8>, u32)> {
    if request.model.provider == "xai" {
        // `(request.language && XAI_LANGUAGES[request.language]) ?? "auto"`: an empty language stays empty.
        let language = match request.language {
            Some("") => "",
            language => language.and_then(xai_language).unwrap_or("auto"),
        };
        let body = json!({
            "text": request.text,
            "voice_id": request.xai_voice,
            "language": language,
            "output_format": { "codec": "pcm", "sample_rate": SAMPLE_RATE },
        });
        let header = ("Authorization", format!("Bearer {}", request.key));
        return exchange(request, &endpoints.xai, header, body).await;
    }
    let Some((model_id, language_code)) = elevenlabs_model(request.model.id) else {
        return Err(failure(request, "error.voice.speech.providerFailed"));
    };
    let url = format!(
        "{}{}?output_format=pcm_{SAMPLE_RATE}",
        endpoints.elevenlabs,
        elevenlabs_voice_id(request.eleven_labs_voice)
    );
    let mut body = Map::new();
    body.insert("text".into(), json!(request.text));
    body.insert("model_id".into(), json!(model_id));
    if let Some(language) = request.language.filter(|language| {
        language_code && !language.is_empty() && !ELEVENLABS_UNLISTED_LANGUAGES.contains(language)
    }) {
        body.insert("language_code".into(), json!(language));
    }
    exchange(request, &url, ("xi-api-key", request.key.to_owned()), Value::Object(body)).await
}

async fn exchange(
    request: &CloudSpeechRequest<'_>,
    url: &str,
    header: (&str, String),
    body: Value,
) -> VoiceResult<(Vec<u8>, u32)> {
    let work = async {
        let response = http::CALLS
            .post(url)
            .header(header.0, header.1)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::ACCEPT, "*/*")
            .body(body.to_string())
            .send()
            .await
            .map_err(|_| failure(request, "error.voice.speech.providerUnreachable"))?;
        if !response.status().is_success() {
            return Err(error_answer(response, request).await);
        }
        let json_body = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .map(|value| String::from_utf8_lossy(value.as_bytes()).contains("json"))
            .unwrap_or(false);
        let body = http::read_limited(response, SPEECH_BODY_LIMIT)
            .await
            .map_err(|_| failure(request, "error.voice.speech.providerFailed"))?;
        let pcm = if json_body { json_audio(&body) } else { Some(body) };
        match pcm {
            Some(mut pcm) if pcm.len() >= 2 => {
                pcm.truncate(pcm.len() & !1);
                Ok((pcm, SAMPLE_RATE))
            }
            _ => Err(failure(request, "error.voice.speech.providerFailed")),
        }
    };
    match tokio::time::timeout(SPEECH_TIMEOUT, work).await {
        Ok(result) => result,
        Err(_) => Err(VoiceError::text("error.voice.speech.timedOut")),
    }
}

/// `errorAnswer(response, request, fail)`.
async fn error_answer(response: reqwest::Response, request: &CloudSpeechRequest<'_>) -> VoiceError {
    let status = response.status().as_u16();
    let body = http::read_limited(response, ERROR_BODY_LIMIT).await.unwrap_or_default();
    let (detail_status, reason) = error_detail(&body, request.key);
    let shown = detail_status.as_ref().map(|detail| format!(" ({detail})")).unwrap_or_default();
    tracing::warn!("{} refused speech with HTTP {status}{shown}.", request.model.provider);
    if detail_status.as_deref() == Some("quota_exceeded") {
        return failure(request, "error.voice.cloud.quotaExceeded");
    }
    if status == 401 || status == 403 {
        return failure(request, "error.voice.cloud.keyRejected");
    }
    if status == 429 {
        return failure(request, "error.voice.cloud.rateLimited");
    }
    if let Some(reason) = reason {
        let provider = contract::provider_name(request.model.provider);
        return VoiceError::new(text::text_with(
            "error.voice.speech.providerRefused",
            &[("provider", provider), ("reason", &reason)],
        ));
    }
    failure(request, "error.voice.speech.providerFailed")
}

/// `errorDetail(body, key)`: the `detail.status` and the reason (the key masked, trimmed, at most 300 units) of a
/// `{ detail: string | { status?: string, message?: string } }` body.
fn error_detail(body: &[u8], key: &str) -> (Option<String>, Option<String>) {
    let Ok(Value::Object(record)) = serde_json::from_str::<Value>(&String::from_utf8_lossy(body)) else {
        return (None, None);
    };
    let (status, message) = match record.get("detail") {
        Some(Value::String(detail)) => (None, detail.clone()),
        Some(Value::Object(detail)) => {
            let field = |name: &str| match detail.get(name) {
                None => Ok(None),
                Some(Value::String(text)) => Ok(Some(text.clone())),
                Some(_) => Err(()),
            };
            match (field("status"), field("message")) {
                (Ok(status), Ok(message)) => (status, message.unwrap_or_default()),
                _ => return (None, None),
            }
        }
        _ => return (None, None),
    };
    let masked = if key.is_empty() { message } else { message.replace(key, "…") };
    let reason = js::slice_units(js::trim(&masked), REASON_MAX_LENGTH);
    (status, (!reason.is_empty()).then_some(reason))
}

/// `jsonAudio(body)`: the base64 `audio` of a JSON answer.
fn json_audio(body: &[u8]) -> Option<Vec<u8>> {
    let parsed: Value = serde_json::from_str(&String::from_utf8_lossy(body)).ok()?;
    let audio = parsed.as_object()?.get("audio")?.as_str()?;
    Some(bytes::node_base64(audio))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_details_follow_the_schema() {
        assert_eq!(error_detail(br#"{"detail":"bad key k-1 here"}"#, "k-1"), (None, Some("bad key … here".into())));
        assert_eq!(
            error_detail(br#"{"detail":{"status":"quota_exceeded","message":"  "}}"#, "k"),
            (Some("quota_exceeded".into()), None)
        );
        assert_eq!(error_detail(br#"{"detail":{"status":1}}"#, "k"), (None, None));
        assert_eq!(error_detail(br#"{"detail":3}"#, "k"), (None, None));
        assert_eq!(error_detail(b"not json", "k"), (None, None));
        assert_eq!(error_detail(br#"{"other":1}"#, "k"), (None, None));
        let long = format!(r#"{{"detail":"{}"}}"#, "a".repeat(400));
        assert_eq!(error_detail(long.as_bytes(), "").1.map(|reason| reason.len()), Some(300));
    }

    #[test]
    fn json_audio_reads_node_base64() {
        assert_eq!(json_audio(br#"{"audio":"AAEC"}"#), Some(vec![0, 1, 2]));
        assert_eq!(json_audio(br#"{"audio":1}"#), None);
        assert_eq!(json_audio(b"[]"), None);
    }
}
