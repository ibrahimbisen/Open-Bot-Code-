//! The sherpa-onnx C API (`sherpa-onnx/c-api/c-api.h` of v2.0.3), loaded at run time from the voice runtime folder:
//! the same library that Electron's `sherpa-onnx.node` addon wraps. Configs are filled as the addon fills them: the
//! struct is zeroed and only the fields that the TypeScript host sets are written, so the C API applies the same
//! defaults.
#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_void};
use std::path::Path;
use std::ptr;

type Text = *const c_char;

macro_rules! zeroed {
    ($($name:ident),* $(,)?) => {
        $(impl $name {
            pub fn zeroed() -> Self {
                // SAFETY: every field is an integer, a float or a raw pointer; all zero bits are valid for them.
                unsafe { std::mem::zeroed() }
            }
        })*
    };
}

#[repr(C)]
pub struct FeatureConfig {
    pub sample_rate: i32,
    pub feature_dim: i32,
}

#[repr(C)]
pub struct TransducerConfig {
    pub encoder: Text,
    pub decoder: Text,
    pub joiner: Text,
}

#[repr(C)]
pub struct OneModel {
    pub model: Text,
}

#[repr(C)]
pub struct WhisperConfig {
    pub encoder: Text,
    pub decoder: Text,
    pub language: Text,
    pub task: Text,
    pub tail_paddings: i32,
    pub enable_token_timestamps: i32,
    pub enable_segment_timestamps: i32,
}

#[repr(C)]
pub struct CanaryConfig {
    pub encoder: Text,
    pub decoder: Text,
    pub src_lang: Text,
    pub tgt_lang: Text,
    pub use_pnc: i32,
}

#[repr(C)]
pub struct CohereTranscribeConfig {
    pub encoder: Text,
    pub decoder: Text,
    pub language: Text,
    pub use_punct: i32,
    pub use_itn: i32,
}

#[repr(C)]
pub struct EncoderDecoderConfig {
    pub encoder: Text,
    pub decoder: Text,
}

#[repr(C)]
pub struct MoonshineConfig {
    pub preprocessor: Text,
    pub encoder: Text,
    pub uncached_decoder: Text,
    pub cached_decoder: Text,
    pub merged_decoder: Text,
}

#[repr(C)]
pub struct LmConfig {
    pub model: Text,
    pub scale: f32,
}

#[repr(C)]
pub struct SenseVoiceConfig {
    pub model: Text,
    pub language: Text,
    pub use_itn: i32,
}

#[repr(C)]
pub struct FunAsrNanoConfig {
    pub encoder_adaptor: Text,
    pub llm: Text,
    pub embedding: Text,
    pub tokenizer: Text,
    pub system_prompt: Text,
    pub user_prompt: Text,
    pub max_new_tokens: i32,
    pub temperature: f32,
    pub top_p: f32,
    pub seed: i32,
    pub language: Text,
    pub itn: i32,
    pub hotwords: Text,
}

#[repr(C)]
pub struct Qwen3AsrConfig {
    pub conv_frontend: Text,
    pub encoder: Text,
    pub decoder: Text,
    pub tokenizer: Text,
    pub max_total_len: i32,
    pub max_new_tokens: i32,
    pub temperature: f32,
    pub top_p: f32,
    pub seed: i32,
    pub hotwords: Text,
}

#[repr(C)]
pub struct OfflineModelConfig {
    pub transducer: TransducerConfig,
    pub paraformer: OneModel,
    pub nemo_ctc: OneModel,
    pub whisper: WhisperConfig,
    pub tdnn: OneModel,
    pub tokens: Text,
    pub num_threads: i32,
    pub debug: i32,
    pub provider: Text,
    pub model_type: Text,
    pub modeling_unit: Text,
    pub bpe_vocab: Text,
    pub telespeech_ctc: Text,
    pub sense_voice: SenseVoiceConfig,
    pub moonshine: MoonshineConfig,
    pub fire_red_asr: EncoderDecoderConfig,
    pub dolphin: OneModel,
    pub zipformer_ctc: OneModel,
    pub canary: CanaryConfig,
    pub wenet_ctc: OneModel,
    pub omnilingual: OneModel,
    pub medasr: OneModel,
    pub funasr_nano: FunAsrNanoConfig,
    pub fire_red_asr_ctc: OneModel,
    pub qwen3_asr: Qwen3AsrConfig,
    pub cohere_transcribe: CohereTranscribeConfig,
}

