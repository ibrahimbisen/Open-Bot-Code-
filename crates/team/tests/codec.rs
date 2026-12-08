//! Replays what the TypeScript Team protocol code recorded (`tests/ts/record-team.ts`).
mod common;

use codebot_team::capabilities::registry;
use codebot_team::framing::*;
use codebot_team::support::*;
use common::{expect_result, fixture, strings};
use serde_json::{Value, json};

fn opt_i64(value: &Value) -> Option<i64> {
    value.as_i64()
}

#[test]
fn capability_registry_matches() {
    let data = fixture("capabilities.json");
    let reg = registry();
    let names: Vec<String> = data["registry"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(reg.current(), names);
    assert!(names.len() > 300);
    for placement in data["registry"].as_array().unwrap() {
        let name = placement["name"].as_str().unwrap();
        assert_eq!(u64::from(reg.since(name)), placement["since"].as_u64().unwrap(), "{name}");
        assert_eq!(reg.bootstrap().contains(&name.to_string()), placement["bootstrap"].as_bool().unwrap(), "{name}");
    }
    for entry in data["limitFor"].as_array().unwrap() {
        assert_eq!(reg.capability_limit(opt_i64(&entry["protocol"])) as u64, entry["limit"].as_u64().unwrap(), "{entry}");
    }
    for entry in data["forProtocol"].as_array().unwrap() {
        assert_eq!(reg.for_protocol(opt_i64(&entry["protocol"])), strings(&entry["capabilities"]), "{entry}");
    }
    for entry in data["visible"].as_array().unwrap() {
        let out = reg.visible_to_protocol(&strings(&entry["input"]), entry["protocol"].as_i64().unwrap());
        assert_eq!(out, strings(&entry["output"]));
    }
    for entry in data["isCurrent"].as_array().unwrap() {
        assert_eq!(reg.is_current(entry["name"].as_str().unwrap()), entry["value"].as_bool().unwrap());
    }
    // The fixed lists of the older versions.
    for (key, list) in data["constants"].as_object().unwrap() {
        let version: u32 = key[1..].parse().unwrap();
        assert_eq!(reg.version_constant(version).unwrap(), strings(list).as_slice(), "{key}");
    }
    assert_eq!(reg.legacy(&reg.current()).len(), reg.placements.iter().filter(|p| p.since == 1).count());
}

fn result_of<T>(result: Result<T, codebot_team::error::ProtocolError>, to_value: impl Fn(T) -> Value) -> Result<Value, String> {
    result.map(to_value).map_err(|e| e.to_string())
}

#[test]
fn support_decoders_match_for_every_version() {
    let cases = fixture("support.json");
    let cases = cases.as_array().unwrap();
    assert!(cases.len() > 45);
    for case in cases {
        let input = &case["input"];
        let label = |name: &str| format!("{name}: {input}");
        expect_result(&label("v1"), &case["v1"], result_of(decode_support_v1(input), |s| s.to_value()), true);
        expect_result(&label("providerAware4"), &case["providerAware4"], result_of(decode_support_provider_aware(input), |s| s.to_value()), true);
        expect_result(&label("providerAware128"), &case["providerAware128"], result_of(decode_support(input, 128), |s| s.to_value()), true);
        expect_result(&label("v9"), &case["v9"], result_of(decode_support_v9(input), |s| s.to_value()), true);
        expect_result(&label("v10"), &case["v10"], result_of(decode_support_v10(input), |s| s.to_value()), true);
        assert_eq!(has_v10_lists(input), case["hasV10Lists"].as_bool().unwrap(), "{input}");
        expect_result(&label("expanded"), &case["expanded"], result_of(decode_support_expanded(input), |s| s.to_value()), true);
    }
}

#[test]
fn capability_lists_headers_and_expansion_match() {
    let data = fixture("capability-lists.json");
    for case in data["read"].as_array().unwrap() {
        let read = read_capability_lists_v10(&case["capabilities"], &case["absent"]);
        let recorded = &case["read"]["ok"];
        match read {
            Some(lists) => assert_eq!(json!({"capabilities": lists.capabilities, "absent": lists.absent}), *recorded),
            None => assert!(recorded.is_null(), "{case}"),
        }
        let decoded = decode_capability_lists_v10(&case["capabilities"], &case["absent"]);
        expect_result(
            "decode lists",
            &case["decode"],
            result_of(decoded, |l| json!({"capabilities": l.capabilities, "absent": l.absent})),
            true,
        );
    }
    for case in data["expand"].as_array().unwrap() {
        let lists = CapabilityLists { capabilities: strings(&case["lists"]["capabilities"]), absent: strings(&case["lists"]["absent"]) };
        assert_eq!(expand_capabilities_v10(&lists), strings(&case["output"]));
    }
    for case in data["encode"].as_array().unwrap() {
        let lists = encode_capabilities_v10(&strings(&case["capabilities"]));
        assert_eq!(json!({"capabilities": lists.capabilities, "absent": lists.absent}), case["output"]);
    }
    for case in data["headers"].as_array().unwrap() {
        let protocol = opt_i64(&case["protocol"]);
        let capabilities = strings(&case["capabilities"]);
        let (list, absent) = capability_lists(protocol, &capabilities);
        let mut expected = json!({"capabilities": list});
        if let Some(absent) = absent {
            expected["absent"] = json!(absent);
        }
        assert_eq!(expected, case["lists"]);
        let headers = capability_headers(protocol, &capabilities);
        let expected_headers: Vec<(String, String)> =
            case["headers"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect();
        assert_eq!(headers, expected_headers);
    }
}

fn range(value: &Value) -> ProtocolRange {
    ProtocolRange { minimum: value["minimum"].as_u64().unwrap() as u32, maximum: value["maximum"].as_u64().unwrap() as u32 }
}

#[test]
fn version_negotiation_matches() {
    let data = fixture("negotiation.json");
    assert_eq!(range(&data["webrtcClient"]), WEBRTC_CLIENT_PROTOCOL);
    assert_eq!(range(&data["webClient"]), WEB_CLIENT_PROTOCOL);
    for case in data["pairs"].as_array().unwrap() {
        let (local, remote) = (range(&case["local"]), range(&case["remote"]));
        assert_eq!(highest_common_protocol(local, remote).map(u64::from), case["highest"].as_u64(), "{case}");
        assert_eq!(protocol_update_direction(local, remote).map(UpdateDirection::as_str), case["direction"].as_str(), "{case}");
    }
    for case in data["webrtc"].as_array().unwrap() {
        let client = if case["client"].is_null() { WEBRTC_CLIENT_PROTOCOL } else { range(&case["client"]) };
        let negotiated = negotiate(range(&case["host"]), client);
        assert_eq!(negotiated.protocol.map(u64::from), case["result"]["protocol"].as_u64(), "{case}");
        assert_eq!(negotiated.update.map(UpdateDirection::as_str), case["result"]["update"].as_str(), "{case}");
    }
}

#[tokio::test]
async fn host_compatibility_reads_match() {
    let data = fixture("negotiation.json");
    let cases = data["readCompatibility"].as_array().unwrap();
    assert!(cases.len() >= 20);
    for case in cases {
        let client = if case["client"].is_null() { WEBRTC_CLIENT_PROTOCOL } else { range(&case["client"]) };
        let reads = std::sync::atomic::AtomicUsize::new(0);
        let (first, second) = (case["first"].clone(), case["second"].clone());
        let result = read_host_compatibility(
            || {
                let n = reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let value = if n == 0 { first.clone() } else { second.clone() };
                async move { Ok::<Value, codebot_team::error::ProtocolError>(value) }
            },
            client,
        )
        .await;
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst) as u64, case["reads"].as_u64().unwrap(), "{case}");
        let actual = result
            .map(|(support, negotiated)| {
                json!({
                    "support": support.to_value(),
                    "negotiated": {"protocol": negotiated.protocol, "update": negotiated.update.map(UpdateDirection::as_str)},
                })
            })
            .map_err(|e| e.to_string());
        let recorded = &case["result"];
        let recorded = match recorded.get("ok") {
            Some(ok) => json!({"ok": ok}),
            None => recorded.clone(),
        };
        expect_result(&case.to_string(), &recorded, actual, true);
    }
}

