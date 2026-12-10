//! The voice contract (`packages/contracts/src/ipc-voice.ts`, `voice-server.ts`, `speech-models.ts`): ids, model
//! facts, languages, settings and their checks. `tests/contract.rs` compares every list with the TypeScript values.
use crate::js;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::LazyLock;

pub const SAMPLE_RATE: u32 = 16_000;
pub const MAXIMUM_SECONDS: u64 = 600;
pub const MAXIMUM_WAV_BYTES: usize = 19_200_044;
pub const MAXIMUM_RECORDING_BYTES: usize = 1_048_576;
pub const MAXIMUM_STREAM_CHUNK_BYTES: usize = 160_000;
pub const VOICE_API_KEY_MAX_LENGTH: usize = 512;
pub const MAXIMUM_SDP_LENGTH: usize = 65_536;
pub const MAXIMUM_SPEECH_TEXT_LENGTH: usize = 1_000;
pub const MESSAGE_TEXT_LIMIT: usize = 100_000;
pub const IDENTIFIER_LIMIT: usize = 128;
pub const BASE_URL_LIMIT: usize = 2_048;

pub mod server_limits {
    pub const ADDRESS: usize = 2_048;
    pub const API_KEY: usize = 4_096;
    pub const NAME: usize = 256;
    pub const ENTRIES: usize = 500;
    pub const MESSAGE: usize = 2_000;
}

pub const LOCAL_VOICE_MODEL_IDS: [&str; 5] =
    ["parakeet-tdt-0.6b-v3", "parakeet-unified-en-0.6b", "bark-3.0-plus", "whisper-turbo", "cohere-transcribe-03-2026"];
pub const ELEVENLABS_VOICE_MODEL_ID: &str = "elevenlabs-scribe-v2-realtime";
pub const GROQ_VOICE_MODEL_IDS: [&str; 2] = ["groq-whisper-large-v3-turbo", "groq-whisper-large-v3"];
pub const VOICE_MODEL_IDS: [&str; 8] = [
    "parakeet-tdt-0.6b-v3",
    "parakeet-unified-en-0.6b",
    "bark-3.0-plus",
    "whisper-turbo",
    "cohere-transcribe-03-2026",
    ELEVENLABS_VOICE_MODEL_ID,
    "groq-whisper-large-v3-turbo",
    "groq-whisper-large-v3",
];
pub const DEFAULT_VOICE_MODEL_ID: &str = "parakeet-tdt-0.6b-v3";
pub const AUTOMATIC_VOICE_LANGUAGE: &str = "automatic";

pub const DICTATION_KEY_PROVIDERS: [&str; 2] = ["elevenlabs", "groq"];
pub const SPEECH_KEY_PROVIDERS: [&str; 2] = ["elevenlabs", "xai"];

/// `VOICE_KEY_PROVIDER_NAMES`.
pub fn provider_name(provider: &str) -> &'static str {
    match provider {
        "elevenlabs" => "ElevenLabs",
        "xai" => "xAI",
        "groq" => "Groq",
        _ => "",
    }
}

