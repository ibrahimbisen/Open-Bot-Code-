//! Parity with the TypeScript app: outputs recorded from `src/main/live-pages/live-app-file.ts` and
//! `live-page-shares-inputs.ts` by `tools/live-fixtures.ts` (`node_modules/.bin/tsx
//! crates/cloud-sync/tools/live-fixtures.ts`).
use codebot_cloud_sync::inputs;
use codebot_cloud_sync::live::file::{
    Contents, Storage, encode_live_app, is_live_app, is_live_doc, live_storage_size, merge_live_storage,
    parse_live_app, same_live_storage,
};
use codebot_cloud_sync::live::text::decode_live_text;
use serde_json::{Value, json};

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn storage(entries: &Value) -> Storage {
    entries
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| (entry[0].as_str().unwrap().to_owned(), entry[1].as_str().unwrap().to_owned()))
        .collect()
}

fn entries(storage: &Storage) -> Value {
    Value::Array(storage.iter().map(|(key, value)| json!([key, value])).collect())
}

#[test]
fn live_app_files_are_read_like_the_app() {
    let fixture = fixture("live-files.json");
    let files = fixture["files"].as_array().unwrap();
    assert!(files.len() >= 15);
    for case in files {
        let text = case[0].as_str().unwrap();
        let (kind, html, saved, size) = match parse_live_app(text) {
            Contents::Page => ("page", Value::Null, Value::Null, Value::Null),
            Contents::Unreadable { html } => ("unreadable", json!(html), Value::Null, Value::Null),
            Contents::App { html, storage } => {
                ("app", json!(html), entries(&storage), json!(live_storage_size(&storage)))
            }
        };
        let got = json!([text, is_live_app(text), is_live_doc(text), kind, html, saved, size]);
        assert_eq!(&got, case, "{text:?}");
    }
}

#[test]
fn encoded_apps_read_back_with_every_entry() {
    let fixture = fixture("live-files.json");
    for case in fixture["files"].as_array().unwrap() {
        let Some(saved) = case[5].as_array() else { continue };
        let storage = storage(&Value::Array(saved.clone()));
        let html = case[4].as_str().unwrap();
        let Contents::App { html: again, storage: back } = parse_live_app(&encode_live_app(html, &storage)) else {
            panic!("not an app: {html:?}");
        };
        assert_eq!(again, html);
        assert!(same_live_storage(&back, &storage));
        assert_eq!(entries(&back), Value::Array(saved.clone()));
    }
    // The encoded file of the TS for the stored entries (case 4 was written by `encodeLiveApp`).
    let case = &fixture["files"][4];
    let storage = storage(&case[5]);
    assert_eq!(encode_live_app(case[4].as_str().unwrap(), &storage), case[0].as_str().unwrap());
}

#[test]
fn storage_merges_like_the_app() {
    let fixture = fixture("live-files.json");
    let merges = fixture["merges"].as_array().unwrap();
    assert!(merges.len() >= 10);
    for case in merges {
        let (base, local, remote) = (storage(&case[0]), storage(&case[1]), storage(&case[2]));
        let merged = merge_live_storage(&base, &local, &remote);
        assert_eq!(entries(&merged), case[3], "{case}");
        assert_eq!(json!(same_live_storage(&local, &remote)), case[4], "{case}");
    }
}

#[test]
fn page_bytes_decode_like_the_app() {
    let fixture = fixture("live-files.json");
    for case in fixture["decoded"].as_array().unwrap() {
        let bytes: Vec<u8> = case[0].as_array().unwrap().iter().map(|byte| byte.as_u64().unwrap() as u8).collect();
        assert_eq!(decode_live_text(&bytes), case[1].as_str().unwrap(), "{bytes:?}");
    }
}

fn outcome<T>(result: Result<T, String>, ok: impl FnOnce(T) -> Value) -> Value {
    match result {
        Ok(value) => json!({ "ok": ok(value) }),
        Err(error) => json!({ "error": error }),
    }
}

#[test]
fn share_inputs_are_checked_like_the_app() {
    let fixture = fixture("live-share-inputs.json");
    let mut seen = 0;
    for parser in fixture.as_array().unwrap() {
        let name = parser[0].as_str().unwrap();
        for case in parser[1].as_array().unwrap() {
            let value = &case[0];
            let got = match name {
                "shares" => outcome(inputs::shares_input(value), |path| json!({ "path": path })),
                "people" => outcome(inputs::people_input(value), |(path, query)| json!({ "path": path, "query": query })),
                "add" => outcome(inputs::share_add_input(value), |add| {
                    json!({ "path": add.path, "target": add.target, "id": add.id, "canEdit": add.can_edit })
                }),
                "change" => outcome(inputs::share_change_input(value), |(path, share_id, can_edit)| {
                    json!({ "path": path, "shareId": share_id, "canEdit": can_edit })
                }),
                "remove" => outcome(inputs::share_remove_input(value), |(path, share_id)| {
                    json!({ "path": path, "shareId": share_id })
                }),
                other => panic!("unknown parser {other}"),
            };
            assert_eq!(&got, &case[1], "{name} {value}");
            seen += 1;
        }
    }
    assert_eq!(seen, 5 * 54);
}
