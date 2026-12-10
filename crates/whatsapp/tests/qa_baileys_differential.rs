//! QA-MSG: differential tests against the REAL TypeScript. `tests/qa_fixtures/qa-vectors.json` is recorded by
//! `tests/qa_fixtures/record-qa-vectors.ts` (bun) from the vendored Baileys fork and the CodeBot WhatsApp app layer,
//! with seeded random inputs: about 1500 random binary nodes (tokens, nibble and hex strings around the 127 limit,
//! every JID form, unicode, 255/256 byte lengths, 256-child lists), 1500 damaged frames, compressed frames, JIDs,
//! padding, participant hashes, media keys and media encryption, message protos, 4000 Markdown renders, long-answer
//! chunks, number helpers and Node's lenient base64.
//!
//! Every test collects all mismatches and fails with a count and the first examples, so one run shows the size of
//! a difference.
use codebot_whatsapp::app::number::{
    decode_base64_lenient, masked_number, user_part, whatsapp_direct_chat, whatsapp_mention,
};
use codebot_whatsapp::app::render::{whatsapp_chunks, whatsapp_text};
use codebot_whatsapp::app::senders::whatsapp_number_forms;
use codebot_whatsapp::binary::jid::{jid_decode, jid_encode, jid_normalized_user};
use codebot_whatsapp::binary::{Content, Node, decode_node, encode_node};
use codebot_whatsapp::compose;
use codebot_whatsapp::media::{MediaType, decrypt_media, encrypt_media_with_key, media_keys};
use codebot_whatsapp::message::{MessageKey, participant_hash, unpad_random_max16};
use prost::Message;
use serde_json::{Value, json};
use std::sync::LazyLock;

static V: LazyLock<Value> = LazyLock::new(|| {
    let path = format!(
        "{}/tests/qa_fixtures/qa-vectors.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json")
});

fn list(key: &str) -> &'static Vec<Value> {
    V[key].as_array().unwrap_or_else(|| panic!("{key} is a list"))
}

fn hx(value: &Value) -> Vec<u8> {
    hex::decode(value.as_str().expect("hex")).expect("hex")
}