#[repr(C)]
pub struct HomophoneReplacerConfig {
    pub dict_dir: Text,
    pub lexicon: Text,
    pub rule_fsts: Text,
}

#[repr(C)]
pub struct CtcFstDecoderConfig {
    pub graph: Text,
    pub max_active: i32,
}

#[repr(C)]
pub struct OfflineRecognizerConfig {
    pub feat_config: FeatureConfig,
    pub model_config: OfflineModelConfig,
    pub lm_config: LmConfig,
    pub decoding_method: Text,
    pub max_active_paths: i32,
    pub hotwords_file: Text,
    pub hotwords_score: f32,
    pub rule_fsts: Text,
    pub rule_fars: Text,
    pub blank_penalty: f32,
    pub hr: HomophoneReplacerConfig,
    pub ctc_fst_decoder_config: CtcFstDecoderConfig,
}

#[repr(C)]
pub struct VadDetectorConfig {
    pub model: Text,
    pub threshold: f32,
    pub min_silence_duration: f32,
    pub min_speech_duration: f32,
    pub window_size: i32,
    pub max_speech_duration: f32,
}

#[repr(C)]
pub struct VadModelConfig {
    pub silero_vad: VadDetectorConfig,
    pub sample_rate: i32,
    pub num_threads: i32,
    pub provider: Text,
    pub debug: i32,
    pub ten_vad: VadDetectorConfig,
}

#[repr(C)]
pub struct TtsVitsConfig {
    pub model: Text,
    pub lexicon: Text,
    pub tokens: Text,
    pub data_dir: Text,
    pub noise_scale: f32,
    pub noise_scale_w: f32,
    pub length_scale: f32,
    pub dict_dir: Text,
}

#[repr(C)]
pub struct TtsMatchaConfig {
    pub acoustic_model: Text,
    pub vocoder: Text,
    pub lexicon: Text,
    pub tokens: Text,
    pub data_dir: Text,
    pub noise_scale: f32,
    pub length_scale: f32,
    pub dict_dir: Text,
}

#[repr(C)]
pub struct TtsKokoroConfig {
    pub model: Text,
    pub voices: Text,
    pub tokens: Text,
    pub data_dir: Text,
    pub length_scale: f32,
    pub dict_dir: Text,
    pub lexicon: Text,
    pub lang: Text,
}

#[repr(C)]
pub struct TtsKittenConfig {
    pub model: Text,
    pub voices: Text,
    pub tokens: Text,
    pub data_dir: Text,
    pub length_scale: f32,
    pub lexicon: Text,
}

#[repr(C)]
pub struct TtsZipvoiceConfig {
    pub tokens: Text,
    pub encoder: Text,
    pub decoder: Text,
    pub vocoder: Text,
    pub data_dir: Text,
    pub lexicon: Text,
    pub feat_scale: f32,
    pub t_shift: f32,
    pub target_rms: f32,
    pub guidance_scale: f32,
}

#[repr(C)]
pub struct TtsPocketConfig {
    pub lm_flow: Text,
    pub lm_main: Text,
    pub encoder: Text,
    pub decoder: Text,
    pub text_conditioner: Text,
    pub vocab_json: Text,
    pub token_scores_json: Text,
    pub voice_embedding_cache_capacity: i32,
}

#[repr(C)]
pub struct TtsSupertonicConfig {
    pub duration_predictor: Text,
    pub text_encoder: Text,
    pub vector_estimator: Text,
    pub vocoder: Text,
    pub tts_json: Text,
    pub unicode_indexer: Text,
    pub voice_style: Text,
}