#[test]
fn request_headers_match() {
    let cases = fixture("request-headers.json");
    let cases = cases.as_array().unwrap();
    assert!(cases.len() > 400);
    for case in cases {
        let headers = case["headers"].as_object().unwrap();
        let lookup = |name: &str| {
            headers.get(&name.to_lowercase()).map(|value| match value {
                Value::Array(items) => HeaderValue::Many(items.iter().map(|v| v.as_str().unwrap().to_string()).collect()),
                other => HeaderValue::One(other.as_str().unwrap().to_string()),
            })
        };
        assert_eq!(request_protocol(lookup), case["protocol"].as_i64().unwrap(), "{:?}", headers.get("codebot-protocol-version"));
        assert_eq!(request_capabilities(lookup), strings(&case["capabilities"]), "{:?}", headers.get("codebot-protocol-version"));
        let lists = request_capability_lists_v10(lookup);
        match lists {
            Some(l) => assert_eq!(json!({"capabilities": l.capabilities, "absent": l.absent}), case["listsV10"]),
            None => assert!(case["listsV10"].is_null()),
        }
    }
}

#[test]
fn route_shape_checks_match() {
    use codebot_team::routes::*;
    for case in fixture("routes.json").as_array().unwrap() {
        let (method, path) = (case["method"].as_str().unwrap(), case["path"].as_str().unwrap());
        let results = &case["results"];
        let actual = json!({
            "isConversationUnreadRoute": is_conversation_unread_route(method, path),
            "isQueueSnapshotRoute": is_queue_snapshot_route(method, path),
            "isConversationRoute": is_conversation_route(method, path),
            "isAgentProfileRoute": is_agent_profile_route(method, path),
            "isAgentAnalyticsRoute": is_agent_analytics_route(method, path),
            "isHostAnalyticsRoute": is_host_analytics_route(method, path),
            "isAgentCreateRoute": is_agent_create_route(method, path),
            "isAgentMessageRoute": is_agent_message_route(method, path),
        });
        assert_eq!(&actual, results, "{method} {path}");
    }
}