pub const COHERE_TRANSCRIBE_LANGUAGES: [&str; 14] =
    ["ar", "de", "el", "en", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt", "vi", "zh"];

pub const WHISPER_LANGUAGES: [&str; 74] = [
    "af", "am", "ar", "az", "be", "bg", "bn", "bs", "ca", "cs", "cy", "da", "de", "el", "en", "es", "et", "eu", "fa",
    "fi", "fr", "gl", "gu", "he", "hi", "hr", "hu", "hy", "id", "is", "it", "ja", "jw", "ka", "kk", "km", "kn", "ko",
    "lo", "lt", "lv", "mk", "ml", "mn", "mr", "ms", "mt", "my", "ne", "nl", "no", "pa", "pl", "pt", "ro", "ru", "si",
    "sk", "sl", "sq", "sr", "su", "sv", "sw", "ta", "te", "th", "tr", "uk", "ur", "uz", "vi", "yue", "zh",
];

pub const PARAKEET_TDT_LANGUAGES: [&str; 25] = [
    "bg", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "hr", "hu", "it", "lt", "lv", "mt", "nl", "pl", "pt",
    "ro", "ru", "sk", "sl", "sv", "uk",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelKind {
    Local { bytes: u64 },
    Cloud { provider: &'static str },
}

#[derive(Debug, Clone, Copy)]
pub struct VoiceModelInfo {
    pub id: &'static str,
    pub kind: ModelKind,
    pub name: &'static str,
    pub supports_language: bool,
    pub languages: Option<&'static [&'static str]>,
    pub live_preview: bool,
}

pub const VOICE_MODELS: [VoiceModelInfo; 8] = [
    VoiceModelInfo {
        id: "parakeet-tdt-0.6b-v3",
        kind: ModelKind::Local { bytes: 670_478_772 },
        name: "Parakeet TDT 0.6B v3",
        supports_language: false,
        languages: None,
        live_preview: true,
    },
    VoiceModelInfo {
        id: "parakeet-unified-en-0.6b",
        kind: ModelKind::Local { bytes: 663_043_117 },
        name: "Parakeet Unified EN 0.6B",
        supports_language: false,
        languages: None,
        live_preview: true,
    },
    VoiceModelInfo {
        id: "bark-3.0-plus",
        kind: ModelKind::Local { bytes: 684_624_267 },
        name: "Underdog Bark 3.0 Plus",
        supports_language: false,
        languages: None,
        live_preview: true,
    },
    VoiceModelInfo {
        id: "whisper-turbo",
        kind: ModelKind::Local { bytes: 1_311_742_559 },
        name: "Whisper large-v3 turbo",
        supports_language: true,
        languages: None,
        live_preview: false,
    },
    VoiceModelInfo {
        id: "cohere-transcribe-03-2026",
        kind: ModelKind::Local { bytes: 2_888_052_036 },
        name: "Cohere Transcribe",
        supports_language: true,
        languages: Some(&COHERE_TRANSCRIBE_LANGUAGES),
        live_preview: false,
    },
    VoiceModelInfo {
        id: ELEVENLABS_VOICE_MODEL_ID,
        kind: ModelKind::Cloud { provider: "elevenlabs" },
        name: "ElevenLabs Scribe v2 Realtime",
        supports_language: true,
        languages: None,
        live_preview: true,
    },
    VoiceModelInfo {
        id: "groq-whisper-large-v3-turbo",
        kind: ModelKind::Cloud { provider: "groq" },
        name: "Groq Whisper large-v3 turbo",
        supports_language: true,
        languages: None,
        live_preview: false,
    },
    VoiceModelInfo {
        id: "groq-whisper-large-v3",
        kind: ModelKind::Cloud { provider: "groq" },
        name: "Groq Whisper large-v3",
        supports_language: true,
        languages: None,
        live_preview: false,
    },
];

pub fn voice_model(id: &str) -> Option<&'static VoiceModelInfo> {
    VOICE_MODELS.iter().find(|model| model.id == id)
}

pub fn is_voice_model_id(value: Option<&Value>) -> bool {
    js::string(value).is_some_and(|id| VOICE_MODEL_IDS.contains(&id))
}

pub fn is_local_voice_model_id(id: &str) -> bool {
    LOCAL_VOICE_MODEL_IDS.contains(&id)
}

pub fn is_groq_voice_model_id(id: &str) -> bool {
    GROQ_VOICE_MODEL_IDS.contains(&id)
}

pub fn is_voice_language(value: Option<&Value>) -> bool {
    js::string(value).is_some_and(|language| language == AUTOMATIC_VOICE_LANGUAGE || WHISPER_LANGUAGES.contains(&language))
}

/// `modelLanguage(model, language)`.
pub fn model_language(model: &VoiceModelInfo, language: &str) -> String {
    match model.languages {
        None => language.to_owned(),
        Some(languages) => languages.iter().find(|candidate| **candidate == language).copied().unwrap_or("en").to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceSettings {
    pub model_id: String,
    pub language: String,
}

impl VoiceSettings {
    pub fn defaults() -> Self {
        Self { model_id: DEFAULT_VOICE_MODEL_ID.to_owned(), language: AUTOMATIC_VOICE_LANGUAGE.to_owned() }
    }

    pub fn to_json(&self) -> Value {
        json!({ "modelId": self.model_id, "language": self.language })
    }
}

/// `defaultVoiceSettings(locale)`.
pub fn default_voice_settings(locale: &str) -> VoiceSettings {
    let lower = locale.to_lowercase();
    let code = lower.split(['-', '_']).next().unwrap_or_default();
    let language = match code {
        "nb" | "nn" => "no",
        "iw" => "he",
        "jv" => "jw",
        other => other,
    };
    if !WHISPER_LANGUAGES.contains(&language) || PARAKEET_TDT_LANGUAGES.contains(&language) {
        return VoiceSettings::defaults();
    }
    VoiceSettings { model_id: "whisper-turbo".to_owned(), language: AUTOMATIC_VOICE_LANGUAGE.to_owned() }
}

pub const SPEECH_MODEL_ID: &str = "supertonic-3";
pub const SPEECH_MODEL_BYTES: u64 = 145_296_838;

pub struct CloudSpeechModel {
    pub id: &'static str,
    pub provider: &'static str,
    pub name: &'static str,
}

pub const CLOUD_SPEECH_MODELS: [CloudSpeechModel; 6] = [
    CloudSpeechModel { id: "elevenlabs-flash-v2.5", provider: "elevenlabs", name: "Flash v2.5" },
    CloudSpeechModel { id: "elevenlabs-multilingual-v2", provider: "elevenlabs", name: "Multilingual v2" },
    CloudSpeechModel { id: "elevenlabs-v4-turbo", provider: "elevenlabs", name: "Eleven v4 Turbo" },
    CloudSpeechModel { id: "elevenlabs-v4", provider: "elevenlabs", name: "Eleven v4" },
    CloudSpeechModel { id: "elevenlabs-v3", provider: "elevenlabs", name: "Eleven v3" },
    CloudSpeechModel { id: "xai-tts", provider: "xai", name: "Text to Speech" },
];

pub fn cloud_speech_model(id: &str) -> Option<&'static CloudSpeechModel> {
    CLOUD_SPEECH_MODELS.iter().find(|model| model.id == id)
}

pub fn is_speech_model_id(value: Option<&Value>) -> bool {
    js::string(value).is_some_and(|id| id == SPEECH_MODEL_ID || cloud_speech_model(id).is_some())
}

pub const ELEVENLABS_SPEECH_VOICES: [&str; 6] = ["alice", "chris", "eric", "george", "jessica", "sarah"];
pub const XAI_SPEECH_VOICES: [&str; 5] = ["eve", "ara", "leo", "rex", "sal"];
pub const SPEECH_VOICES: [&str; 10] = ["F1", "F2", "F3", "F4", "F5", "M1", "M2", "M3", "M4", "M5"];
pub const SPEECH_LANGUAGES: [&str; 31] = [
    "ar", "bg", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "hi", "hr", "hu", "id", "it", "ja", "ko", "lt",
    "lv", "nl", "pl", "pt", "ro", "ru", "sk", "sl", "sv", "tr", "uk", "vi",
];
pub const SPEECH_SPEEDS: [f64; 5] = [0.75, 1.0, 1.25, 1.5, 2.0];
pub const VOICE_TURN_PAUSES: [f64; 4] = [1_500.0, 2_000.0, 3_000.0, 5_000.0];
pub const CODEX_LIVE_VOICES: [&str; 25] = [
    "juniper", "maple", "spruce", "ember", "vale", "breeze", "arbor", "sol", "cove", "aube", "bubbie", "haetsal",
    "hanul", "himari", "leher", "miko", "neer", "porto", "rindo", "rio", "rivage", "selva", "sonna", "tinta", "viola",
];

fn one_of(list: &[&str], value: Option<&Value>) -> bool {
    js::string(value).is_some_and(|text| list.contains(&text))
}

fn number_in(list: &[f64], value: Option<&Value>) -> bool {
    value.and_then(Value::as_f64).is_some_and(|number| list.contains(&number))
}

pub fn is_speech_voice(value: Option<&Value>) -> bool {
    one_of(&SPEECH_VOICES, value)
}
pub fn is_eleven_labs_voice(value: Option<&Value>) -> bool {
    one_of(&ELEVENLABS_SPEECH_VOICES, value)
}
pub fn is_xai_voice(value: Option<&Value>) -> bool {
    one_of(&XAI_SPEECH_VOICES, value)
}
pub fn is_codex_live_voice(value: Option<&Value>) -> bool {
    one_of(&CODEX_LIVE_VOICES, value)
}
pub fn is_speech_speed(value: Option<&Value>) -> bool {
    number_in(&SPEECH_SPEEDS, value)
}
pub fn is_voice_turn_pause(value: Option<&Value>) -> bool {
    number_in(&VOICE_TURN_PAUSES, value)
}
pub fn is_speech_language(value: Option<&Value>) -> bool {
    one_of(&SPEECH_LANGUAGES, value)
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpeechSettings {
    pub read_replies: bool,
    pub model_id: String,
    pub voice: String,
    pub eleven_labs_voice: String,
    pub xai_voice: String,
    pub speed: f64,
    pub codex_live: bool,
    pub codex_live_voice: Option<String>,
    pub turn_pause_ms: f64,
}

impl SpeechSettings {
    /// `DEFAULT_SPEECH_SETTINGS`.
    pub fn defaults() -> Self {
        Self {
            read_replies: false,
            model_id: SPEECH_MODEL_ID.to_owned(),
            voice: "F1".to_owned(),
            eleven_labs_voice: "alice".to_owned(),
            xai_voice: "eve".to_owned(),
            speed: 1.0,
            codex_live: false,
            codex_live_voice: None,
            turn_pause_ms: VOICE_TURN_PAUSES[0],
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "readReplies": self.read_replies,
            "modelId": self.model_id,
            "voice": self.voice,
            "elevenLabsVoice": self.eleven_labs_voice,
            "xaiVoice": self.xai_voice,
            "speed": js::number(self.speed),
            "codexLive": self.codex_live,
            "codexLiveVoice": self.codex_live_voice,
            "turnPauseMs": js::number(self.turn_pause_ms),
        })
    }
}

/// `liveVoiceOf(settings)` (src/main/live-voice-choice.ts).
pub fn live_voice_of(settings: &SpeechSettings) -> Option<String> {
    if let Some(voice) = &settings.codex_live_voice {
        return Some(voice.clone());
    }
    let spoken = match cloud_speech_model(&settings.model_id).map(|model| model.provider) {
        Some("elevenlabs") => &settings.eleven_labs_voice,
        Some("xai") => &settings.xai_voice,
        _ => &settings.voice,
    };
    const FEMALE: [&str; 10] = ["F1", "F2", "F3", "F4", "F5", "alice", "jessica", "sarah", "eve", "ara"];
    const MALE: [&str; 10] = ["M1", "M2", "M3", "M4", "M5", "chris", "eric", "george", "leo", "rex"];
    if FEMALE.contains(&spoken.as_str()) {
        return Some("juniper".to_owned());
    }
    if MALE.contains(&spoken.as_str()) {
        return Some("cove".to_owned());
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceServerRoutes {
    pub dictation: bool,
    pub speech: bool,
    pub transcription_model: Option<String>,
    pub speech_model: Option<String>,
    pub voice: Option<String>,
}

impl VoiceServerRoutes {
    pub fn to_json(&self) -> Value {
        json!({
            "dictation": self.dictation,
            "speech": self.speech,
            "transcriptionModel": self.transcription_model,
            "speechModel": self.speech_model,
            "voice": self.voice,
        })
    }
}

fn optional_name(value: Option<&Value>) -> Option<Option<String>> {
    match value {
        Some(Value::Null) => Some(None),
        Some(Value::String(name)) if !name.is_empty() && js::length(name) <= server_limits::NAME => Some(Some(name.clone())),
        _ => None,
    }
}

/// `isVoiceServerRoutes(value)`: the routes when the value is valid.
pub fn voice_server_routes(value: Option<&Value>) -> Option<VoiceServerRoutes> {
    let record = value?.as_object()?;
    let dictation = record.get("dictation")?.as_bool()?;
    let speech = record.get("speech")?.as_bool()?;
    let transcription_model = optional_name(record.get("transcriptionModel"))?;
    let speech_model = optional_name(record.get("speechModel"))?;
    let voice = optional_name(record.get("voice"))?;
    if dictation && transcription_model.is_none() {
        return None;
    }
    if speech && (speech_model.is_none() || voice.is_none()) {
        return None;
    }
    Some(VoiceServerRoutes { dictation, speech, transcription_model, speech_model, voice })
}

pub const OPENAI_VOICES: [&str; 9] = ["alloy", "ash", "coral", "echo", "fable", "nova", "onyx", "sage", "shimmer"];
pub const VOICE_SERVER_VOICE_PATHS: [&str; 2] = ["audio/voices", "audio/speech/voices"];

// JavaScript's `/i` without `u` folds ASCII letters only (`ſ` is not `s`): `(?i-u)`.
static TRANSCRIPTION_MODEL: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i-u)whisper|transcri|stt|asr|parakeet|scribe|canary|sensevoice|speech-to-text").expect("regex")
});
static SPEECH_MODEL: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i-u)tts|kokoro|piper|orpheus|xtts|kitten|chatterbox|melo|zonos|supertonic|text-to-speech")
        .expect("regex")
});

