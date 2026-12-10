//! The speech host (voice-speech-host.ts): the Supertonic voice of the downloaded model, as 16-bit PCM.
use super::sherpa::{Api, GenerationConfig, Strings, Tts, TtsConfig};
use super::{Failure, Libraries, MAXIMUM_THREADS, answer, integer, is_session_config, provider_for, request_id, string};
use serde_json::{Map, Value, json};
use std::path::Path;

const DENOISING_STEPS: i32 = 8;
const VIETNAMESE_MODEL_SPEED: f32 = 1.4;

struct Request {
    library: String,
    model_directory: String,
    text: String,
    language: String,
    speaker_id: f64,
    load_only: bool,
    num_threads: i32,
    session_config: String,
}

struct Loaded {
    key: String,
    tts: Tts<'static>,
}

#[derive(Default)]
pub struct Host {
    libraries: Libraries,
    loaded: Option<Loaded>,
}

impl Host {
    pub fn accept(&mut self, value: &Map<String, Value>) -> Option<Map<String, Value>> {
        let id = request_id(value)?;
        let request = Request {
            library: string(value, "library")?.to_owned(),
            model_directory: string(value, "modelDirectory")?.to_owned(),
            text: string(value, "text")?.to_owned(),
            language: string(value, "language")?.to_owned(),
            speaker_id: value.get("speakerId")?.as_f64()?,
            load_only: value.get("loadOnly")?.as_bool()?,
            num_threads: integer(value, "numThreads", 1.0, MAXIMUM_THREADS)? as i32,
            session_config: string(value, "sessionConfig").filter(|config| is_session_config(config))?.to_owned(),
        };
        Some(match self.speak(&request) {
            Ok((pcm, sample_rate)) => {
                use base64::Engine;
                answer(
                    id,
                    [
                        ("pcm", Value::String(base64::engine::general_purpose::STANDARD.encode(pcm))),
                        ("sampleRate", json!(sample_rate)),
                    ],
                )
            }
            Err(failure) => answer(id, [("error", Value::String(failure.name().to_owned()))]),
        })
    }

    fn speak(&mut self, request: &Request) -> Result<(Vec<u8>, i32), Failure> {
        let tts = self.tts_for(request)?;
        if request.load_only {
            return Ok((Vec::new(), 0));
        }
        let mut strings = Strings::default();
        let mut config = GenerationConfig::zeroed();
        config.sid = to_int32(request.speaker_id);
        config.speed = if request.language == "vi" { VIETNAMESE_MODEL_SPEED } else { 1.0 };
        config.num_steps = DENOISING_STEPS;
        config.extra = strings.add(&json!({ "lang": request.language }).to_string());
        let (samples, sample_rate) = tts.generate(&request.text, &config).ok_or(Failure::InferenceFailed)?;
        Ok((super::signal::to_pcm(&samples), sample_rate))
    }

    /// `ttsFor(request)`: the voice of the last request, or a new one.
    fn tts_for(&mut self, request: &Request) -> Result<&Tts<'static>, Failure> {
        let key = [
            request.library.as_str(),
            request.model_directory.as_str(),
            &request.num_threads.to_string(),
            request.session_config.as_str(),
        ]
        .join("\n");
        if self.loaded.as_ref().is_none_or(|loaded| loaded.key != key) {
            self.loaded = None;
            let api = self.libraries.load(&request.library)?;
            let tts = create(api, request)?;
            self.loaded = Some(Loaded { key, tts });
        }
        self.loaded.as_ref().map(|loaded| &loaded.tts).ok_or(Failure::ModelLoadFailed)
    }
}

fn create(api: &'static Api, request: &Request) -> Result<Tts<'static>, Failure> {
    let mut strings = Strings::default();
    let file = |strings: &mut Strings, name: &str| strings.add(&Path::new(&request.model_directory).join(name).to_string_lossy());
    let mut config = TtsConfig::zeroed();
    let supertonic = &mut config.model.supertonic;
    supertonic.duration_predictor = file(&mut strings, "duration_predictor.int8.onnx");
    supertonic.text_encoder = file(&mut strings, "text_encoder.int8.onnx");
    supertonic.vector_estimator = file(&mut strings, "vector_estimator.int8.onnx");
    supertonic.vocoder = file(&mut strings, "vocoder.int8.onnx");
    supertonic.tts_json = file(&mut strings, "tts.json");
    supertonic.unicode_indexer = file(&mut strings, "unicode_indexer.bin");
    supertonic.voice_style = file(&mut strings, "voice.bin");
    config.model.num_threads = request.num_threads;
    config.model.provider = strings.add(&provider_for(&request.library, &request.session_config));
    config.model.debug = 0;
    config.max_num_sentences = 1;
    Tts::new(api, &config).ok_or(Failure::ModelLoadFailed)
}

/// `Napi::Number::Int32Value()`: ECMAScript ToInt32.
fn to_int32(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    let wrapped = value.trunc().rem_euclid(4_294_967_296.0);
    if wrapped >= 2_147_483_648.0 { (wrapped - 4_294_967_296.0) as i32 } else { wrapped as i32 }
}

#[cfg(test)]
mod tests {
    use super::to_int32;

    #[test]
    fn speaker_ids_wrap_like_int32_value() {
        assert_eq!(to_int32(3.0), 3);
        assert_eq!(to_int32(3.9), 3);
        assert_eq!(to_int32(-1.5), -1);
        assert_eq!(to_int32(2_147_483_648.0), -2_147_483_648);
        assert_eq!(to_int32(f64::NAN), 0);
    }
}