// ------------------------------------------------------------------- framing

fn decode_family(family: &str, input: FrameInput<'_>) -> Result<Value, String> {
    match family {
        "rpc" => decode_rpc_frame(input).map(|f| f.to_value()),
        "auth" => decode_auth_frame(input).map(|f| f.to_value()),
        "event" => decode_event_frame(input).map(|f| f.to_value()),
        "file" => decode_file_control_frame(input).map(|f| f.to_value()),
        other => panic!("{other}"),
    }
    .map_err(|e| e.to_string())
}

fn big_value(spec: &Value) -> Value {
    let payload = if let Some(n) = spec.get("array") {
        Value::Array(vec![json!(0); n.as_u64().unwrap() as usize])
    } else if let Some(n) = spec.get("object") {
        Value::Object((0..n.as_u64().unwrap()).map(|i| (format!("k{i}"), json!(0))).collect())
    } else {
        Value::String(spec["string"].as_str().unwrap().repeat(spec["n"].as_u64().unwrap() as usize))
    };
    json!({"version": 2, "type": "request", "requestId": "req-1", "operation": "a", "payload": payload})
}

#[test]
fn frame_decoders_match_every_family() {
    let data = fixture("framing-decode.json");
    let cases = data["cases"].as_array().unwrap();
    assert!(cases.len() > 300);
    for case in cases {
        let family = case["family"].as_str().unwrap();
        let input = &case["input"];
        let actual = if case["mode"] == "text" {
            decode_family(family, FrameInput::Text(input.as_str().unwrap()))
        } else {
            decode_family(family, FrameInput::Value(input))
        };
        // A JSON parser message is not ours: only the "Invalid Team protocol" texts must be equal.
        expect_result(&format!("{family} {input}"), &case["result"], actual, true);
    }
    for case in data["big"].as_array().unwrap() {
        let value = big_value(&case["spec"]);
        let actual = if case["mode"] == "text" {
            decode_family("rpc", FrameInput::Text(&serde_json::to_string(&value).unwrap())).map(|_| json!(true))
        } else {
            decode_family("rpc", FrameInput::Value(&value)).map(|_| json!(true))
        };
        expect_result(&case["spec"].to_string(), &case["result"], actual, true);
    }
}

#[test]
fn frame_encoders_are_byte_identical() {
    let data = fixture("framing-encode.json");
    let cases = data["cases"].as_array().unwrap();
    assert!(cases.len() > 100);
    let mut identical = 0;
    for case in cases {
        let actual = encode_frame_value(&case["input"]).map(Value::from).map_err(|e| e.to_string());
        if case["result"].get("ok").is_some() {
            identical += 1;
        }
        expect_result(&case["input"].to_string(), &case["result"], actual, true);
    }
    assert!(identical > 20, "{identical}");
    for case in data["big"].as_array().unwrap() {
        let actual = encode_frame_value(&big_value(&case["spec"])).map(|_| json!(true)).map_err(|e| e.to_string());
        expect_result(&case["spec"].to_string(), &case["result"], actual, true);
    }
}