#[repr(C)]
pub struct TtsModelConfig {
    pub vits: TtsVitsConfig,
    pub num_threads: i32,
    pub debug: i32,
    pub provider: Text,
    pub matcha: TtsMatchaConfig,
    pub kokoro: TtsKokoroConfig,
    pub kitten: TtsKittenConfig,
    pub zipvoice: TtsZipvoiceConfig,
    pub pocket: TtsPocketConfig,
    pub supertonic: TtsSupertonicConfig,
}

#[repr(C)]
pub struct TtsConfig {
    pub model: TtsModelConfig,
    pub rule_fsts: Text,
    pub max_num_sentences: i32,
    pub rule_fars: Text,
    pub silence_scale: f32,
}

#[repr(C)]
pub struct GeneratedAudio {
    pub samples: *const f32,
    pub n: i32,
    pub sample_rate: i32,
}

#[repr(C)]
pub struct GenerationConfig {
    pub silence_scale: f32,
    pub speed: f32,
    pub sid: i32,
    pub reference_audio: *const f32,
    pub reference_audio_len: i32,
    pub reference_sample_rate: i32,
    pub reference_text: Text,
    pub num_steps: i32,
    pub extra: Text,
    pub phoneme_codepoints: *const i32,
    pub phoneme_codepoints_lens: *const i32,
    pub phoneme_codepoints_num_sentences: i32,
    pub tokens: *const *const c_char,
    pub tokens_lens: *const i32,
    pub tokens_num_sentences: i32,
}

zeroed!(OfflineRecognizerConfig, VadModelConfig, TtsConfig, GenerationConfig);

type Handle = *const c_void;
type ProgressCallback = Option<unsafe extern "C" fn(*const f32, i32, f32, *mut c_void) -> i32>;

/// The functions of the C API that the hosts use.
pub struct Api {
    create_recognizer: unsafe extern "C" fn(*const OfflineRecognizerConfig) -> Handle,
    destroy_recognizer: unsafe extern "C" fn(Handle),
    set_recognizer_config: unsafe extern "C" fn(Handle, *const OfflineRecognizerConfig),
    create_stream: unsafe extern "C" fn(Handle) -> Handle,
    destroy_stream: unsafe extern "C" fn(Handle),
    stream_set_option: unsafe extern "C" fn(Handle, Text, Text),
    accept_waveform: unsafe extern "C" fn(Handle, i32, *const f32, i32),
    decode_stream: unsafe extern "C" fn(Handle, Handle),
    result_json: unsafe extern "C" fn(Handle) -> Text,
    destroy_result_json: unsafe extern "C" fn(Text),
    create_vad: unsafe extern "C" fn(*const VadModelConfig, f32) -> Handle,
    destroy_vad: unsafe extern "C" fn(Handle),
    vad_accept: unsafe extern "C" fn(Handle, *const f32, i32),
    vad_empty: unsafe extern "C" fn(Handle) -> i32,
    vad_flush: unsafe extern "C" fn(Handle),
    create_tts: unsafe extern "C" fn(*const TtsConfig) -> Handle,
    destroy_tts: unsafe extern "C" fn(Handle),
    tts_generate: unsafe extern "C" fn(Handle, Text, *const GenerationConfig, ProgressCallback, *mut c_void) -> *const GeneratedAudio,
    destroy_audio: unsafe extern "C" fn(*const GeneratedAudio),
    _library: libloading::Library,
}

/// The library file of the C API in the voice runtime folder.
pub fn library_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "sherpa-onnx-c-api.dll"
    } else if cfg!(target_os = "macos") {
        "libsherpa-onnx-c-api.dylib"
    } else {
        "libsherpa-onnx-c-api.so"
    }
}

