//! Conformance against behaviour recorded from the TypeScript code (tests/golden/record.mjs -> golden.json).

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use codebot_os::host::Host;
use codebot_os::secrets::{OsCrypt, decrypt_obk1, encrypt_obk1};
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// JSON numbers 1 and 1.0 are the same number in JS; normalise whole floats to integers before comparing.
fn norm(value: &Value) -> Value {
    match value {
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => json!(f as i64),
            _ => value.clone(),
        },
        Value::Array(items) => Value::Array(items.iter().map(norm).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), norm(v))).collect()),
        other => other.clone(),
    }
}

fn golden() -> Value {
    serde_json::from_str(include_str!("golden/golden.json")).unwrap()
}

#[test]
fn obk1_blob_from_ts_decrypts_and_rust_blob_is_byte_identical() {
    let g = &golden()["obk1"];
    let key = [g["keyByte"].as_u64().unwrap() as u8; 32];
    let iv = [g["ivByte"].as_u64().unwrap() as u8; 12];
    let blob = B64.decode(g["blob"].as_str().unwrap()).unwrap();
    let plain = g["plain"].as_str().unwrap();
    assert_eq!(decrypt_obk1(&key, &blob).unwrap(), plain);
    assert_eq!(encrypt_obk1(&key, plain.as_bytes(), Some(iv)), blob);
}

#[test]
fn electron_mac_safe_storage_blob_decrypts_and_matches() {
    let g = &golden()["mac"];
    let crypt = OsCrypt::macos_from_password(g["password"].as_str().unwrap());
    let blob = B64.decode(g["blob"].as_str().unwrap()).unwrap();
    assert_eq!(crypt.decrypt(&blob).unwrap(), g["plain"].as_str().unwrap());
    assert_eq!(crypt.encrypt(g["plain"].as_str().unwrap()), blob);
}

async fn call(host: &Host, method: &str, params: Value) -> Value {
    let reply = host.respond(serde_json::from_value(json!({ "id": 1, "method": method, "params": params })).unwrap()).await;
    assert_eq!(reply["ok"], true, "{reply}");
    reply["result"].clone()
}

#[tokio::test]
async fn ps_parsing_provider_trees_and_device_class_match_ts() {
    let g = golden();
    let ps = &g["ps"];
    let (tx, _rx) = mpsc::channel(4);
    let host = Host::new(tx);
    let parsed = call(&host, "resource.parsePs", json!({ "text": ps["text"] })).await;
    assert_eq!(norm(&parsed["processes"]), norm(&ps["processes"]));

    let tree = call(
        &host,
        "resource.providerTrees",
        json!({
            "processes": ps["processes"], "rootPid": 100, "excludedPids": [400],
            "registry": { "201": "opencode" },
            "previousCpuSeconds": { "200": 5, "201": 1, "300": 100 }, "elapsedSeconds": 60
        }),
    )
    .await;
    assert_eq!(norm(&tree), norm(&ps["tree"]));

    let first = call(&host, "resource.providerTrees", json!({ "processes": ps["processes"], "rootPid": 100, "elapsedSeconds": 60 })).await;
    assert_eq!(norm(&first), norm(&ps["first"]));

    let specs = [(8u64, 4u64, "arm64", false), (17, 12, "ia32", true), (128, 32, "x64", false)];
    for (index, (gb, cpus, arch, server)) in specs.into_iter().enumerate() {
        let got = call(
            &host,
            "resource.deviceClass",
            json!({ "totalMemoryBytes": gb * 1024u64.pow(3), "cpuCount": cpus, "arch": arch, "server": server }),
        )
        .await;
        assert_eq!(got, ps["device"][index]);
    }
}

#[tokio::test]
async fn host_protocol_errors_have_codes() {
    let (tx, _rx) = mpsc::channel(4);
    let host = Host::new(tx);
    let reply = host.respond(serde_json::from_value(json!({ "id": "a", "method": "nope" })).unwrap()).await;
    assert_eq!(reply, json!({ "id": "a", "ok": false, "error": { "code": "METHOD_NOT_FOUND", "message": "unknown method nope" } }));
    let reply = host.respond(serde_json::from_value(json!({ "id": 2, "method": "secrets.keyFile.decrypt", "params": {} })).unwrap()).await;
    assert_eq!(reply["error"]["code"], "INVALID_PARAMS");
}

#[tokio::test]
async fn key_file_roundtrip_through_host_in_temp_dir() {
    let (tx, _rx) = mpsc::channel(4);
    let host = Host::new(tx);
    let dir = tempfile::tempdir().unwrap();
    let user_data = dir.path().to_string_lossy().to_string();
    let enc = call(&host, "secrets.keyFile.encrypt", json!({ "userData": user_data, "value": "v" })).await;
    let dec = call(&host, "secrets.keyFile.decrypt", json!({ "userData": user_data, "blob": enc["blob"] })).await;
    assert_eq!(dec["value"], "v");
}