#[test]
fn typed_frames_round_trip() {
    let rpc = decode_rpc_frame(r#"{"version":2,"type":"request","requestId":"r1","operation":"a.b","payload":{"x":1}}"#).unwrap();
    assert!(matches!(rpc, RpcFrame::Request { .. }));
    let text = encode_frame(&Frame::Rpc(rpc.clone())).unwrap();
    assert_eq!(text, r#"{"version":2,"type":"request","requestId":"r1","operation":"a.b","payload":{"x":1}}"#);
    assert_eq!(decode_rpc_frame(text.as_str()).unwrap(), rpc);
    assert_eq!(decode_json(&json!({"a": [1, 2]})).unwrap(), json!({"a": [1, 2]}));
}

#[test]
fn json_values_match() {
    for case in fixture("framing-json.json").as_array().unwrap() {
        let actual = decode_json(&case["input"]).map_err(|e| e.to_string());
        expect_result(&case["input"].to_string().chars().take(60).collect::<String>(), &case["result"], actual, true);
    }
}

fn from_hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap()).collect()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn binary_chunks_and_transcripts_match() {
    use sha2::{Digest, Sha256};
    let data = fixture("framing-binary.json");
    for case in data["transcripts"].as_array().unwrap() {
        let input = &case["input"];
        let get = |k: &str| input[k].as_str().unwrap_or_default().to_string();
        let (host_id, session_id, ticket) = (get("hostId"), get("sessionId"), get("ticket"));
        let (key, nonce, host_fp, client_fp) = (get("clientPublicKey"), get("clientNonce"), get("hostFingerprint"), get("clientFingerprint"));
        let host_nonce = input.get("hostNonce").and_then(Value::as_str);
        let text = authentication_transcript(&AuthTranscript {
            host_id: &host_id,
            session_id: &session_id,
            ticket: &ticket,
            client_public_key: &key,
            client_nonce: &nonce,
            host_nonce,
            client_fingerprint: &client_fp,
            host_fingerprint: &host_fp,
        });
        assert_eq!(text, case["output"].as_str().unwrap());
    }
    for case in data["chunkEncode"].as_array().unwrap() {
        let chunk = &case["chunk"];
        let bytes: Vec<u8> = if let Some(items) = chunk["bytes"].as_array() {
            items.iter().map(|v| v.as_u64().unwrap() as u8).collect()
        } else if let Some(n) = chunk["bytes"].get("seq") {
            (0..n.as_u64().unwrap()).map(|i| (i % 251) as u8).collect()
        } else {
            vec![chunk["bytes"]["fill"].as_u64().unwrap() as u8; chunk["bytes"]["n"].as_u64().unwrap() as usize]
        };
        let limit = case["limit"].as_u64().map(|n| n as usize);
        let offset = &chunk["offset"];
        let recorded = &case["result"];
        // A negative or fractional offset cannot be a `u64`: the type refuses it, TypeScript throws.
        let Some(offset) = offset.as_u64() else {
            assert!(recorded.get("err").is_some(), "{case}");
            continue;
        };
        let actual = encode_file_chunk(
            &FileChunk { transfer_id: chunk["transferId"].as_str().unwrap().to_string(), offset, bytes },
            limit,
        )
        .map(|out| {
            if out.len() > 1000 {
                json!({"len": out.len(), "sha": to_hex(&Sha256::digest(&out))})
            } else {
                json!(to_hex(&out))
            }
        })
        .map_err(|e| e.to_string());
        expect_result(&case.to_string().chars().take(120).collect::<String>(), recorded, actual, true);
    }
    for case in data["chunkDecode"].as_array().unwrap() {
        let text = case["hex"].as_str().unwrap();
        let raw = match text {
            "gen:max-ok" => format!("020174{}{}", "0000000000000000", "ab".repeat(65536 - 11)),
            "gen:max-plus-one" => format!("020174{}{}", "0000000000000000", "ab".repeat(65536 - 10)),
            t if t.starts_with("len:") => "0201740000000000000000".to_string() + &"ff".repeat(70000),
            t => t.to_string(),
        };
        let actual = decode_file_chunk(&from_hex(&raw))
            .map(|c| {
                let bytes = if c.bytes.len() > 100 { json!({"len": c.bytes.len()}) } else { json!(to_hex(&c.bytes)) };
                json!({"transferId": c.transfer_id, "offset": c.offset, "bytes": bytes})
            })
            .map_err(|e| e.to_string());
        expect_result(text.chars().take(60).collect::<String>().as_str(), &case["result"], actual, true);
    }
}

#[test]
fn dispatch_answers_the_probe_methods() {
    use codebot_team::dispatch::call;
    let out = call("team:protocol.negotiate", &json!({"local": {"minimum": 3, "maximum": 9}, "remote": {"minimum": 1, "maximum": 10}})).unwrap();
    assert_eq!(out, json!({"protocol": 9, "update": null}));
    let out = call("team:frame.decode", &json!({"family": "event", "text": "{\"version\":2,\"type\":\"event-ack\",\"throughSequence\":3}"})).unwrap();
    assert_eq!(out["throughSequence"], 3);
    let encoded = call("team:chunk.encode", &json!({"transferId": "t", "offset": 5, "bytesBase64": "AQI="})).unwrap();
    let decoded = call("team:chunk.decode", &json!({"frameBase64": encoded})).unwrap();
    assert_eq!(decoded, json!({"transferId": "t", "offset": 5, "bytesBase64": "AQI="}));
    assert_eq!(call("team:nope", &json!({})).unwrap_err().code, -32601);
}