impl Api {
    /// Loads the library; `None` when it or one of its functions cannot be loaded (`runtime-unavailable`).
    pub fn load(path: &Path) -> Option<Self> {
        // SAFETY: loading runs the library's initializers; this is the sherpa-onnx runtime that the app ships.
        let library = unsafe { open(path) }.ok()?;
        macro_rules! symbol {
            ($name:literal) => {
                // SAFETY: the type is the C declaration of this function in c-api.h v2.0.3.
                *unsafe { library.get(concat!($name, "\0").as_bytes()) }.ok()?
            };
        }
        Some(Self {
            create_recognizer: symbol!("SherpaOnnxCreateOfflineRecognizer"),
            destroy_recognizer: symbol!("SherpaOnnxDestroyOfflineRecognizer"),
            set_recognizer_config: symbol!("SherpaOnnxOfflineRecognizerSetConfig"),
            create_stream: symbol!("SherpaOnnxCreateOfflineStream"),
            destroy_stream: symbol!("SherpaOnnxDestroyOfflineStream"),
            stream_set_option: symbol!("SherpaOnnxOfflineStreamSetOption"),
            accept_waveform: symbol!("SherpaOnnxAcceptWaveformOffline"),
            decode_stream: symbol!("SherpaOnnxDecodeOfflineStream"),
            result_json: symbol!("SherpaOnnxGetOfflineStreamResultAsJson"),
            destroy_result_json: symbol!("SherpaOnnxDestroyOfflineStreamResultJson"),
            create_vad: symbol!("SherpaOnnxCreateVoiceActivityDetector"),
            destroy_vad: symbol!("SherpaOnnxDestroyVoiceActivityDetector"),
            vad_accept: symbol!("SherpaOnnxVoiceActivityDetectorAcceptWaveform"),
            vad_empty: symbol!("SherpaOnnxVoiceActivityDetectorEmpty"),
            vad_flush: symbol!("SherpaOnnxVoiceActivityDetectorFlush"),
            create_tts: symbol!("SherpaOnnxCreateOfflineTts"),
            destroy_tts: symbol!("SherpaOnnxDestroyOfflineTts"),
            tts_generate: symbol!("SherpaOnnxOfflineTtsGenerateWithConfig"),
            destroy_audio: symbol!("SherpaOnnxDestroyOfflineTtsGeneratedAudio"),
            _library: library,
        })
    }
}

#[cfg(windows)]
unsafe fn open(path: &Path) -> Result<libloading::Library, libloading::Error> {
    use libloading::os::windows::{LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, Library};
    // SAFETY: as `Library::new`; the flags make Windows find onnxruntime.dll next to the library.
    unsafe { Library::load_with_flags(path, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS) }.map(Into::into)
}

#[cfg(not(windows))]
unsafe fn open(path: &Path) -> Result<libloading::Library, libloading::Error> {
    // SAFETY: the caller accepts the library's initializers.
    unsafe { libloading::Library::new(path) }
}

/// A C string as the addon makes one from a JavaScript string: it ends at the first NUL.
pub fn c_string(text: &str) -> CString {
    let end = text.find('\0').unwrap_or(text.len());
    CString::new(&text[..end]).unwrap_or_default()
}

/// Owned C strings that live as long as the config that points to them.
#[derive(Default)]
pub struct Strings(Vec<CString>);

impl Strings {
    pub fn add(&mut self, text: &str) -> Text {
        let owned = c_string(text);
        let pointer = owned.as_ptr();
        self.0.push(owned);
        pointer
    }
}

pub struct Recognizer<'a> {
    api: &'a Api,
    handle: Handle,
}

impl<'a> Recognizer<'a> {
    /// `SherpaOnnxCreateOfflineRecognizer`; `None` when the C API refuses the config or the model.
    pub fn new(api: &'a Api, config: &OfflineRecognizerConfig) -> Option<Self> {
        // SAFETY: `config` and the strings it points to outlive the call.
        let handle = unsafe { (api.create_recognizer)(config) };
        (!handle.is_null()).then_some(Self { api, handle })
    }

