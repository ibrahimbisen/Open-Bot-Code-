//! The shared contract helpers against the TypeScript contracts (`tests/ts/record-voice.ts`).
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use codebot_voice::contract::{self, SpeechSettings};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/ts-voice-contract.json")).expect("ts-voice-contract.json")
}

#[test]
fn default_settings_match() {
    let recorded = fixture();
    for record in recorded["defaultVoiceSettings"].as_array().unwrap() {
        let locale = record["locale"].as_str().unwrap();
        assert_eq!(contract::default_voice_settings(locale).to_json(), record["settings"], "{locale}");
    }
    assert_eq!(SpeechSettings::defaults().to_json(), recorded["defaultSpeechSettings"]);
    for record in recorded["modelLanguage"].as_array().unwrap() {
        let model = contract::voice_model(record["modelId"].as_str().unwrap()).unwrap();
        let language = record["language"].as_str().unwrap();
        assert_eq!(contract::model_language(model, language), record["used"].as_str().unwrap(), "{} {language}", model.id);
    }
}

#[test]
fn live_voices_match() {
    for record in fixture()["liveVoiceOf"].as_array().unwrap() {
        let mut settings = SpeechSettings::defaults();
        let given = &record["settings"];
        let text = |key: &str| given.get(key).and_then(Value::as_str).map(str::to_owned);
        if let Some(value) = text("modelId") {
            settings.model_id = value;
        }
        if let Some(value) = text("voice") {
            settings.voice = value;
        }
        if let Some(value) = text("elevenLabsVoice") {
            settings.eleven_labs_voice = value;
        }
        if let Some(value) = text("xaiVoice") {
            settings.xai_voice = value;
        }
        if let Some(value) = text("codexLiveVoice") {
            settings.codex_live_voice = Some(value);
        }
        assert_eq!(json!(contract::live_voice_of(&settings)), record["voice"], "{given}");
    }
}

#[test]
fn voice_server_helpers_match() {
    let recorded = fixture();
    for record in recorded["modelLists"].as_array().unwrap() {
        let lists = contract::voice_server_model_lists(&record["body"])
            .map(|(transcription, speech)| json!({ "transcription": transcription, "speech": speech }));
        assert_eq!(lists.unwrap_or(Value::Null), record["lists"], "{}", record["body"]);
    }
    for record in recorded["voiceNames"].as_array().unwrap() {
        assert_eq!(json!(contract::voice_server_voice_names(&record["body"])), record["names"], "{}", record["body"]);
    }
    for record in recorded["shortModels"].as_array().unwrap() {
        let model = record["model"].as_str().unwrap();
        assert_eq!(contract::short_voice_server_model(model), record["short"].as_str().unwrap(), "{model}");
    }
    for record in recorded["hosts"].as_array().unwrap() {
        let address = record["address"].as_str().unwrap();
        assert_eq!(contract::voice_server_host(address), record["host"].as_str().unwrap(), "{address}");
    }
    for record in recorded["wavs"].as_array().unwrap() {
        let wav = STANDARD.decode(record["wav"].as_str().unwrap()).unwrap();
        let decoded = contract::decode_voice_server_wav(&wav)
            .map(|(pcm, rate)| json!({ "pcm": STANDARD.encode(pcm), "sampleRate": rate }));
        assert_eq!(decoded.unwrap_or(Value::Null), record["decoded"], "{}", record["wav"]);
    }
    for record in recorded["encodedWavs"].as_array().unwrap() {
        let pcm = STANDARD.decode(record["pcm"].as_str().unwrap()).unwrap();
        let rate = record["sampleRate"].as_u64().unwrap() as u32;
        assert_eq!(STANDARD.encode(contract::encode_wav(&pcm, rate)), record["wav"].as_str().unwrap());
    }
}