static REALTIME_ONLY_MODEL: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?:^|/)(?i-u:gpt-)(?:[^/]*[-_.])?(?i-u:realtime|live)(?:[-_.]|$)").expect("regex")
});

fn realtime_only(id: &str) -> bool {
    REALTIME_ONLY_MODEL.is_match(id)
}

/// `voiceServerModelLists(body)`.
pub fn voice_server_model_lists(body: &Value) -> Option<(Vec<String>, Vec<String>)> {
    let data = body.as_object()?.get("data")?.as_array()?;
    let mut transcription: Vec<String> = Vec::new();
    let mut speech: Vec<String> = Vec::new();
    for entry in data {
        let Some(record) = entry.as_object() else { continue };
        let Some(raw) = record.get("id").and_then(Value::as_str) else { continue };
        let id = js::trim(raw);
        if id.is_empty() || js::length(id) > server_limits::NAME {
            continue;
        }
        let task = record.get("task").and_then(Value::as_str).unwrap_or_default();
        let route = if task == "automatic-speech-recognition" {
            Some(&mut transcription)
        } else if task == "text-to-speech" {
            Some(&mut speech)
        } else if realtime_only(id) {
            None
        } else if TRANSCRIPTION_MODEL.is_match(id) {
            Some(&mut transcription)
        } else if SPEECH_MODEL.is_match(id) {
            Some(&mut speech)
        } else {
            None
        };
        if let Some(route) = route
            && !route.iter().any(|known| known == id)
            && route.len() < server_limits::ENTRIES
        {
            route.push(id.to_owned());
        }
    }
    Some((transcription, speech))
}