    pub fn set_config(&self, config: &OfflineRecognizerConfig) {
        // SAFETY: `handle` is a live recognizer; `config` outlives the call.
        unsafe { (self.api.set_recognizer_config)(self.handle, config) }
    }

    /// Decodes one stream: the options, the samples, the decode, and the result JSON. `None` when the C API fails.
    pub fn decode(&self, options: &[(&str, &str)], samples: &[f32], sample_rate: i32) -> Option<String> {
        // SAFETY: `handle` is a live recognizer.
        let stream = unsafe { (self.api.create_stream)(self.handle) };
        if stream.is_null() {
            return None;
        }
        let mut strings = Strings::default();
        for (key, value) in options {
            let (key, value) = (strings.add(key), strings.add(value));
            // SAFETY: `stream` is live; the strings outlive the call.
            unsafe { (self.api.stream_set_option)(stream, key, value) };
        }
        let length = i32::try_from(samples.len()).unwrap_or(i32::MAX);
        // SAFETY: `samples` holds `length` floats; the C API copies them.
        unsafe { (self.api.accept_waveform)(stream, sample_rate, samples.as_ptr(), length) };
        // SAFETY: both handles are live.
        unsafe { (self.api.decode_stream)(self.handle, stream) };
        // SAFETY: `stream` is live; the returned text is freed with its own function.
        let json = unsafe { (self.api.result_json)(stream) };
        let text = (!json.is_null()).then(|| {
            // SAFETY: the C API returns a NUL-terminated string.
            let text = unsafe { CStr::from_ptr(json) }.to_string_lossy().into_owned();
            // SAFETY: `json` came from `result_json`.
            unsafe { (self.api.destroy_result_json)(json) };
            text
        });
        // SAFETY: `stream` came from `create_stream` and is not used again.
        unsafe { (self.api.destroy_stream)(stream) };
        text
    }
}

impl Drop for Recognizer<'_> {
    fn drop(&mut self) {
        // SAFETY: `handle` came from `create_recognizer` and is not used again.
        unsafe { (self.api.destroy_recognizer)(self.handle) }
    }
}

pub struct Detector<'a> {
    api: &'a Api,
    handle: Handle,
}

impl<'a> Detector<'a> {
    pub fn new(api: &'a Api, config: &VadModelConfig, buffer_seconds: f32) -> Option<Self> {
        // SAFETY: `config` and its strings outlive the call.
        let handle = unsafe { (api.create_vad)(config, buffer_seconds) };
        (!handle.is_null()).then_some(Self { api, handle })
    }

    pub fn accept(&self, samples: &[f32]) {
        let length = i32::try_from(samples.len()).unwrap_or(i32::MAX);
        // SAFETY: `samples` holds `length` floats; the detector is live.
        unsafe { (self.api.vad_accept)(self.handle, samples.as_ptr(), length) }
    }

    pub fn is_empty(&self) -> bool {
        // SAFETY: the detector is live.
        unsafe { (self.api.vad_empty)(self.handle) != 0 }
    }

    pub fn flush(&self) {
        // SAFETY: the detector is live.
        unsafe { (self.api.vad_flush)(self.handle) }
    }
}

impl Drop for Detector<'_> {
    fn drop(&mut self) {
        // SAFETY: `handle` came from `create_vad` and is not used again.
        unsafe { (self.api.destroy_vad)(self.handle) }
    }
}

pub struct Tts<'a> {
    api: &'a Api,
    handle: Handle,
}

impl<'a> Tts<'a> {
    pub fn new(api: &'a Api, config: &TtsConfig) -> Option<Self> {
        // SAFETY: `config` and its strings outlive the call.
        let handle = unsafe { (api.create_tts)(config) };
        (!handle.is_null()).then_some(Self { api, handle })
    }

