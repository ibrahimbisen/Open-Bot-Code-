//! The renderer input parsers against the outcomes recorded from voice-inputs.ts (`tests/ts/record-voice.ts`).
use codebot_voice::error::{VoiceError, VoiceResult};
use codebot_voice::{bytes, inputs};
use serde_json::{Value, json};

/// The generators of `voice-cases.json`: `{"$zeros": n}` (n zero bytes) and `{"$repeat": [text, n]}`.
fn expand(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(expand).collect()),
        Value::Object(record) => {
            if let Some(count) = record.get("$zeros").and_then(Value::as_u64) {
                return bytes::encode(&vec![0; count as usize]);
            }
            if let Some(Value::Array(repeat)) = record.get("$repeat") {
                let text = repeat[0].as_str().unwrap_or_default();
                return Value::String(text.repeat(repeat[1].as_u64().unwrap_or(0) as usize));
            }
            Value::Object(record.iter().map(|(key, item)| (key.clone(), expand(item))).collect())
        }
        other => other.clone(),
    }
}

fn connection(connection: &inputs::ServerConnection) -> Value {
    json!({ "address": connection.address, "apiKey": connection.api_key })
}

fn parse(parser: &str, input: &Value) -> VoiceResult<Value> {
    Ok(match parser {
        "voiceTranscription" => json!({ "audio": bytes::encode(&inputs::voice_transcription(input)?) }),
        "voiceRecording" => json!({ "audio": bytes::encode(&inputs::voice_recording(input)?) }),
        "voiceModelRequest" => json!({ "modelId": inputs::voice_model_request(input)? }),
        "voiceSettings" => inputs::voice_settings(input)?.to_json(),
        "voiceApiKey" => {
            let (provider, key) = inputs::voice_api_key(input)?;
            json!({ "provider": provider, "key": key })
        }
        "speechApiKey" => {
            let (provider, key) = inputs::speech_api_key(input)?;
            json!({ "provider": provider, "key": key })
        }
        "voiceStream" => json!({ "streamId": inputs::voice_stream(input)? }),
        "voiceStreamAudio" => {
            let (stream_id, pcm) = inputs::voice_stream_audio(input)?;
            json!({ "streamId": stream_id, "pcm": bytes::encode(&pcm) })
        }
        "speechSettings" => inputs::speech_settings(input)?.to_json(),
        "voiceLiveStart" => {
            let (server_id, (agent_id, sdp)) = inputs::agent_request(input, inputs::voice_live_start)?;
            json!({ "serverId": server_id, "payload": { "agentId": agent_id, "sdp": sdp } })
        }
        "voiceLiveStop" => json!({ "sessionId": inputs::voice_live_stop(input)? }),
        "speechInput" => {
            let (text, language) = inputs::speech_input(input)?;
            json!({ "text": text, "language": language })
        }
        "voiceServerConnection" => connection(&inputs::voice_server_connection(input)?),
        "voiceServerSave" => match inputs::voice_server_save(input)? {
            None => json!({ "server": null }),
            Some((server, routes)) => {
                let mut saved = connection(&server);
                saved["routes"] = routes.to_json();
                json!({ "server": saved })
            }
        },
        other => panic!("unknown parser {other}"),
    })
}

fn outcome(result: VoiceResult<Value>) -> Value {
    match result {
        Ok(value) => json!({ "result": value }),
        Err(VoiceError { message, reference }) => json!({ "error": message, "reference": reference }),
    }
}

#[test]
fn parsers_match_the_typescript_outcomes() {
    let records: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/ts-voice-inputs.json")).expect("ts-voice-inputs.json");
    assert!(records.len() > 100);
    let mut failures = Vec::new();
    for record in &records {
        let parser = record["parser"].as_str().unwrap_or_default();
        let input = expand(&record["input"]);
        let expected = match record.get("result") {
            Some(result) => json!({ "result": expand(result) }),
            None => json!({ "error": record["error"], "reference": record["reference"] }),
        };
        let actual = outcome(parse(parser, &input));
        if actual != expected {
            failures.push(format!("{parser} {}\n  expected {expected}\n  actual   {actual}", record["input"]));
        }
    }
    assert!(failures.is_empty(), "{} mismatches:\n{}", failures.len(), failures.join("\n"));
}
