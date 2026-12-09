//! The known-answer vectors of `packages/whatsapp/test-vectors` (copied to `tests/fixtures`), checked the way
//! `scripts/whatsapp-signal-e2e.ts` checks the TypeScript module.
use codebot_whatsapp::crypto::{KeyPair, public_key_of, shared_key, sign, verify, with_key_type};
use codebot_whatsapp::signal::SignalError;
use codebot_whatsapp::signal::group_cipher::{
    OwnSenderKeyInput, create_distribution_message, create_own_sender_key, decrypt_group_message,
    encrypt_group_message, process_distribution_message,
};
use codebot_whatsapp::signal::kdf::{chain_step, sender_message_keys};
use codebot_whatsapp::signal::messages::{PreKeySignalMessage, decode_pre_key_signal_message};
use codebot_whatsapp::signal::session_builder::{
    PreKeyBundle, PreKeyPublic, SignedPreKeyPublic, initiate_session, respond_session,
};
use codebot_whatsapp::signal::session_cipher::{
    LocalParty, decrypt_pre_key_signal_message, decrypt_signal_message, encrypt_message,
};
use codebot_whatsapp::signal::session_record::{SessionRecord, SessionState};
use serde_json::Value;
use std::cell::Cell;
use std::rc::Rc;

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json")
}

fn hx(value: &Value) -> Vec<u8> {
    hex::decode(value.as_str().expect("hex string")).expect("hex")
}

fn key_pair(private_hex: &Value) -> KeyPair {
    let private: [u8; 32] = hx(private_hex).try_into().expect("32 bytes");
    KeyPair {
        public: public_key_of(&private).unwrap(),
        private,
    }
}

/// A queue of fixed key pairs; counts how many were drawn.
fn key_queue(keys: Vec<Value>) -> (impl FnMut() -> KeyPair, Rc<Cell<usize>>) {
    let used = Rc::new(Cell::new(0));
    let counter = Rc::clone(&used);
    let source = move || {
        let index = counter.get();
        let key = keys.get(index).expect("key queue is empty");
        counter.set(index + 1);
        key_pair(key)
    };
    (source, used)
}

#[test]
fn x25519_vectors() {
    let v = fixture("x25519.json");
    for sample in v["samples"].as_array().unwrap() {
        let a = hx(&sample["privateA"]);
        let b = hx(&sample["privateB"]);
        assert_eq!(hex::encode(public_key_of(&a).unwrap()), sample["publicA"]);
        assert_eq!(hex::encode(public_key_of(&b).unwrap()), sample["publicB"]);
        assert_eq!(
            hex::encode(shared_key(&a, &hx(&sample["publicB"])).unwrap()),
            sample["shared"]
        );
        assert_eq!(
            hex::encode(shared_key(&b, &with_key_type(&hx(&sample["publicA"])).unwrap()).unwrap()),
            sample["shared"]
        );
    }
}

#[test]
fn signature_vectors() {
    let v = fixture("signatures.json");
    for sample in v["valid"].as_array().unwrap() {
        let private = hx(&sample["privateKey"]);
        let public = hx(&sample["publicKey"]);
        let message = hx(&sample["message"]);
        assert_eq!(
            hex::encode(with_key_type(&public_key_of(&private).unwrap()).unwrap()),
            sample["publicKey"]
        );
        assert!(verify(&public, &message, &hx(&sample["signature"])), "{}", sample["description"]);
        let own = sign(&private, &message).unwrap();
        assert!(verify(&public, &message, &own));
        assert_eq!(own[63] & 0x80, 0, "XEdDSA signer leaves the sign bit clear");
    }
    for sample in v["invalid"].as_array().unwrap() {
        assert!(
            !verify(&hx(&sample["publicKey"]), &hx(&sample["message"]), &hx(&sample["signature"])),
            "{}",
            sample["description"]
        );
    }
}

fn bundle(v: &Value) -> PreKeyBundle {
    PreKeyBundle {
        registration_id: v["registrationId"].as_u64().unwrap() as u32,
        identity_key: hx(&v["identityKey"]),
        signed_pre_key: SignedPreKeyPublic {
            key_id: v["signedPreKey"]["id"].as_u64().unwrap() as u32,
            public_key: hx(&v["signedPreKey"]["publicKey"]),
            signature: hx(&v["signedPreKey"]["signature"]),
        },
        pre_key: v.get("preKey").filter(|p| !p.is_null()).map(|p| PreKeyPublic {
            key_id: p["id"].as_u64().unwrap() as u32,
            public_key: hx(&p["publicKey"]),
        }),
    }
}