/// `voiceServerVoiceNames(body)`.
pub fn voice_server_voice_names(body: &Value) -> Vec<String> {
    let empty = Vec::new();
    let list = match body {
        Value::Array(list) => list,
        Value::Object(record) => match (record.get("voices"), record.get("data")) {
            (Some(Value::Array(list)), _) => list,
            (_, Some(Value::Array(list))) => list,
            _ => &empty,
        },
        _ => &empty,
    };
    let mut names: Vec<String> = Vec::new();
    for entry in list {
        let name = match entry {
            Value::String(name) => Some(name.as_str()),
            Value::Object(record) => ["voice_id", "id", "name"].iter().find_map(|key| record.get(*key).and_then(Value::as_str)),
            _ => None,
        };
        let Some(trimmed) = name.map(js::trim) else { continue };
        if trimmed.is_empty() || js::length(trimmed) > server_limits::NAME || names.iter().any(|known| known == trimmed) {
            continue;
        }
        names.push(trimmed.to_owned());
        if names.len() >= server_limits::ENTRIES {
            break;
        }
    }
    names
}

/// `shortVoiceServerModel(model)`.
pub fn short_voice_server_model(model: &str) -> String {
    match model.rsplit('/').next() {
        Some(last) if !last.is_empty() => last.to_owned(),
        _ => model.to_owned(),
    }
}

