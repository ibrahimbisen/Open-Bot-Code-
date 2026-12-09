//! The Rust store reads a store file the TypeScript store wrote (`tools/record-store.ts`), so a linked
//! account keeps working when the connector is switched to Rust.
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use codebot_whatsapp::creds::{buffer_from_json, Creds};
use codebot_whatsapp::store::{DeviceStore, PostRecord};
use serde_json::Value;
use std::sync::Arc;

#[test]
fn reads_a_store_written_by_typescript() {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let expected: Value = serde_json::from_str(&std::fs::read_to_string(fixtures.join("ts-store.json")).unwrap()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    std::fs::copy(fixtures.join("ts-store.db"), &path).unwrap();
    let now = expected["now"].as_i64().unwrap();
    let key = hex::decode(expected["key"].as_str().unwrap()).unwrap();
    let store = DeviceStore::open(&path, &key, Arc::new(move || now)).expect("the TypeScript file opens");

    let creds = store.creds();
    assert_eq!(creds.to_json(), Creds::from_json(&expected["creds"]).unwrap().to_json());
    let me = creds.me.as_ref().unwrap();
    assert_eq!(me.id, "15550001111:7@s.whatsapp.net");
    assert_eq!(me.lid.as_deref(), Some("999888777666555:7@lid"));
    assert!(store.linked());

    let session = store.get_key("session", "15559990000.0").unwrap().unwrap();
    assert_eq!(buffer_from_json(&session).unwrap(), B64.decode(expected["session"].as_str().unwrap()).unwrap());
    assert_eq!(store.get_key("lid-mapping", "15559990000").unwrap(), Some(Value::String("777000111".into())));
    assert_eq!(
        store.get_key("lid-mapping", "777000111_reverse").unwrap(),
        Some(Value::String("15559990000".into()))
    );
    let pre_key = store.get_key("pre-key", "5").unwrap().unwrap();
    assert_eq!(buffer_from_json(&pre_key["public"]).unwrap(), vec![1u8; 32]);
    assert_eq!(
        store.get_outbound("OUT1").unwrap().unwrap(),
        B64.decode(expected["outbound"].as_str().unwrap()).unwrap()
    );
    let unhandled = store.unhandled().unwrap();
    assert_eq!(unhandled.len(), 1);
    assert_eq!(unhandled[0].dedup_key, "15559990000@s.whatsapp.net:IN1");
    assert_eq!(
        store.get_post("POST1").unwrap(),
        Some(PostRecord {
            chat_jid: "120363000000000001@g.us".into(),
            thread_key: "T1".into()
        })
    );
    assert_eq!(store.get_meta("wa-version").unwrap().as_deref(), Some("[2,3000,1]"));

    // A wrong key does not open it.
    store.close();
    drop(store);
    assert!(DeviceStore::open(&path, &[8u8; 32], Arc::new(move || now)).is_err());
}