fn respond(bob: &Value, message: &PreKeySignalMessage) -> Result<SessionState, SignalError> {
    let one_time = bob.get("oneTimePreKey").filter(|p| !p.is_null());
    if message.signed_pre_key_id as u64 != bob["signedPreKey"]["id"].as_u64().unwrap() {
        return Err(SignalError::invalid("Unknown signed prekey ID"));
    }
    if let Some(id) = message.pre_key_id
        && one_time.and_then(|k| k["id"].as_u64()) != Some(id as u64)
    {
        return Err(SignalError::invalid("Unknown prekey ID"));
    }
    let one_time_pair = match (message.pre_key_id, one_time) {
        (Some(_), Some(key)) => Some(key_pair(&key["privateKey"])),
        _ => None,
    };
    respond_session(
        &hx(&bob["identityPrivateKey"]),
        &key_pair(&bob["signedPreKey"]["privateKey"]),
        one_time_pair.as_ref(),
        message,
    )
}

fn run_session_vector(name: &str, v: &Value) {
    let mut alice_keys_list = vec![v["alice"]["baseKey"]["priv"].clone()];
    alice_keys_list.extend(
        v["alice"]["ratchetKeysInOrder"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k["priv"].clone()),
    );
    let (mut alice_source, alice_used) = key_queue(alice_keys_list);
    let (mut bob_source, bob_used) = key_queue(
        v["bob"]["ratchetKeysInOrder"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k["priv"].clone())
            .collect(),
    );
    let mut alice_record = SessionRecord::default();
    let mut bob_record = SessionRecord::default();
    let state = initiate_session(
        &hx(&v["alice"]["identityPrivateKey"]),
        &bundle(&v["bundleSeenByAlice"]),
        &mut alice_source,
    )
    .unwrap();
    alice_record.states.push(state);
    assert_eq!(alice_used.get(), 2, "{name}: the initiator draws the base key and one ratchet key");

    let steps = v["steps"].as_array().unwrap();
    for step in steps {
        let label = format!("{name}/step {}: {}", step["step"], step["label"]);
        let from = step["from"].as_str();
        let to = step["to"].as_str();
        if let Some(from) = from {
            let (record, identity, registration, source): (_, _, _, &mut dyn FnMut() -> KeyPair) = if from == "alice" {
                (&mut alice_record, &v["alice"]["identityPublicKey"], &v["alice"]["registrationId"], &mut alice_source)
            } else {
                (&mut bob_record, &v["bob"]["identityPublicKey"], &v["bob"]["registrationId"], &mut bob_source)
            };
            let local = LocalParty {
                identity_key: hx(identity),
                registration_id: registration.as_u64().unwrap() as u32,
                new_key_pair: source,
            };
            let out = encrypt_message(record, &local, &hx(&step["plaintext"])).unwrap();
            assert_eq!(out.kind.as_str(), step["type"], "{label}");
            assert_eq!(hex::encode(&out.ciphertext), step["ciphertext"], "{label}: byte-exact sender output");
            continue;
        }
        let to = to.expect("from or to");
        let source_step = steps
            .iter()
            .find(|s| s["step"] == step["decryptStep"])
            .expect("decrypt step");
        let ciphertext = hx(&source_step["ciphertext"]);
        let (record, identity, registration, source, used): (_, _, _, &mut dyn FnMut() -> KeyPair, _) = if to == "alice" {
            (&mut alice_record, &v["alice"]["identityPublicKey"], &v["alice"]["registrationId"], &mut alice_source, &alice_used)
        } else {
            (&mut bob_record, &v["bob"]["identityPublicKey"], &v["bob"]["registrationId"], &mut bob_source, &bob_used)
        };
        let before = record.serialize();
        let used_before = used.get();
        let mut local = LocalParty {
            identity_key: hx(identity),
            registration_id: registration.as_u64().unwrap() as u32,
            new_key_pair: source,
        };
        let result = if source_step["type"] == "pkmsg" {
            let message = decode_pre_key_signal_message(&ciphertext).unwrap();
            decrypt_pre_key_signal_message(record, &mut local, &message, || respond(&v["bob"], &message))
                .map(|d| d.plaintext)
        } else {
            decrypt_signal_message(record, &mut local, &ciphertext)
        };
        if step["expectError"].as_bool() == Some(true) {
            assert!(result.is_err(), "{label}: expected an error");
            assert_eq!(record.serialize(), before, "{label}: a failed decrypt changes no state");
            continue;
        }
        assert_eq!(hex::encode(result.unwrap()), step["expectedPlaintext"], "{label}");
        let consumed = step["receiverConsumedKeys"].as_array().map_or(0, Vec::len);
        assert_eq!(used.get() - used_before, consumed, "{label}: ratchet keys drawn");
    }
}

#[test]
fn session_pkmsg_vectors() {
    let v = fixture("session-pkmsg.json");
    for case in v["cases"].as_array().unwrap() {
        run_session_vector(&format!("session-pkmsg/{}", case["name"]), case);
    }
}

#[test]
fn session_out_of_order_vectors() {
    let v = fixture("session-out-of-order.json");
    run_session_vector("session-out-of-order", &v);
}

