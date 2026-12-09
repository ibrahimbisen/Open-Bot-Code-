//! Replays `tests/fixtures/protocol.json`, recorded from the TypeScript (Baileys fork) by
//! `tools/record-protocol.ts`: the binary codec, the noise state, the client payloads, pairing, creds JSON.
use codebot_whatsapp::binary::{Content, Node, decode_node, encode_node};
use codebot_whatsapp::creds::Creds;
use codebot_whatsapp::crypto::{KeyPair, SignedKeyPair, derive_pairing_code_key, public_key_of, verify};
use codebot_whatsapp::noise::{FrameEncoder, NOISE_WA_HEADER, NoiseHandshake, WA_CERT_PUBLIC_KEY};
use codebot_whatsapp::pairing::{PairingError, bytes_to_crockford, configure_successful_pairing, qr_data};
use codebot_whatsapp::payload::{Browser, PayloadConfig, login_payload, registration_payload};
use codebot_whatsapp::proto;
use prost::Message;
use serde_json::Value;

fn fixture() -> Value {
    let path = format!("{}/tests/fixtures/protocol.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json")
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
        Content::Nodes(content["nodes"].as_array().unwrap().iter().map(node_from_json).collect())
    };
    node
}

fn key(private_hex: &str) -> KeyPair {
    let private: [u8; 32] = hex::decode(private_hex).unwrap().try_into().unwrap();
    KeyPair {
        public: public_key_of(&private).unwrap(),
        private,
    }
}

#[test]
fn binary_codec_matches_typescript() {
    let v = fixture();
    let codec = v["codec"].as_array().unwrap();
    let decoded = v["decoded"].as_array().unwrap();
    for (item, expected) in codec.iter().zip(decoded) {
        let node = node_from_json(&item["node"]);
        let encoded = encode_node(&node).unwrap();
        assert_eq!(hex::encode(&encoded), item["encoded"], "encode {}", node.tag);
        match expected.get("error") {
            Some(error) => {
                let result = decode_node(&encoded);
                assert_eq!(result.unwrap_err().to_string(), error.as_str().unwrap());
            }
            None => assert_eq!(decode_node(&encoded).unwrap(), node_from_json(expected), "decode {}", node.tag),
        }
    }
    let compressed = &v["compressed"];
    assert_eq!(decode_node(&hx(&compressed["frame"])).unwrap(), node_from_json(&compressed["decoded"]));
}

#[test]
fn noise_state_matches_typescript() {
    let v = &fixture()["noise"];
    let ephemeral = key(v["ephemeralPrivate"].as_str().unwrap());
    let mut noise = NoiseHandshake::new(ephemeral, &NOISE_WA_HEADER, WA_CERT_PUBLIC_KEY);
    for step in v["steps"].as_array().unwrap() {
        let data = hx(&step["data"]);
        match step["op"].as_str().unwrap() {
            "authenticate" => noise.authenticate(&data),
            "mix" => noise.mix_into_key(&data),
            "encrypt" => {
                let out = noise.encrypt(&data).unwrap();
                assert_eq!(hex::encode(out), step["out"]);
            }
            other => panic!("unknown op {other}"),
        }
    }
    let (mut writer, _reader) = noise.finish();
    let mut frames = FrameEncoder::new(Some(&hx(&v["routingInfo"])));
    let inputs: [Vec<u8>; 3] = [vec![1, 2, 3], vec![], vec![5; 1000]];
    for (input, expected) in inputs.iter().zip(v["frames"].as_array().unwrap()) {
        let frame = frames.encode(&writer.encrypt(input).unwrap());
        assert_eq!(hex::encode(frame), expected.as_str().unwrap());
    }
}

fn payload_creds(v: &Value, registration_id: u32) -> Creds {
    let mut creds = Creds::new();
    creds.signed_identity_key = key(v["identityPrivate"].as_str().unwrap());
    creds.signed_pre_key = SignedKeyPair {
        key_pair: key(v["signedPrePrivate"].as_str().unwrap()),
        signature: vec![9; 64],
        key_id: 1,
    };
    creds.registration_id = registration_id;
    creds
}