/// `voiceServerHost(address)`: `new URL(address).host`, or `?`.
pub fn voice_server_host(address: &str) -> String {
    match url::Url::parse(address) {
        Ok(url) => url_host(&url),
        Err(_) => "?".to_owned(),
    }
}

/// `url.host`: the host and a port that is not the default one.
pub fn url_host(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// `url.origin` of an http or https URL.
pub fn http_origin(value: &str) -> Option<String> {
    let url = url::Url::parse(js::trim(value)).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}

/// `decodeVoiceServerWav(wav)`: mono 16-bit PCM and the sample rate, or `None`.
pub fn decode_voice_server_wav(wav: &[u8]) -> Option<(Vec<u8>, u32)> {
    let u16_at = |at: usize| u16::from_le_bytes([wav[at], wav[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes([wav[at], wav[at + 1], wav[at + 2], wav[at + 3]]);
    if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let mut format: Option<(u16, u16, u32, u16)> = None;
    let mut offset: usize = 12;
    while offset + 8 <= wav.len() {
        let id = &wav[offset..offset + 4];
        let declared = u32_at(offset + 4) as usize;
        let start = offset + 8;
        if id == b"fmt " && declared >= 16 && start + 16 <= wav.len() {
            let code = u16_at(start);
            let code = if code == 0xfffe && declared >= 26 && start + 26 <= wav.len() { u16_at(start + 24) } else { code };
            format = Some((code, u16_at(start + 2), u32_at(start + 4), u16_at(start + 14)));
        } else if id == b"data" {
            let (code, channels, sample_rate, bits) = format?;
            let end = if declared == 0 || start + declared > wav.len() { wav.len() } else { start + declared };
            return to_mono_pcm16(wav, start, end, code, channels, sample_rate, bits);
        }
        offset = start + declared + (declared % 2);
    }
    None
}

fn to_mono_pcm16(wav: &[u8], start: usize, end: usize, code: u16, channels: u16, sample_rate: u32, bits: u16) -> Option<(Vec<u8>, u32)> {
    let pcm16 = code == 1 && bits == 16;
    let float32 = code == 3 && bits == 32;
    if (!pcm16 && !float32) || !(1..=8).contains(&channels) || !(8_000..=192_000).contains(&sample_rate) {
        return None;
    }
    let sample_bytes = usize::from(bits / 8);
    let frame_bytes = sample_bytes * usize::from(channels);
    let frames = (end - start) / frame_bytes;
    let mut output = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        let mut sum = 0.0f64;
        for channel in 0..usize::from(channels) {
            let at = start + frame * frame_bytes + channel * sample_bytes;
            sum += if pcm16 {
                f64::from(i16::from_le_bytes([wav[at], wav[at + 1]])) / 32_768.0
            } else {
                f64::from(f32::from_le_bytes([wav[at], wav[at + 1], wav[at + 2], wav[at + 3]]))
            };
        }
        let sample = (sum / f64::from(channels)).clamp(-1.0, 1.0);
        let value = to_int16(js::round(sample * 32_767.0));
        output.extend_from_slice(&value.to_le_bytes());
    }
    Some((output, sample_rate))
}

/// `DataView.setInt16` of a JavaScript number: `ToInt16` (modulo 2^16).
pub fn to_int16(value: f64) -> i16 {
    if !value.is_finite() {
        return 0;
    }
    (value.trunc().rem_euclid(65_536.0) as u32 as u16) as i16
}

/// `encodeVoiceServerWav(pcm, sampleRate)`.
pub fn encode_wav(pcm: &[u8], sample_rate: u32) -> Vec<u8> {
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(pcm);
    wav
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModelFile {
    pub name: String,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModelFiles {
    pub directory: String,
    pub files: Vec<ModelFile>,
    pub retired: Vec<String>,
}

/// The files of each downloaded model (`voice-model-service.ts`, `speech-models.ts`), from `data/models.json`.
pub static MODEL_FILES: LazyLock<BTreeMap<String, ModelFiles>> =
    LazyLock::new(|| serde_json::from_str(include_str!("data/models.json")).expect("voice model data"));

pub fn model_files(id: &str) -> &'static ModelFiles {
    MODEL_FILES.get(id).expect("a downloaded model id")
}

/// A JSON object from pairs, in order.
pub fn object(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(key, value)| (key.to_owned(), value)).collect::<Map<String, Value>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn model_names_fold_ascii_letters_only_like_javascript() {
        let ids = ["WHISPER-1", "\u{17f}tt-small", "Kokoro", "\u{212a}okoro", "GPT-Realtime", "gpt-4o-mini-tts"];
        let body = json!({ "data": ids.iter().map(|id| json!({ "id": id })).collect::<Vec<_>>() });
        let (transcription, speech) = voice_server_model_lists(&body).unwrap();
        assert_eq!(transcription, ["WHISPER-1"]);
        assert_eq!(speech, ["Kokoro", "gpt-4o-mini-tts"]);
        assert!(realtime_only("openai/GPT-4o-REALTIME-preview"));
    }
}
