//! The OpenCode server setting against the TS code (`tests/fixtures/opencode-server.cases.json`, recorded by
//! `tests/ts/record-opencode-server.ts`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use codebot_providers::opencode_server::{
    CheckInput, ServerHttp, ServerReply, Stored, Update, check, checked_update, parse_check, parse_update, password_change,
    server_url, version_supported,
};
use serde_json::{Value, json};

fn cases() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/opencode-server.cases.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn urls_and_versions_match_ts() {
    let all = cases();
    for case in all["urls"].as_array().unwrap() {
        let value = case["value"].as_str().unwrap();
        assert_eq!(json!(server_url(value)), case["out"], "{value:?}");
    }
    for case in all["versions"].as_array().unwrap() {
        let value = case["value"].as_str().unwrap();
        assert_eq!(json!(version_supported(value)), case["out"], "{value:?}");
    }
}

#[test]
fn parsers_match_ts() {
    let all = cases();
    for case in all["parsers"]["update"].as_array().unwrap() {
        let got = match parse_update(&case["input"]) {
            Ok(u) => json!({"ok": {"mode": u.mode, "url": u.url, "username": u.username, "folder": u.folder, "password": u.password, "clearPassword": u.clear_password}}),
            Err(error) => json!({"error": error}),
        };
        assert_eq!(got, case["out"], "update {}", case["input"]);
    }
    for case in all["parsers"]["check"].as_array().unwrap() {
        let got = match parse_check(&case["input"]) {
            Ok(c) => json!({"ok": {"url": c.url, "username": c.username, "password": c.password}}),
            Err(error) => json!({"error": error}),
        };
        assert_eq!(got, case["out"], "check {}", case["input"]);
    }
}

#[test]
fn saved_settings_match_ts() {
    let all = cases();
    for case in all["decodes"].as_array().unwrap() {
        let stored = Stored::decode(&case["input"]).unwrap_or_default();
        let got = json!({"mode": stored.mode, "url": stored.url, "username": stored.username, "folder": stored.folder});
        assert_eq!(got, case["out"], "decode {}", case["input"]);
    }
    // The control of opencode-server-store.ts: check, password, file, then compare the connection.
    let mut stored = Stored::default();
    let mut file: Option<String> = None;
    let mut password: Option<String> = None;
    for case in all["sets"].as_array().unwrap() {
        // The store gets the update without the IPC bounds (the 300 character name reaches `checkedUpdate`).
        let field = |key: &str| case["update"][key].as_str().unwrap_or_default().to_string();
        let update = Update {
            mode: field("mode"),
            url: field("url"),
            username: field("username"),
            folder: field("folder"),
            password: case["update"]["password"].as_str().map(str::to_string),
            clear_password: case["update"]["clearPassword"] == json!(true),
        };
        let before = stored.connection(password.as_deref());
        let out = match checked_update(&update) {
            Err(text) => json!({"error": text}),
            Ok(next) => {
                if let Some(change) = password_change(&update) {
                    password = change;
                }
                file = Some(format!("{}\n", next.file()));
                stored = next;
                json!({"ok": stored.settings(password.is_some())})
            }
        };
        let changed = stored.connection(password.as_deref()) != before;
        assert_eq!(out, case["out"], "set {}", case["update"]);
        assert_eq!(json!(changed), case["changed"], "changed {}", case["update"]);
        assert_eq!(json!(password), case["password"], "password {}", case["update"]);
        assert_eq!(json!(file), case["file"], "file {}", case["update"]);
        assert_eq!(stored.connection(password.as_deref()), case["resolve"], "resolve {}", case["update"]);
    }
}

struct Script {
    routes: HashMap<String, Value>,
    unreachable: bool,
    seen: Mutex<Vec<Value>>,
}

impl ServerHttp for Script {
    fn get(&self, url: &str, authorization: Option<&str>, _timeout: Duration) -> Option<ServerReply> {
        if self.unreachable {
            return None;
        }
        let path = url::Url::parse(url).unwrap().path().to_string();
        self.seen.lock().unwrap().push(json!({"path": path, "authorization": authorization}));
        let Some(route) = self.routes.get(&path) else { return Some(ServerReply { status: 404, text: "missing".into() }) };
        let status = route["status"].as_u64().unwrap() as u16;
        if status == 302 {
            return None;
        }
        Some(ServerReply { status, text: route["body"].as_str().unwrap().to_string() })
    }
}

#[test]
fn checks_match_ts() {
    for case in cases()["checks"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let remote = case["remoteUrl"].as_str();
        let script = Script {
            routes: case["routes"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            unreachable: remote.is_some(),
            seen: Mutex::new(Vec::new()),
        };
        let input = CheckInput {
            url: remote.unwrap_or("http://127.0.0.1:4096/").to_string(),
            username: case["username"].as_str().unwrap().to_string(),
            password: case["password"].as_str().map(str::to_string),
        };
        assert_eq!(check(&input, &script), case["out"], "{name}");
        if remote.is_none() {
            assert_eq!(json!(*script.seen.lock().unwrap()), case["seen"], "{name} requests");
        }
    }
}
