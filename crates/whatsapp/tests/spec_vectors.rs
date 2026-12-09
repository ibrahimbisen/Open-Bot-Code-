//! Published test vectors, independent of Baileys and libsignal (`tests/fixtures/spec-vectors.json`, made by
//! `tools/spec-vectors.py`): the fixtures of the other tests come from the TypeScript code this crate was ported from,
//! so a misreading shared by both would pass them. These vectors check the primitives against their specifications:
//! HKDF (RFC 5869), HMAC (RFC 4231), X25519 (RFC 7748), the Ed25519 check inside XEdDSA verification (RFC 8032),
//! AES-GCM (the GCM specification), AES-CBC and AES-CTR (NIST SP 800-38A), SHA-256 (FIPS 180), and the Noise handshake
//! steps (the cacophony vector of `Noise_XX_25519_AESGCM_SHA256`).
use codebot_whatsapp::crypto::{
    KeyPair, aes_cbc_decrypt, aes_cbc_encrypt, aes_ctr, aes_gcm_decrypt, aes_gcm_encrypt, hkdf, hmac_sha256,
    hmac_sha512, public_key_of, sha256, shared_key, verify, with_key_type,
};
use codebot_whatsapp::noise::NoiseHandshake;
use curve25519_dalek::edwards::CompressedEdwardsY;
use serde_json::Value;

fn vectors() -> Value {
    let path = format!("{}/tests/fixtures/spec-vectors.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json")
}

fn hx(value: &Value) -> Vec<u8> {
    hex::decode(value.as_str().expect("hex string")).expect("hex")
}

fn list(value: &Value) -> &Vec<Value> {
    value.as_array().expect("array")
}

fn key_pair(private_hex: &Value) -> KeyPair {
    let private: [u8; 32] = hx(private_hex).try_into().expect("32 bytes");
    KeyPair { public: public_key_of(&private).expect("public key"), private }
}

#[test]
fn hkdf_rfc5869() {
    for v in list(&vectors()["hkdf"]) {
        let length = usize::try_from(v["length"].as_u64().expect("length")).expect("usize");
        let okm = hkdf(&hx(&v["ikm"]), length, Some(&hx(&v["salt"])), &hx(&v["info"]));
        assert_eq!(hex::encode(&okm), v["okm"].as_str().unwrap(), "{}", v["name"]);
        if hx(&v["salt"]).is_empty() {
            // No salt (the Noise and Signal calls) is the same as the empty salt.
            let okm = hkdf(&hx(&v["ikm"]), length, None, &hx(&v["info"]));
            assert_eq!(hex::encode(&okm), v["okm"].as_str().unwrap(), "{} without salt", v["name"]);
        }
    }
}

#[test]
fn hmac_rfc4231() {
    for v in list(&vectors()["hmac"]) {
        let (key, data) = (hx(&v["key"]), hx(&v["data"]));
        assert_eq!(hex::encode(hmac_sha256(&key, &data)), v["sha256"].as_str().unwrap(), "{}", v["name"]);
        assert_eq!(hex::encode(hmac_sha512(&key, &data)), v["sha512"].as_str().unwrap(), "{}", v["name"]);
    }
}

