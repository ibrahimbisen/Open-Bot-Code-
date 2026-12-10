//! The OpenCode usage readers (`opencode_usage`) against `tests/fixtures/opencode-usage.cases.json`, recorded from
//! `src/backend/opencode-usage.ts` by `tests/ts/record-opencode-usage.ts` with a scripted `fetch` and temp folders.
use codebot_providers::kimi::{Env, HttpReply};
use codebot_providers::opencode_usage::{
    GoUsageHttp, OPENCODE_GO_USAGE_URL, has_opencode_provider_key, read_opencode_go_usage, read_opencode_refusal_status,
    read_opencode_stored_key,
};
use rusqlite::{Connection, params};
use serde_json::{Map, Value};
use std::sync::Mutex;
use std::time::Duration;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/opencode-usage.cases.json")).unwrap()
}

/// The recorder's `fetch`: replies per bearer key (401 for others), and the keys it was called with.
struct Scripted {
    replies: Map<String, Value>,
    calls: Mutex<Vec<String>>,
}

impl GoUsageHttp for Scripted {
    fn get(&self, url: &str, bearer: &str, timeout: Duration) -> Result<HttpReply, String> {
        assert_eq!(url, OPENCODE_GO_USAGE_URL);
        assert_eq!(timeout, Duration::from_secs(10));
        self.calls.lock().unwrap().push(bearer.to_owned());
        let Some(reply) = self.replies.get(bearer) else { return Ok(HttpReply { status: 401, body: Ok(Vec::new()) }) };
        if let Some(failure) = reply["fail"].as_str() {
            return Err(failure.to_owned());
        }
        let status = reply["status"].as_u64().unwrap() as u16;
        let body = if (200..300).contains(&status) { reply["body"].as_str().unwrap_or("").as_bytes().to_vec() } else { Vec::new() };
        Ok(HttpReply { status, body: Ok(body) })
    }
}

/// A temp folder removed at the end (`tempfile` is not a dependency of this crate).
struct Folder(std::path::PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("opencode-usage-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scripted(replies: &Value) -> Scripted {
    Scripted { replies: replies.as_object().cloned().unwrap_or_default(), calls: Mutex::new(Vec::new()) }
}

#[test]
fn go_usage_matches_ts() {
    let all = fixture();
    let cases = all["usage"].as_array().unwrap();
    assert!(cases.len() >= 20);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let http = scripted(&case["replies"]);
        let result = read_opencode_go_usage(Some("k"), &Env::new(), "/nohome", &http);
        match (&result, case["result"].get("ok"), case["result"]["error"].as_str()) {
            (Ok(value), Some(expected), _) => assert_eq!(value, expected, "{name}"),
            // The recorder runs on Bun: its `JSON.parse` messages are not V8's (ours); only the failure is compared.
            (Err(_), None, Some(expected)) if name.contains("json") || name.contains("empty") => {
                assert!(!expected.is_empty(), "{name}")
            }
            (Err(error), None, Some(expected)) => assert_eq!(error, expected, "{name}"),
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn saved_keys_match_ts() {
    let all = fixture();
    let cases = all["keys"].as_array().unwrap();
    assert!(cases.len() >= 20);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let folder = Folder::new();
        let data = folder.path().join("opencode");
        std::fs::create_dir_all(&data).unwrap();
        if let Some(auth) = case["auth"].as_str() {
            std::fs::write(data.join("auth.json"), auth).unwrap();
        }
        if case["noDb"] != Value::Bool(true) {
            let database = Connection::open(data.join(case["dbFile"].as_str().unwrap_or("opencode.db"))).unwrap();
            database
                .execute_batch(
                    "CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, value TEXT, active INTEGER, time_created INTEGER);
                     CREATE TABLE session_message (session_id TEXT, seq INTEGER, data);",
                )
                .unwrap();
            for row in case["credentials"].as_array().into_iter().flatten() {
                let sql = |value: &Value| -> rusqlite::types::Value {
                    match value {
                        Value::String(text) => rusqlite::types::Value::Text(text.clone()),
                        Value::Number(number) => rusqlite::types::Value::Integer(number.as_i64().unwrap()),
                        _ => rusqlite::types::Value::Null,
                    }
                };
                database
                    .execute(
                        "INSERT INTO credential VALUES (?, ?, ?, ?, ?)",
                        params![sql(&row[0]), sql(&row[1]), sql(&row[2]), sql(&row[3]), sql(&row[4])],
                    )
                    .unwrap();
            }
            for row in case["messages"].as_array().into_iter().flatten() {
                let data = match &row[2] {
                    Value::String(text) => rusqlite::types::Value::Text(text.clone()),
                    other => rusqlite::types::Value::Integer(other.as_i64().unwrap()),
                };
                database
                    .execute("INSERT INTO session_message VALUES (?, ?, ?)", params![row[0].as_str(), row[1].as_i64(), data])
                    .unwrap();
            }
        }
        let mut env: Env = case["env"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| (key.clone(), value.as_str().unwrap().to_owned()))
            .collect();
        env.insert("XDG_DATA_HOME".into(), folder.path().to_string_lossy().into_owned());
        let http = scripted(&Value::Null);
        let usage = read_opencode_go_usage(None, &env, "/nohome", &http).unwrap();
        assert_eq!(&usage, &case["usage"]["ok"], "{name}");
        let tried: Vec<Value> = http.calls.into_inner().unwrap().into_iter().map(Value::String).collect();
        assert_eq!(Value::Array(tried), case["tried"], "{name}: keys tried");
        for (provider, expected) in case["has"].as_object().unwrap() {
            assert_eq!(&Value::Bool(has_opencode_provider_key(provider, &env, "/nohome")), expected, "{name}: has {provider}");
        }
        for (session, expected) in case["refusals"].as_object().unwrap() {
            assert_eq!(read_opencode_refusal_status(session, &env, "/nohome"), expected.as_f64(), "{name}: refusal {session}");
        }
        for (integration, expected) in case["stored"].as_object().unwrap() {
            let stored = read_opencode_stored_key(integration, &env, "/nohome");
            assert_eq!(stored.as_deref(), expected.as_str(), "{name}: stored {integration}");
        }
    }
}
