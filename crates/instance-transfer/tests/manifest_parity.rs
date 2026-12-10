//! `decodeTransferManifest` against the outputs recorded from the TypeScript app (`tools/transfer-fixtures.ts`):
//! the same manifest, keys in the same order, the same warnings and the same errors; and the copy to a joined
//! server (`instance-transfer-copy.ts`), byte for byte.
use codebot_instance_transfer::copy::{TransferFileReader, copy_manifest_bytes, copy_transfer};
use codebot_instance_transfer::manifest::decode_transfer_manifest;
use serde_json::Value;

fn fixtures(text: &str) -> Vec<Value> {
    serde_json::from_str(text).expect("fixture")
}

fn bytes(base64: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0u32, 0);
    for byte in base64.bytes().filter(|byte| *byte != b'=') {
        let value = ALPHABET.iter().position(|known| *known == byte).expect("base64") as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    out
}

#[test]
fn transfer_manifests_are_read_like_the_app() {
    let cases = fixtures(include_str!("fixtures/transfer-manifests.json"));
    assert_eq!(cases.len(), 34);
    for case in &cases {
        let name = case["name"].as_str().unwrap_or("");
        let result = decode_transfer_manifest(&bytes(case["bytes"].as_str().unwrap_or("")));
        match (result, case.get("error")) {
            (Ok((manifest, warnings)), None) => {
                assert_eq!(serde_json::to_string(&manifest).ok(), serde_json::to_string(&case["manifest"]).ok(), "{name}");
                assert_eq!(Value::from(warnings), case["warnings"], "{name}");
            }
            (Err(error), Some(expected)) => assert_eq!(Value::from(error), *expected, "{name}"),
            (result, expected) => panic!("{name}: got {result:?}, expected {expected:?}"),
        }
    }
}

#[test]
fn copy_manifests_are_written_like_the_app() {
    let cases = fixtures(include_str!("fixtures/transfer-copy-manifests.json"));
    assert_eq!(cases.len(), 9);
    for case in &cases {
        let copied = copy_manifest_bytes(&bytes(case["bytes"].as_str().unwrap_or("")));
        let text = copied.map(|copied| String::from_utf8(copied).expect("utf-8"));
        assert_eq!(text.as_deref(), case["copy"].as_str(), "{}", case["name"]);
    }
}

struct Bytes(Vec<u8>);

impl TransferFileReader for Bytes {
    fn size(&self) -> u64 {
        self.0.len() as u64
    }

    fn read(&self, offset: u64, length: usize) -> Vec<u8> {
        let start = (offset as usize).min(self.0.len());
        self.0[start..(start + length).min(self.0.len())].to_vec()
    }
}

#[test]
fn transfer_copies_have_the_tail_of_the_app() {
    let cases = fixtures(include_str!("fixtures/transfer-copies.json"));
    assert_eq!(cases.len(), 8);
    for case in &cases {
        let copied = copy_transfer(&Bytes(bytes(case["zip"].as_str().unwrap_or(""))));
        let expected = case["copy"].as_object().map(|copy| {
            (copy["offset"].as_u64().unwrap_or(0), bytes(copy["tail"].as_str().unwrap_or("")))
        });
        assert_eq!(copied, expected, "{}", case["name"]);
    }
}