#[test]
fn sha256_fips180() {
    assert_eq!(hex::encode(sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(hex::encode(sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
}

#[test]
fn x25519_rfc7748() {
    let all = vectors();
    for v in list(&all["x25519"]) {
        // The second vector's u-coordinate has its top bit set: X25519 must ignore that bit.
        let out = shared_key(&hx(&v["scalar"]), &hx(&v["u"])).expect("x25519");
        assert_eq!(hex::encode(out), v["output"].as_str().unwrap(), "{}", v["name"]);
    }
    let mut k = [0u8; 32];
    k[0] = 9;
    let mut u = k;
    let mut done = 0;
    for v in list(&all["x25519Iterated"]) {
        let iterations = v["iterations"].as_u64().unwrap();
        while done < iterations {
            let next = shared_key(&k, &u).expect("x25519");
            u = k;
            k = next;
            done += 1;
        }
        assert_eq!(hex::encode(k), v["output"].as_str().unwrap(), "after {iterations} iterations");
    }
    let dh = &all["x25519Dh"];
    let alice = key_pair(&dh["alicePrivate"]);
    let bob = key_pair(&dh["bobPrivate"]);
    assert_eq!(hex::encode(alice.public), dh["alicePublic"].as_str().unwrap());
    assert_eq!(hex::encode(bob.public), dh["bobPublic"].as_str().unwrap());
    let shared = dh["shared"].as_str().unwrap();
    assert_eq!(hex::encode(shared_key(&alice.private, &bob.public).unwrap()), shared);
    assert_eq!(hex::encode(shared_key(&bob.private, &alice.public).unwrap()), shared);
    // Signal public keys carry the type byte 0x05.
    let typed = with_key_type(&bob.public).unwrap();
    assert_eq!(hex::encode(shared_key(&alice.private, &typed).unwrap()), shared);
}

/// XEdDSA verification turns the Montgomery key into the Edwards key whose sign bit the signature carries, then
/// checks an Ed25519 signature. An RFC 8032 signature, with the sign bit of its Edwards key put into the top bit of
/// `s` (always clear for a valid `s`), must therefore verify against the Montgomery form of its key.
#[test]
fn xeddsa_verification_accepts_rfc8032_signatures() {
    for v in list(&vectors()["ed25519"]) {
        let edwards: [u8; 32] = hx(&v["public"]).try_into().unwrap();
        let point = CompressedEdwardsY(edwards).decompress().expect("RFC key decodes");
        let montgomery = point.to_montgomery().to_bytes();
        let message = hx(&v["message"]);
        let mut signature = hx(&v["signature"]);
        assert_eq!(signature[63] & 0x80, 0, "{}: s < L leaves the top bit clear", v["name"]);
        signature[63] |= edwards[31] & 0x80;
        assert!(verify(&montgomery, &message, &signature), "{}", v["name"]);
        assert!(verify(&with_key_type(&montgomery).unwrap(), &message, &signature), "{} with type byte", v["name"]);
        let mut other = message.clone();
        other.push(0);
        assert!(!verify(&montgomery, &other, &signature), "{}: another message", v["name"]);
        let mut flipped = signature.clone();
        flipped[63] ^= 0x80;
        assert!(!verify(&montgomery, &message, &flipped), "{}: the other sign bit", v["name"]);
        let mut bad_r = signature.clone();
        bad_r[0] ^= 1;
        assert!(!verify(&montgomery, &message, &bad_r), "{}: another R", v["name"]);
    }
}

#[test]
fn aes_gcm_spec() {
    for v in list(&vectors()["aesGcm"]) {
        let (key, iv, aad) = (hx(&v["key"]), hx(&v["iv"]), hx(&v["aad"]));
        let plaintext = hx(&v["plaintext"]);
        let sealed = aes_gcm_encrypt(&key, &iv, &plaintext, &aad).expect("encrypt");
        let expected = [hx(&v["ciphertext"]), hx(&v["tag"])].concat();
        assert_eq!(hex::encode(&sealed), hex::encode(&expected), "{}", v["name"]);
        assert_eq!(aes_gcm_decrypt(&key, &iv, &sealed, &aad).expect("decrypt"), plaintext, "{}", v["name"]);
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(aes_gcm_decrypt(&key, &iv, &tampered, &aad).is_err(), "{}: a changed tag", v["name"]);
    }
}

#[test]
fn aes_cbc_and_ctr_sp800_38a() {
    let all = vectors();
    let v = &all["aesBlocks"];
    let (key, plaintext) = (hx(&v["key"]), hx(&v["plaintext"]));
    // CBC here pads with PKCS#7: the four NIST blocks come first, then one block of padding.
    let sealed = aes_cbc_encrypt(&key, &hx(&v["cbcIv"]), &plaintext).expect("cbc");
    assert_eq!(sealed.len(), plaintext.len() + 16);
    assert_eq!(hex::encode(&sealed[..plaintext.len()]), v["cbc"].as_str().unwrap());
    assert_eq!(aes_cbc_decrypt(&key, &hx(&v["cbcIv"]), &sealed).expect("cbc decrypt"), plaintext);
    let ctr = aes_ctr(&key, &hx(&v["ctrIv"]), &plaintext).expect("ctr");
    assert_eq!(hex::encode(&ctr), v["ctr"].as_str().unwrap());
    assert_eq!(aes_ctr(&key, &hx(&v["ctrIv"]), &ctr).expect("ctr"), plaintext);
}

/// The steps of [`NoiseHandshake`] (MixHash, MixKey, EncryptAndHash, DecryptAndHash, Split, transport) driven as the
/// initiator of a standard `Noise_XX_25519_AESGCM_SHA256` handshake. WhatsApp's protocol name is the same 28 bytes
/// padded with zeros to 32, which is how Noise sets the first hash, and its prologue is the `WA` header.
///
/// One difference is WhatsApp's, not Noise's: its first message carries no payload and the client does not hash
/// one, while Noise hashes the (empty) payload. The test does that hashing itself (`authenticate`), so the vector
/// checks everything else. That WhatsApp leaves the step out comes from Baileys only (`noise_state_matches_typescript`
/// of `protocol_fixtures.rs`): no public vector covers it, so a real phone test is its check.
#[test]
fn noise_handshake_steps_match_the_cacophony_vector() {
    let all = vectors();
    let v = &all["noise"];
    assert_eq!(v["protocol_name"], "Noise_XX_25519_AESGCM_SHA256");
    assert_eq!(&codebot_whatsapp::noise::NOISE_MODE[..28], b"Noise_XX_25519_AESGCM_SHA256");
    assert_eq!(&codebot_whatsapp::noise::NOISE_MODE[28..], &[0, 0, 0, 0]);
    let messages = list(&v["messages"]);
    let init_static = key_pair(&v["init_static"]);
    let init_ephemeral = key_pair(&v["init_ephemeral"]);
    let resp_static = key_pair(&v["resp_static"]);
    let resp_ephemeral = key_pair(&v["resp_ephemeral"]);

    // -> e (and the payload, in clear: there is no key yet)
    let mut state = NoiseHandshake::new(init_ephemeral.clone(), &hx(&v["init_prologue"]), [0; 32]);
    let payload = hx(&messages[0]["payload"]);
    state.authenticate(&payload);
    assert_eq!(hex::encode([init_ephemeral.public.as_slice(), &payload].concat()), messages[0]["ciphertext"].as_str().unwrap());

    // <- e, ee, s, es
    let message = hx(&messages[1]["ciphertext"]);
    let (remote_ephemeral, rest) = message.split_at(32);
    assert_eq!(remote_ephemeral, resp_ephemeral.public);
    state.authenticate(remote_ephemeral);
    state.mix_into_key(&shared_key(&init_ephemeral.private, remote_ephemeral).unwrap());
    let (static_sealed, payload_sealed) = rest.split_at(32 + 16);
    let remote_static = state.decrypt(static_sealed).expect("static key");
    assert_eq!(remote_static, resp_static.public);
    state.mix_into_key(&shared_key(&init_ephemeral.private, &remote_static).unwrap());
    assert_eq!(state.decrypt(payload_sealed).expect("payload"), hx(&messages[1]["payload"]));

    // -> s, se
    let static_sealed = state.encrypt(&init_static.public).unwrap();
    state.mix_into_key(&shared_key(&init_static.private, remote_ephemeral).unwrap());
    let payload_sealed = state.encrypt(&hx(&messages[2]["payload"])).unwrap();
    assert_eq!(hex::encode([static_sealed, payload_sealed].concat()), messages[2]["ciphertext"].as_str().unwrap());

    // Split: the initiator writes with the first key and reads with the second.
    let (mut writer, mut reader) = state.finish();
    assert_eq!(reader.decrypt(&hx(&messages[3]["ciphertext"])).unwrap(), hx(&messages[3]["payload"]));
    assert_eq!(hex::encode(writer.encrypt(&hx(&messages[4]["payload"])).unwrap()), messages[4]["ciphertext"].as_str().unwrap());
    assert_eq!(reader.decrypt(&hx(&messages[5]["ciphertext"])).unwrap(), hx(&messages[5]["payload"]));
}