fn node_from_json(value: &Value) -> Node {
    let mut node = Node::new(value["tag"].as_str().unwrap());
    for pair in value["attrs"].as_array().unwrap() {
        node.attrs.insert(
            pair[0].as_str().unwrap().to_string(),
            pair[1].as_str().unwrap().to_string(),
        );
    }
    let content = &value["content"];
    node.content = if content.is_null() {
        Content::None
    } else if let Some(text) = content.get("text") {
        Content::Text(text.as_str().unwrap().to_string())
    } else if let Some(bytes) = content.get("bytes") {
        Content::Bytes(hx(bytes))
    } else {
        Content::Nodes(
            content["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .map(node_from_json)
                .collect(),
        )
    };
    node
}

/// Fails with the number of mismatches and the first ones.
fn report(what: &str, total: usize, mismatches: &[String]) {
    assert!(total > 0, "{what}: no vectors");
    if !mismatches.is_empty() {
        panic!(
            "{what}: {} of {total} differ from the TypeScript. First ones:\n{}",
            mismatches.len(),
            mismatches
                .iter()
                .take(8)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

fn short(text: &str) -> String {
    let mut s: String = text.chars().take(160).collect();
    if s.len() < text.len() {
        s.push('…');
    }
    s
}

#[test]
fn random_nodes_encode_byte_for_byte_like_baileys() {
    let mut bad = Vec::new();
    for (i, case) in list("codec").iter().enumerate() {
        let node = node_from_json(&case["node"]);
        let ours = encode_node(&node);
        match (&ours, case["encoded"].as_str()) {
            (Ok(bytes), Some(expected)) if hex::encode(bytes) == expected => {}
            (Err(_), None) => {}
            (ours, _) => bad.push(format!(
                "#{i} node {} -> ours {:?} / ts {} {}",
                short(&serde_json::to_string(&case["node"]).unwrap()),
                ours.as_ref().map(|b| short(&hex::encode(b))),
                short(case["encoded"].as_str().unwrap_or("-")),
                case["encodeError"].as_str().unwrap_or("")
            )),
        }
    }
    report("encode", list("codec").len(), &bad);
}

#[test]
fn baileys_frames_decode_to_the_same_nodes() {
    let mut bad = Vec::new();
    let mut total = 0;
    for (i, case) in list("codec").iter().enumerate() {
        let Some(encoded) = case["encoded"].as_str() else {
            continue;
        };
        total += 1;
        let ours = decode_node(&hex::decode(encoded).unwrap());
        check_decoded(&format!("codec #{i}"), ours, &case["decoded"], &mut bad);
    }
    for (i, case) in list("compressed").iter().enumerate() {
        total += 1;
        let ours = decode_node(&hx(&case["frame"]));
        check_decoded(&format!("compressed #{i}"), ours, case, &mut bad);
    }
    report("decode", total, &bad);
}

fn check_decoded(
    label: &str,
    ours: Result<Node, codebot_whatsapp::binary::BinaryError>,
    expected: &Value,
    bad: &mut Vec<String>,
) {
    match (ours, expected.get("node"), expected.get("error")) {
        (Ok(node), Some(want), _) if node == node_from_json(want) => {}
        (Err(_), None, Some(_)) => {}
        (ours, _, _) => bad.push(format!(
            "{label}: ours {} / ts {}",
            short(&format!("{ours:?}")),
            short(&expected.to_string())
        )),
    }
}

#[test]
fn damaged_frames_fail_or_decode_like_baileys() {
    let mut bad = Vec::new();
    for (i, case) in list("damaged").iter().enumerate() {
        let frame = hx(&case["frame"]);
        let ours = decode_node(&frame);
        check_decoded(
            &format!("damaged #{i} {}", short(&hex::encode(&frame))),
            ours,
            case,
            &mut bad,
        );
    }
    report("damaged frames", list("damaged").len(), &bad);
}

/// The device of a TS `jidDecode`; `Err` for a number Rust's `u32` cannot hold (a negative or fractional one).
fn ts_device(value: &Value) -> Result<Option<Option<u32>>, String> {
    match value {
        Value::Null => Ok(None),
        Value::String(nan) if nan == "NaN" => Ok(Some(None)),
        other => other
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(|n| Some(Some(n)))
            .ok_or_else(|| other.to_string()),
    }
}

#[test]
fn jids_decode_normalize_and_encode_like_baileys() {
    let mut bad = Vec::new();
    let mut outside_u32 = 0;
    for case in list("jids") {
        let input = case["input"].as_str().unwrap();
        // The port keeps the device and the domain type as u32. JIDs whose TS number does not fit (`1:-1@...`,
        // `1:4294967297@...`, `1_4294967296@...`) cannot be modelled; the server never sends them. Counted, not compared.
        let fits = |v: &Value| v.is_null() || v.is_string() || v.as_u64().is_some_and(|n| n <= u32::MAX as u64);
        if !case["decoded"].is_null() && !(fits(&case["decoded"]["device"]) && fits(&case["decoded"]["domainType"])) {
            outside_u32 += 1;
            continue;
        }
        let ours = jid_decode(input);
        let want = &case["decoded"];
        let same = match (&ours, want.is_null()) {
            (None, true) => true,
            (Some(d), false) => {
                let domain = match &want["domainType"] {
                    Value::String(nan) if nan == "NaN" => None,
                    other => other.as_u64().map(|n| n as u32),
                };
                d.user == want["user"]
                    && d.server == want["server"]
                    && d.domain_type == domain
                    && ts_device(&want["device"]).is_ok_and(|device| d.device == device)
            }
            _ => false,
        };
        if !same {
            bad.push(format!("jidDecode({input:?}): ours {ours:?} / ts {want}"));
        }
        if jid_normalized_user(input) != case["normalized"] {
            bad.push(format!(
                "jidNormalizedUser({input:?}): ours {:?} / ts {}",
                jid_normalized_user(input),
                case["normalized"]
            ));
        }
        let encoded = encode_node(&Node::new("x").attr("j", input)).map(hex::encode);
        match (&encoded, &case["encodedNode"]) {
            (Ok(ours), Value::String(ts)) if ours == ts => {}
            (Err(_), Value::Object(_)) => {}
            (ours, ts) => bad.push(format!(
                "encode attr j={input:?}: ours {ours:?} / ts {ts}"
            )),
        }
    }
    for case in list("encodes") {
        let device = case["device"].as_u64().map(|n| n as u32);
        let agent = case["agent"].as_u64().map(|n| n as u32);
        let ours = jid_encode(
            case["user"].as_str().unwrap(),
            case["server"].as_str().unwrap(),
            device,
            agent,
        );
        if ours != case["out"] {
            bad.push(format!("jidEncode {case}: ours {ours}"));
        }
    }
    assert!(outside_u32 <= 5, "{outside_u32} JIDs outside u32");
    report("jids", list("jids").len(), &bad);
}

#[test]
fn unpad_and_participant_hash_match_baileys() {
    let mut bad = Vec::new();
    for case in list("unpad") {
        let input = hx(&case["input"]);
        match (unpad_random_max16(&input), case.get("out")) {
            (Ok(ours), Some(want)) if hex::encode(ours) == want.as_str().unwrap() => {}
            (Err(_), None) => {}
            (ours, _) => bad.push(format!("unpad {}: ours {ours:?} / ts {case}", case["input"])),
        }
    }
    for case in list("participantHashes") {
        let participants: Vec<String> = case["participants"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap().to_string())
            .collect();
        let ours = participant_hash(&participants);
        if ours != case["hash"] {
            bad.push(format!("participant hash {participants:?}: ours {ours} / ts {}", case["hash"]));
        }
    }
    report("unpad and participant hash", list("unpad").len(), &bad);
}

fn kind(name: &str) -> MediaType {
    match name {
        "image" => MediaType::Image,
        "video" => MediaType::Video,
        "audio" => MediaType::Audio,
        "document" => MediaType::Document,
        "sticker" => MediaType::Sticker,
        other => panic!("kind {other}"),
    }
}

#[test]
fn media_keys_and_encrypted_files_match_baileys() {
    for case in list("mediaKeys") {
        let keys = media_keys(&hx(&case["mediaKey"]), kind(case["kind"].as_str().unwrap())).unwrap();
        assert_eq!(hex::encode(keys.iv), case["iv"], "{case}");
        assert_eq!(hex::encode(keys.cipher_key), case["cipherKey"], "{case}");
        assert_eq!(hex::encode(keys.mac_key), case["macKey"], "{case}");
    }
    for case in list("media") {
        let media_kind = kind(case["kind"].as_str().unwrap());
        let media_key: [u8; 32] = hx(&case["mediaKey"]).try_into().unwrap();
        let plain = hx(&case["plain"]);
        // Rust encrypts to the same bytes as Baileys' encryptedStream with the same key
        let ours = encrypt_media_with_key(&plain, media_kind, media_key).unwrap();
        assert_eq!(hex::encode(&ours.data), case["enc"], "enc {}", case["kind"]);
        assert_eq!(hex::encode(ours.file_sha256), case["fileSha256"]);
        assert_eq!(hex::encode(ours.file_enc_sha256), case["fileEncSha256"]);
        assert_eq!(ours.file_length, case["fileLength"].as_u64().unwrap());
        // and decrypts what Baileys wrote
        let keys = media_keys(&media_key, media_kind).unwrap();
        assert_eq!(decrypt_media(&hx(&case["enc"]), &keys).unwrap(), plain);
        // a flipped byte of the file is refused by the MAC check
        let mut broken = hx(&case["enc"]);
        broken[0] ^= 1;
        assert!(decrypt_media(&broken, &keys).is_err(), "damaged {}", case["kind"]);
    }
}

#[test]
fn composed_messages_encode_like_protobufjs() {
    for case in list("protoMessages") {
        let mentions: Vec<String> = case["mentions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m.as_str().unwrap().to_string())
            .collect();
        let ours = compose::text(case["text"].as_str().unwrap(), &mentions).encode_to_vec();
        assert_eq!(hex::encode(ours), case["encoded"], "text {case}");
    }
    let key = MessageKey {
        remote_jid: "15550001111@s.whatsapp.net".into(),
        remote_jid_alt: None,
        from_me: true,
        id: "3EB0ABCDEF0123456789".into(),
        participant: None,
        participant_alt: None,
        addressing_mode: None,
    };
    assert_eq!(
        hex::encode(compose::edit(&key, "new text", 1_700_000_000_123).encode_to_vec()),
        V["protoEdit"]
    );
    assert_eq!(hex::encode(compose::delete(&key).encode_to_vec()), V["protoDelete"]);
    assert_eq!(
        hex::encode(compose::react(&key, "\u{1F44D}", 1_700_000_000_456).encode_to_vec()),
        V["protoReact"]
    );
}

#[test]
fn markdown_renders_like_whatsapp_render_ts() {
    let mut bad = Vec::new();
    for case in list("renders") {
        let input = case["input"].as_str().unwrap();
        let ours = whatsapp_text(input);
        if ours != case["out"] {
            bad.push(format!(
                "whatsAppText({:?})\n   ours {:?}\n   ts   {}",
                input, ours, case["out"]
            ));
        }
    }
    report("whatsAppText", list("renders").len(), &bad);
}

#[test]
fn long_answers_chunk_like_whatsapp_render_ts() {
    let mut bad = Vec::new();
    for (i, case) in list("chunks").iter().enumerate() {
        let ours = whatsapp_chunks(case["input"].as_str().unwrap());
        if json!(ours) != case["out"] {
            bad.push(format!(
                "chunks #{i}: ours {} parts / ts {} parts",
                ours.len(),
                case["out"].as_array().unwrap().len()
            ));
        }
        for part in &ours {
            assert!(
                part.encode_utf16().count() <= 4_000 + 64,
                "a part is far over the WhatsApp text limit"
            );
        }
    }
    report("whatsAppChunks", list("chunks").len(), &bad);
}

#[test]
fn number_helpers_match_whatsapp_number_ts() {
    let mut bad = Vec::new();
    for case in list("numbers") {
        let input = case["input"].as_str().unwrap();
        let direct = whatsapp_direct_chat(input)
            .map(|d| json!({"userId": d.user_id, "threadKey": d.thread_key}))
            .unwrap_or(Value::Null);
        let ours = json!({
            "masked": masked_number(input),
            "userPart": user_part(input),
            "directChat": direct,
            "mention": whatsapp_mention(input),
            "forms": whatsapp_number_forms(input),
        });
        let want = json!({
            "masked": case["masked"], "userPart": case["userPart"], "directChat": case["directChat"],
            "mention": case["mention"], "forms": case["forms"],
        });
        if ours != want {
            bad.push(format!("{input:?}: ours {ours} / ts {want}"));
        }
    }
    report("number helpers", list("numbers").len(), &bad);
}

#[test]
fn base64_is_as_lenient_as_node() {
    let mut bad = Vec::new();
    for case in list("base64") {
        let input = case["input"].as_str().unwrap();
        let ours = hex::encode(decode_base64_lenient(input));
        if ours != case["out"] {
            bad.push(format!("Buffer.from({input:?}, 'base64'): ours {ours} / node {}", case["out"]));
        }
    }
    report("base64", list("base64").len(), &bad);
}

#[test]
fn close_decisions_and_backoff_match_whatsapp_session_ts() {
    use codebot_whatsapp::session::{CloseDecision, backoff_delay, close_decision};
    let mut bad = Vec::new();
    for case in list("closeDecisions") {
        let code = case["code"].as_u64().map(|c| c as u16);
        let ours = close_decision(
            code,
            case["pairing"].as_bool().unwrap(),
            case["restartedOnce"].as_bool().unwrap(),
            case["codeShown"].as_bool().unwrap(),
        );
        let name = match ours {
            CloseDecision::Fatal => "fatal",
            CloseDecision::Replaced => "replaced",
            CloseDecision::Restart => "restart",
            CloseDecision::Timeout => "timeout",
            CloseDecision::Unreachable => "unreachable",
            CloseDecision::Retry => "retry",
        };
        if name != case["out"] {
            bad.push(format!("{case}: ours {name}"));
        }
    }
    for case in list("backoffs") {
        let ours = backoff_delay(
            case["attempt"].as_u64().unwrap() as u32,
            case["random"].as_f64().unwrap(),
        )
        .as_millis() as u64;
        if ours != case["out"].as_u64().unwrap() {
            bad.push(format!("{case}: ours {ours}"));
        }
    }
    report("session decisions", list("closeDecisions").len(), &bad);
}