#[test]
fn session_forward_limit() {
    let v = fixture("session-out-of-order.json");
    let limit = &v["futureLimit"];
    let (mut bob_source, _) = key_queue(
        limit["bob"]["ratchetKeysInOrder"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k["priv"].clone())
            .collect(),
    );
    let mut bob = limit["bob"].clone();
    bob["oneTimePreKey"] = Value::Null;
    let mut local = LocalParty {
        identity_key: hx(&limit["bob"]["identityPublicKey"]),
        registration_id: limit["bob"]["registrationId"].as_u64().unwrap() as u32,
        new_key_pair: &mut bob_source,
    };
    let mut record = SessionRecord::default();
    let first = decode_pre_key_signal_message(&hx(&limit["m0"]["ciphertext"])).unwrap();
    let m0 = decrypt_pre_key_signal_message(&mut record, &mut local, &first, || respond(&bob, &first)).unwrap();
    assert_eq!(hex::encode(m0.plaintext), limit["m0"]["plaintext"]);
    let snapshot = record.serialize();

    let mut accepted = SessionRecord::deserialize(&snapshot).unwrap();
    let message = decode_pre_key_signal_message(&hx(&limit["accept"]["ciphertext"])).unwrap();
    let result = decrypt_pre_key_signal_message(&mut accepted, &mut local, &message, || respond(&bob, &message)).unwrap();
    assert_eq!(hex::encode(result.plaintext), limit["accept"]["plaintext"]);

    let mut rejected = SessionRecord::deserialize(&snapshot).unwrap();
    let message = decode_pre_key_signal_message(&hx(&limit["reject"]["ciphertext"])).unwrap();
    assert!(decrypt_pre_key_signal_message(&mut rejected, &mut local, &message, || respond(&bob, &message)).is_err());
    assert_eq!(rejected.serialize(), snapshot);
}

#[test]
fn sender_key_vectors() {
    let v = fixture("sender-keys.json");
    let own = || {
        create_own_sender_key(Some(OwnSenderKeyInput {
            key_id: v["inputs"]["keyId"].as_u64().unwrap() as u32,
            iteration: v["inputs"]["iteration"].as_u64().unwrap() as u32,
            chain_key: hx(&v["inputs"]["chainKey"]),
            signing_key_pair: key_pair(&v["inputs"]["signingKeyPrivate"]),
        }))
        .unwrap()
    };
    let step = chain_step(&hx(&v["inputs"]["chainKey"]));
    let keys = sender_message_keys(&step.seed);
    assert_eq!(hex::encode(&step.seed), v["derived"]["messageKeySeed"]);
    assert_eq!(hex::encode(&step.next), v["derived"]["nextChainKey"]);
    assert_eq!(hex::encode(&keys.iv), v["derived"]["iv"]);
    assert_eq!(hex::encode(&keys.cipher_key), v["derived"]["cipherKey"]);

    assert_eq!(hex::encode(create_distribution_message(&mut own()).unwrap()), v["skdm"]["bytes"]);

    let mut record = own();
    let message = &v["messages"][0];
    let ciphertext = encrypt_group_message(&mut record, &hx(&message["plaintext"])).unwrap();
    let signed = &ciphertext[..ciphertext.len() - 64];
    assert_eq!(hex::encode(signed), format!("33{}", message["protobuf"].as_str().unwrap()));
    assert!(verify(&hx(&v["inputs"]["signingKeyPublic"]), signed, &ciphertext[ciphertext.len() - 64..]));
    let mut receiver = process_distribution_message(None, &hx(&v["skdm"]["bytes"])).unwrap();
    assert_eq!(hex::encode(decrypt_group_message(&mut receiver, &ciphertext).unwrap()), message["plaintext"]);

    let mut record = own();
    let late_iteration = v["lateSkdm"]["iteration"].as_u64().unwrap();
    for i in 0..late_iteration {
        encrypt_group_message(&mut record, format!("m{i}").as_bytes()).unwrap();
    }
    assert_eq!(hex::encode(create_distribution_message(&mut record).unwrap()), v["lateSkdm"]["bytes"]);

    let mut early = process_distribution_message(None, &hx(&v["skdm"]["bytes"])).unwrap();
    let mut late = process_distribution_message(None, &hx(&v["lateSkdm"]["bytes"])).unwrap();
    for delivery in v["deliveries"].as_array().unwrap() {
        let record = if delivery["receiver"] == "late" { &mut late } else { &mut early };
        let message = &v["messages"][delivery["message"].as_u64().unwrap() as usize];
        let label = delivery["label"].as_str().unwrap();
        if delivery["expectError"].as_bool() == Some(true) {
            let before = record.serialize();
            assert!(decrypt_group_message(record, &hx(&message["ciphertext"])).is_err(), "{label}");
            assert_eq!(record.serialize(), before, "{label}: a failed decrypt changes no state");
            continue;
        }
        assert_eq!(
            hex::encode(decrypt_group_message(record, &hx(&message["ciphertext"])).unwrap()),
            delivery["expectedPlaintext"],
            "{label}"
        );
    }
}
