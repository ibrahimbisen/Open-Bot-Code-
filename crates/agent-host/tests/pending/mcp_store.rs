//! Replays `tests/fixtures/mcp-store.json` (`crates/mcp/tools/record-store.ts`: the TypeScript `McpServerStore` on a
//! real database) against `codebot_mcp::store::McpServerStore` on the app's `MainDb`: each step's result or error, the
//! warnings, and the stored rows.
use codebot_db::endpoints::MainDb;
use codebot_mcp::Failure;
use codebot_mcp::store::{McpRows, McpServerStore, WarnSink};
use codebot_runtime::tools::net::mcp::McpServerConfig;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

struct Rows(Arc<MainDb>);

impl McpRows for Rows {
    fn call(&self, method: &str, input: &Value) -> Result<Value, Failure> {
        self.0.call(method, input).map_err(|error| Failure::error(error.message))
    }
}

fn fixture() -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mcp-store.json");
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json")
}

fn rows(db: &MainDb) -> Value {
    db.with_db(|db| {
        let mut statement = db
            .connection()
            .prepare("SELECT * FROM projection_mcp_servers ORDER BY position, mcp_server_id")
            .expect("prepare");
        let rows = statement
            .query_map([], codebot_db::mcp::row_json)
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("rows");
        Value::Array(rows)
    })
    .expect("open")
}

fn insert_row(db: &MainDb, row: &Value) {
    let mut full = json!({
        "mcp_server_id": "raw", "name": "raw", "transport": "stdio", "enabled": 1, "command": "cmd",
        "args_json": "[]", "env_json": "[]", "env_passthrough_json": "[]", "working_directory": "", "url": "",
        "headers_json": "[]", "position": 50, "created_at": "2026-12-10T10:00:00.000Z",
        "updated_at": "2026-12-10T10:00:00.000Z",
    });
    for (key, value) in row.as_object().expect("row") {
        full[key] = value.clone();
    }
    let entries: Vec<(String, Value)> = full.as_object().expect("full").clone().into_iter().collect();
    let keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
    let values: Vec<String> = entries
        .iter()
        .map(|(_, value)| match value {
            Value::Number(number) => number.to_string(),
            Value::String(text) => format!("'{}'", text.replace('\'', "''")),
            _ => "NULL".to_owned(),
        })
        .collect();
    let sql = format!("INSERT INTO projection_mcp_servers ({}) VALUES ({})", keys.join(", "), values.join(", "));
    db.with_db(|db| db.connection().execute(&sql, []).expect("insert")).expect("open");
}

fn config(value: &Value) -> McpServerConfig {
    McpServerConfig::from_json(value).expect("config")
}

fn outcome(result: Result<Value, Failure>) -> Value {
    match result {
        Ok(value) => json!({ "result": value }),
        Err(failure) => {
            json!({ "error": { "class": failure.class, "name": failure.name, "message": failure.message } })
        }
    }
}

fn store(db: &Arc<MainDb>, warnings: &Arc<Mutex<Vec<Value>>>) -> McpServerStore {
    let sink = Arc::clone(warnings);
    let warn: WarnSink = Arc::new(move |message, mcp_server_id, reason| {
        sink.lock().expect("warnings").push(json!({
            "message": message,
            "data": { "mcpServerId": mcp_server_id, "reason": reason },
        }));
    });
    let counter = Arc::new(AtomicUsize::new(0));
    McpServerStore::with_warn(Arc::new(Rows(Arc::clone(db))), warn).with_ids(Arc::new(move || {
        format!("mcp-00000000-0000-4000-8000-{:012}", counter.fetch_add(1, Ordering::SeqCst) + 1)
    }))
}

#[test]
fn the_store_matches_electron() {
    let fixture = fixture();
    let folder = tempfile::tempdir().expect("temp");
    let db = Arc::new(MainDb::new(Some(folder.path().to_path_buf())));
    db.call("db:init", &json!({})).expect("init");
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let store = store(&db, &warnings);
    let configs = |list: Vec<McpServerConfig>| Value::Array(list.iter().map(McpServerConfig::to_json).collect());
    for (index, step) in fixture["steps"].as_array().expect("steps").iter().enumerate() {
        warnings.lock().expect("warnings").clear();
        let args = step["args"].as_array().expect("args");
        let text = |at: usize| args[at].as_str().expect("text");
        let result = match step["op"].as_str().expect("op") {
            "list" => store.list().map(configs),
            "listEnabled" => store.list_enabled().map(configs),
            "get" => store.get(text(0)).map(|found| found.map_or(Value::Null, |config| config.to_json())),
            "save" => store.save(&config(&args[0]), text(1)).map(|config| config.to_json()),
            "setEnabled" => {
                store.set_enabled(text(0), args[1].as_bool().expect("enabled"), text(2)).map(|config| config.to_json())
            }
            "remove" => store.remove(text(0)).map(|()| Value::Null),
            "migrateCatalogRows" => store.migrate_catalog_rows(text(0)).map(Value::from),
            "insertRow" => {
                insert_row(&db, &args[0]);
                Ok(Value::Null)
            }
            other => panic!("unknown op {other}"),
        };
        let mut got = outcome(result);
        got["warnings"] = Value::Array(warnings.lock().expect("warnings").clone());
        got["rows"] = rows(&db);
        let mut want = json!({});
        for key in ["result", "error", "warnings", "rows"] {
            if let Some(value) = step.get(key) {
                want[key] = value.clone();
            }
        }
        assert_eq!(got, want, "step {index}: {}", step["op"]);
    }
}

#[test]
fn the_store_keeps_at_most_100_servers() {
    let fixture = fixture();
    let folder = tempfile::tempdir().expect("temp");
    let db = Arc::new(MainDb::new(Some(folder.path().to_path_buf())));
    db.call("db:init", &json!({})).expect("init");
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let store = store(&db, &warnings);
    let mut got = Vec::new();
    for index in 0..101 {
        let mut config = json!({
            "id": "", "name": format!("s{index}"), "transport": "stdio", "enabled": true, "command": "  npx  ",
            "args": ["-y", " ", "server@1"], "env": [], "envPassthrough": [" HOME ", ""],
            "workingDirectory": " /tmp/work ", "url": "https://ignored.example", "headers": [{ "key": "X", "value": "y" }],
        });
        config["name"] = json!(format!("s{index}"));
        if let Err(failure) =
            store.save(&McpServerConfig::from_json(&config).expect("config"), "2026-12-10T10:00:00.000Z")
        {
            got.push(json!({ "index": index, "error": { "name": failure.name, "message": failure.message } }));
        }
    }
    got.push(json!({ "count": store.list().expect("list").len() }));
    assert_eq!(Value::Array(got), fixture["limit"]);
}