#[test]
fn client_payloads_match_typescript() {
    let v = &fixture()["payloads"];
    let config = PayloadConfig {
        version: [2, 3000, 1023223821],
        browser: Browser::mac_os("CodeBot"),
        sync_full_history: false,
        country_code: "US".into(),
        push_name: None,
    };
    let login = login_payload("15550001111:7@s.whatsapp.net", &config);
    assert_eq!(hex::encode(login.encode_to_vec()), v["login"]);
    let registration = registration_payload(&payload_creds(v, 0x1234), &config);
    assert_eq!(hex::encode(registration.encode_to_vec()), v["registration"]);
    let chrome = PayloadConfig {
        browser: Browser::mac_os("Chrome"),
        ..config
    };
    let registration = registration_payload(&payload_creds(v, 77), &chrome);
    assert_eq!(hex::encode(registration.encode_to_vec()), v["registrationChrome"]);
}

#[test]
fn pairing_texts_match_typescript() {
    let v = &fixture()["pairing"];
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD;
    let qr = qr_data(
        "2@abc,def",
        &b64.decode("bm9pc2U=").unwrap(),
        &b64.decode("aWRlbnRpdHk=").unwrap(),
        "YWR2",
        &Browser::mac_os("CodeBot"),
    );
    assert_eq!(qr, v["qr"]);
    let qr = qr_data(
        "2@abc",
        &b64.decode("bm9pc2U=").unwrap(),
        &b64.decode("aWRlbnRpdHk=").unwrap(),
        "YWR2",
        &Browser::mac_os("Chrome"),
    );
    assert_eq!(qr, v["qrChrome"]);
    assert_eq!(bytes_to_crockford(&hex::decode("0123456789").unwrap()), v["crockford"]);
    assert_eq!(
        hex::encode(derive_pairing_code_key("ABCD1234", &[0x55; 32])),
        v["pairingKey"]
    );
}

#[test]
fn pair_success_matches_typescript() {
    let v = &fixture()["pairSuccess"];
    let mut creds = Creds::new();
    creds.signed_identity_key = key(v["identityPrivate"].as_str().unwrap());
    creds.adv_secret_key = v["advSecretKey"].as_str().unwrap().to_string();
    let stanza = decode_node(&hx(&v["stanza"])).unwrap();
    let (reply, update) = configure_successful_pairing(&stanza, &creds).unwrap();
    assert_eq!(update.me.id, v["me"]["id"]);
    assert_eq!(update.me.lid.as_deref(), v["me"]["lid"].as_str());
    assert_eq!(update.me.name.as_deref(), v["me"]["name"].as_str());
    assert_eq!(update.platform.as_deref(), v["platform"].as_str());
    assert_eq!(update.signal_identity.name, v["signalIdentity"]["identifier"]["name"]);
    let sign_node = &reply.all_children()[0].all_children()[0];
    assert_eq!(sign_node.get_attr("key-index"), v["keyIndex"].as_str());
    assert_eq!(reply.get_attr("id"), Some("pair-1"));
    let ours = proto::AdvSignedDeviceIdentity::decode(sign_node.content_bytes().unwrap()).unwrap();
    let theirs = proto::AdvSignedDeviceIdentity::decode(hx(&v["replyIdentity"]).as_slice()).unwrap();
    assert_eq!(ours.details, theirs.details);
    assert_eq!(ours.account_signature, theirs.account_signature);
    assert_eq!(ours.account_signature_key, None);
    assert_eq!(theirs.account_signature_key, None);
    // The device signature has random nonce data: check it verifies instead of comparing bytes.
    let account_key = update.account.account_signature_key.clone().unwrap();
    let mut device_msg = vec![6u8, 1];
    device_msg.extend(ours.details.clone().unwrap());
    device_msg.extend(creds.signed_identity_key.public);
    device_msg.extend(&account_key);
    assert!(verify(&creds.signed_identity_key.public, &device_msg, ours.device_signature.as_ref().unwrap()));
    assert!(verify(&creds.signed_identity_key.public, &device_msg, theirs.device_signature.as_ref().unwrap()));

    let bad = decode_node(&hx(&v["badHmacStanza"])).unwrap();
    assert_eq!(configure_successful_pairing(&bad, &creds).unwrap_err(), PairingError::Hmac);
}

#[test]
fn creds_json_round_trips_typescript_form() {
    let text = fixture()["credsJson"].as_str().unwrap().to_string();
    let value: Value = serde_json::from_str(&text).unwrap();
    let creds = Creds::from_json(&value).expect("TypeScript creds parse");
    assert_eq!(creds.me.as_ref().unwrap().id, "15550001111:7@s.whatsapp.net");
    assert!(creds.account.as_ref().unwrap().details.is_some());
    assert_eq!(creds.to_json(), value);
}