    /// `SherpaOnnxOfflineTtsGenerateWithConfig`: the samples and the sample rate, or `None`.
    pub fn generate(&self, text: &str, config: &GenerationConfig) -> Option<(Vec<f32>, i32)> {
        let text = c_string(text);
        // SAFETY: the TTS is live; `text` and `config` outlive the call; no progress callback.
        let audio = unsafe { (self.api.tts_generate)(self.handle, text.as_ptr(), config, None, ptr::null_mut()) };
        if audio.is_null() {
            return None;
        }
        // SAFETY: `audio` is a live result of the C API.
        let (samples, count, rate) = unsafe { ((*audio).samples, (*audio).n, (*audio).sample_rate) };
        let copied = if samples.is_null() || count <= 0 {
            Vec::new()
        } else {
            // SAFETY: the result holds `count` floats at `samples`.
            unsafe { std::slice::from_raw_parts(samples, count as usize) }.to_vec()
        };
        // SAFETY: `audio` came from `tts_generate` and is not used again.
        unsafe { (self.api.destroy_audio)(audio) };
        Some((copied, rate))
    }
}

impl Drop for Tts<'_> {
    fn drop(&mut self) {
        // SAFETY: `handle` came from `create_tts` and is not used again.
        unsafe { (self.api.destroy_tts)(self.handle) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    /// Sizes and offsets that a C compiler gives for c-api.h v2.0.3 on 64-bit targets (`tests/fixtures/c-layout.json`).
    #[test]
    fn the_structs_have_the_c_layout() {
        let layout: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/c-layout.json")).expect("layout fixture");
        let check = |name: &str, value: usize| assert_eq!(layout[name].as_u64(), Some(value as u64), "{name}");
        check("OfflineRecognizerConfig", size_of::<OfflineRecognizerConfig>());
        check("OfflineModelConfig", size_of::<OfflineModelConfig>());
        check("OfflineModelConfig.cohere_transcribe", offset_of!(OfflineModelConfig, cohere_transcribe));
        check("OfflineModelConfig.tokens", offset_of!(OfflineModelConfig, tokens));
        check("OfflineModelConfig.provider", offset_of!(OfflineModelConfig, provider));
        check("OfflineModelConfig.model_type", offset_of!(OfflineModelConfig, model_type));
        check("OfflineModelConfig.whisper", offset_of!(OfflineModelConfig, whisper));
        check("OfflineModelConfig.funasr_nano", offset_of!(OfflineModelConfig, funasr_nano));
        check("OfflineModelConfig.qwen3_asr", offset_of!(OfflineModelConfig, qwen3_asr));
        check("OfflineRecognizerConfig.model_config", offset_of!(OfflineRecognizerConfig, model_config));
        check("OfflineRecognizerConfig.lm_config", offset_of!(OfflineRecognizerConfig, lm_config));
        check("OfflineRecognizerConfig.hr", offset_of!(OfflineRecognizerConfig, hr));
        check("OfflineRecognizerConfig.ctc_fst_decoder_config", offset_of!(OfflineRecognizerConfig, ctc_fst_decoder_config));
        check("VadModelConfig", size_of::<VadModelConfig>());
        check("VadModelConfig.provider", offset_of!(VadModelConfig, provider));
        check("VadModelConfig.ten_vad", offset_of!(VadModelConfig, ten_vad));
        check("TtsConfig", size_of::<TtsConfig>());
        check("TtsModelConfig", size_of::<TtsModelConfig>());
        check("TtsModelConfig.provider", offset_of!(TtsModelConfig, provider));
        check("TtsModelConfig.supertonic", offset_of!(TtsModelConfig, supertonic));
        check("TtsConfig.max_num_sentences", offset_of!(TtsConfig, max_num_sentences));
        check("TtsConfig.silence_scale", offset_of!(TtsConfig, silence_scale));
        check("GenerationConfig", size_of::<GenerationConfig>());
        check("GenerationConfig.num_steps", offset_of!(GenerationConfig, num_steps));
        check("GenerationConfig.extra", offset_of!(GenerationConfig, extra));
        check("GenerationConfig.tokens_num_sentences", offset_of!(GenerationConfig, tokens_num_sentences));
        check("GeneratedAudio", size_of::<GeneratedAudio>());
    }
}
