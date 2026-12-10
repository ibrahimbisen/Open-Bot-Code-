//! Host key handovers through the directory glue, with real Ed25519 keys: a chain both keys signed is followed;
//! a bad, a missing or a replayed signature is refused.
use base64::Engine as _;
use codebot_servers::directory::{followed_host_key_handovers, host_key_change_times, optional_host_key_handovers};
use codebot_servers::store::{PreservedIdentity, StoredServer};
use codebot_team::client::host_key_handover::{HostKeyHandover, host_key_handover_statement};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};

const PREFIX: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];

struct Key(Ed25519KeyPair, String);

fn key() -> Key {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let mut der = PREFIX.to_vec();
    der.extend_from_slice(pair.public_key().as_ref());
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    let pem = format!("-----BEGIN PUBLIC KEY-----\n{body}\n-----END PUBLIC KEY-----\n");
    Key(pair, pem)
}

fn sign(key: &Key, handover: &HostKeyHandover) -> String {
    let statement = host_key_handover_statement(handover);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key.0.sign(statement.as_bytes()).as_ref())
}

fn step(host: &str, at: f64, from: &Key, to: &Key) -> HostKeyHandover {
    let mut handover = HostKeyHandover {
        host_id: host.into(),
        issued_at: at,
        previous_public_key: from.1.clone(),
        public_key: to.1.clone(),
        previous_signature: String::new(),
        signature: String::new(),
    };
    handover.previous_signature = sign(from, &handover);
    handover.signature = sign(to, &handover);
    handover
}

fn pinned(host: &str, key: &Key) -> StoredServer {
    StoredServer(
        json!({ "id": host, "transport": "webrtc-v2", "publicKey": key.1, "fingerprint": codebot_servers::client::fingerprint(&key.1) })
            .as_object()
            .unwrap()
            .clone(),
    )
}

fn host(id: &str, advertised: &Key, handovers: &[HostKeyHandover]) -> Value {
    json!({ "hostId": id, "devicePublicKey": advertised.1, "keyHandovers": handovers })
}

#[test]
fn a_chain_signed_by_both_keys_is_followed_and_dated() {
    let (a, b, c) = (key(), key(), key());
    let chain = [step("h", 1000.0, &a, &b), step("h", 2000.0, &b, &c)];
    let hosts = [host("h", &c, &chain)];
    let followed = followed_host_key_handovers(&hosts, &[pinned("h", &a)], &[]);
    assert!(followed.contains("h"));
    let times = host_key_change_times(&hosts, &|_| Some(c.1.clone()));
    assert_eq!(times.get("h"), Some(&2000.0));
    // A preserved (unreadable) identity pins as well.
    let preserved = [PreservedIdentity { host_id: "h".into(), public_key: None, fingerprint: codebot_servers::client::fingerprint(&a.1) }];
    assert!(followed_host_key_handovers(&hosts, &[], &preserved).contains("h"));
}

#[test]
fn a_bad_signature_is_refused() {
    let (a, b) = (key(), key());
    let mut bad_next = step("h", 1000.0, &a, &b);
    bad_next.signature = sign(&a, &bad_next); // signed by the wrong key
    let mut bad_previous = step("h", 1000.0, &a, &b);
    bad_previous.previous_signature = sign(&b, &bad_previous);
    let mut flipped = step("h", 1000.0, &a, &b);
    let mut bytes = flipped.signature.into_bytes();
    bytes[0] = if bytes[0] == b'A' { b'B' } else { b'A' };
    flipped.signature = String::from_utf8(bytes).unwrap();
    for handover in [bad_next, bad_previous, flipped] {
        let hosts = [host("h", &b, &[handover.clone()])];
        assert!(followed_host_key_handovers(&hosts, &[pinned("h", &a)], &[]).is_empty());
        assert!(host_key_change_times(&hosts, &|_| Some(b.1.clone())).is_empty());
    }
}

#[test]
fn a_missing_or_malformed_signature_drops_the_whole_list() {
    let (a, b) = (key(), key());
    let good = step("h", 1000.0, &a, &b);
    let mut value = serde_json::to_value(&good).unwrap();
    value.as_object_mut().unwrap().remove("signature");
    assert!(optional_host_key_handovers(Some(&json!([value]))).is_empty());
    let mut short = serde_json::to_value(&good).unwrap();
    short["previousSignature"] = json!("abc");
    assert!(optional_host_key_handovers(Some(&json!([short]))).is_empty());
    let hosts = [json!({ "hostId": "h", "devicePublicKey": b.1, "keyHandovers": [value] })];
    assert!(followed_host_key_handovers(&hosts, &[pinned("h", &a)], &[]).is_empty());
    // More than 32 steps is no list either.
    let many = vec![serde_json::to_value(&good).unwrap(); 33];
    assert!(optional_host_key_handovers(Some(&Value::Array(many))).is_empty());
}

#[test]
fn replayed_signatures_are_refused() {
    let (a, b, c) = (key(), key(), key());
    let first = step("h", 1000.0, &a, &b);
    // Same signatures on another host, another time, or other keys: the statement differs.
    let mut other_host = first.clone();
    other_host.host_id = "other".into();
    let mut later = first.clone();
    later.issued_at = 5000.0;
    let mut other_key = first.clone();
    other_key.public_key = c.1.clone();
    for replay in [other_host, later, other_key] {
        let target = if replay.public_key == c.1 { &c } else { &b };
        let hosts = [host(&replay.host_id, target, &[replay.clone()])];
        assert!(followed_host_key_handovers(&hosts, &[pinned(&replay.host_id, &a)], &[]).is_empty(), "{replay:?}");
    }
    // An old chain does not move a client that already trusts the newer key back to the old one.
    let hosts = [host("h", &a, &[first.clone()])];
    assert!(followed_host_key_handovers(&hosts, &[pinned("h", &b)], &[]).is_empty());
    // A chain from a key nobody pinned leads nowhere.
    assert!(followed_host_key_handovers(&[host("h", &b, &[first])], &[pinned("h", &c)], &[]).is_empty());
    // Nothing pinned: nothing to follow.
    assert!(followed_host_key_handovers(&[host("h", &b, &[step("h", 1.0, &a, &b)])], &[], &[]).is_empty());
}
