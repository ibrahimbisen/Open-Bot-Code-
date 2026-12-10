//! Replays `tests/workflows/fixtures.json` (recorded from the Electron handlers by
//! `src/main/rust-bridge/workflows-parity.test.ts`) through `codebot_workflow_app::workflows` on a fresh data folder,
//! with the same service doubles: every call must give the same result, or the same error text and reference, and the
//! doubles must see the same things in the same order (agent events, the routine timer, the GitHub watch list, the
//! mailbox, host and GitHub calls); the table dumps and the files must match. Ids made up at run time (TypeScript's
//! counters, Rust's v4 ids) are compared by the order in which they first appear, and an id that a later payload names
//! is given as the Rust id of the same place. Paths are written `<root>` on both sides.
#![cfg(unix)]

use async_trait::async_trait;
use codebot_app_services::{AgentService, AppServices, HostService, ServiceError};
use codebot_db::endpoints::MainDb;
use codebot_db::schema::{parse_iso_millis, set_test_now_millis};
use codebot_workflow_app::db::Database;
use codebot_workflow_app::fail::{Failure, Outcome};
use codebot_workflow_app::workflows::{self, WorkflowGitHub, Workflows, WorkflowsConfig, store::store_error};
use regex::Regex;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

/// The Electron ids: the recorder's counted ids, and the store's own `randomUUID` ids.
static TS_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"uuid-[0-9]{6}|[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}").expect("pattern")
});
static RUST_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}").expect("pattern")
});

/// The app's time zone of the recorder (`ZONE`).
const ZONE: &str = "Europe/Berlin";

/// The ids of one side, by order of first appearance.
struct Ids {
    pattern: &'static LazyLock<Regex>,
    labels: HashMap<String, String>,
    raw: HashMap<String, String>,
}

impl Ids {
    fn new(pattern: &'static LazyLock<Regex>) -> Self {
        Self { pattern, labels: HashMap::new(), raw: HashMap::new() }
    }

    fn label_text(&mut self, text: &str) -> String {
        let pattern: &Regex = self.pattern;
        pattern
            .replace_all(text, |found: &regex::Captures<'_>| {
                let id = found[0].to_owned();
                let next = format!("<id-{}>", self.labels.len() + 1);
                let label = self.labels.entry(id.clone()).or_insert(next).clone();
                self.raw.insert(label.clone(), id);
                label
            })
            .into_owned()
    }

    /// The value with labels for ids, numbers as JavaScript numbers.
    fn canon(&mut self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.label_text(text)),
            Value::Array(items) => Value::Array(items.iter().map(|item| self.canon(item)).collect()),
            Value::Object(map) => {
                Value::Object(map.iter().map(|(key, item)| (self.label_text(key), self.canon(item))).collect())
            }
            Value::Number(number) => js_number(number.as_f64().unwrap_or(f64::NAN)),
            other => other.clone(),
        }
    }
}

fn js_number(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() < 9.007_199_254_740_992e15 {
        json!(number as i64)
    } else {
        json!(number)
    }
}

/// A value of the fixture with the Rust ids of the places its TypeScript ids had, and the real folder for `<root>`.
fn rust_value(value: &Value, ts: &Ids, rust: &Ids, root: &str) -> Value {
    match value {
        Value::String(text) => {
            let text = TS_ID.replace_all(text, |found: &regex::Captures<'_>| {
                let label = ts.labels.get(&found[0]).unwrap_or_else(|| panic!("{} was not seen before", &found[0]));
                rust.raw.get(label).cloned().unwrap_or_else(|| panic!("no Rust id for {label}"))
            });
            Value::String(text.replace("<root>", root))
        }
        Value::Array(items) => Value::Array(items.iter().map(|item| rust_value(item, ts, rust, root)).collect()),
        Value::Object(map) => {
            Value::Object(map.iter().map(|(key, item)| (key.clone(), rust_value(item, ts, rust, root))).collect())
        }
        other => other.clone(),
    }
}

/// `<root>` for the real folder, in every string.
fn rooted(value: &Value, root: &str) -> Value {
    match value {
        Value::String(text) => Value::String(text.replace(root, "<root>")),
        Value::Array(items) => Value::Array(items.iter().map(|item| rooted(item, root)).collect()),
        Value::Object(map) => {
            Value::Object(map.iter().map(|(key, item)| (key.replace(root, "<root>"), rooted(item, root))).collect())
        }
        other => other.clone(),
    }
}

fn rows(connection: &rusqlite::Connection, sql: &str) -> Value {
    let mut statement = connection.prepare(sql).expect("prepare the dump");
    let columns: Vec<String> = statement.column_names().into_iter().map(str::to_owned).collect();
    let mut found = statement.query([]).expect("run the dump");
    let mut out = Vec::new();
    while let Some(row) = found.next().expect("a row") {
        let mut record = Map::new();
        for (index, column) in columns.iter().enumerate() {
            let cell = match row.get_ref(index).expect("a cell") {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(number) => json!(number),
                ValueRef::Real(number) => json!(number),
                ValueRef::Text(text) => Value::String(String::from_utf8_lossy(text).into_owned()),
                ValueRef::Blob(bytes) => json!({ "blobBytes": bytes.len() }),
            };
            record.insert(column.clone(), cell);
        }
        out.push(Value::Object(record));
    }
    Value::Array(out)
}

/// The queries of the recorder's `DUMPS`.
const DUMPS: &[(&str, &str)] = &[
    ("workflows", "SELECT * FROM workflows ORDER BY rowid"),
    ("workflow_nodes", "SELECT * FROM workflow_nodes ORDER BY rowid"),
    ("workflow_edges", "SELECT * FROM workflow_edges ORDER BY rowid"),
    ("workflow_versions", "SELECT * FROM workflow_versions ORDER BY rowid"),
    ("workflow_triggers", "SELECT * FROM workflow_triggers ORDER BY rowid"),
    ("workflow_runs", "SELECT * FROM workflow_runs ORDER BY rowid"),
    ("workflow_steps", "SELECT * FROM workflow_steps ORDER BY rowid"),
];

fn sql_param(value: &Value) -> rusqlite::types::Value {
    match value {
        Value::Null => rusqlite::types::Value::Null,
        Value::Number(number) => number
            .as_i64()
            .map_or_else(|| rusqlite::types::Value::Real(number.as_f64().unwrap_or(0.0)), rusqlite::types::Value::Integer),
        Value::String(text) => rusqlite::types::Value::Text(text.clone()),
        other => panic!("unexpected parameter {other}"),
    }
}

/// What the doubles saw (the recorder's `Doubles`).
#[derive(Default)]
struct Seen {
    seen: Mutex<Vec<Value>>,
    deliveries: Mutex<HashMap<String, String>>,
    handoffs: Mutex<u32>,
}

impl Seen {
    fn note(&self, entry: Value) {
        self.seen.lock().expect("seen").push(entry);
    }

    fn take(&self) -> Vec<Value> {
        std::mem::take(&mut *self.seen.lock().expect("seen"))
    }
}

struct Agents(Arc<Seen>);

#[async_trait]
impl AgentService for Agents {
    fn emit_event(&self, event: Value, _member_id: Option<&str>) -> bool {
        self.0.note(json!({ "event": event }));
        true
    }

    fn arm_routines(&self) {
        self.0.note(json!({ "call": "armRoutines" }));
    }

    async fn workflow_media_providers(&self) -> Value {
        self.0.note(json!({ "call": "mediaProviders" }));
        json!({ "sunra": true, "higgsfield": false, "accounts": [] })
    }

    async fn workflow_media_credits(&self, only: Option<&str>) -> Result<Value, ServiceError> {
        self.0.note(json!({ "call": "mediaCredits", "only": only }));
        Ok(json!({ "sunra": { "available": 12, "quota": null }, "higgsfield": null, "accounts": null }))
    }

    async fn workflow_media_catalog(&self, only: Option<&str>) -> Result<Value, ServiceError> {
        self.0.note(json!({ "call": "mediaCatalog", "only": only }));
        Ok(json!({ "models": [] }))
    }

    async fn workflow_media_price(&self, request: Value) -> Result<Value, ServiceError> {
        self.0.note(json!({ "call": "mediaPrice", "request": request }));
        Ok(json!({ "credits": 7 }))
    }

    async fn keep_workflow_picture(&self, draft_id: &str, types: &[&str]) -> Result<String, ServiceError> {
        self.0.note(json!({ "call": "keepPicture", "draftId": draft_id, "types": types }));
        match draft_id {
            "draft-missing" => Ok("missing".to_owned()),
            "draft-type" => Ok("type".to_owned()),
            "draft-broken" => Err(ServiceError::new("The draft could not be kept.")),
            _ => Ok(format!("kept-{draft_id}")),
        }
    }

    async fn workflow_delivery(&self, delivery_id: &str) -> Option<Value> {
        self.0.note(json!({ "call": "delivery", "deliveryId": delivery_id }));
        let status = self.0.deliveries.lock().expect("deliveries").get(delivery_id).cloned()?;
        let turn_id = (status == "completed").then(|| format!("turn-{delivery_id}"));
        Some(json!({ "status": status, "turnId": turn_id, "error": null }))
    }

    async fn turn_answer(&self, agent_id: &str, turn_id: &str) -> Result<Option<String>, ServiceError> {
        self.0.note(json!({ "call": "turnAnswer", "agentId": agent_id, "turnId": turn_id }));
        Ok(Some(format!("The answer of {turn_id}.")))
    }

    async fn enqueue_routine_handoff(&self, input: Value) -> Result<String, ServiceError> {
        self.0.note(json!({ "call": "sendHandoff", "input": input }));
        let mut handoffs = self.0.handoffs.lock().expect("handoffs");
        *handoffs += 1;
        Ok(format!("handoff-{handoffs}"))
    }

    async fn stop_workflow_delivery(&self, agent_id: &str, delivery_id: &str) -> Result<(), ServiceError> {
        self.0.note(json!({ "call": "stopDelivery", "agentId": agent_id, "deliveryId": delivery_id }));
        if agent_id == "agent-stuck" {
            return Err(ServiceError::new("The delivery could not be stopped."));
        }
        Ok(())
    }
}

struct Host(Arc<Seen>);

#[async_trait]
impl HostService for Host {
    async fn rotate_workflow_secret(&self, workflow_id: &str, node_id: &str) -> Result<Value, ServiceError> {
        self.0.note(json!({ "call": "rotateWorkflowSecret", "input": { "workflowId": workflow_id, "nodeId": node_id } }));
        if node_id == "gone" {
            return Err(ServiceError::new("The webhook trigger is gone."));
        }
        Ok(json!({ "secret": format!("secret-{node_id}") }))
    }
}

struct GitHub(Arc<Seen>);

#[async_trait]
impl WorkflowGitHub for GitHub {
    async fn catalog(&self) -> Outcome<Value> {
        self.0.note(json!({ "call": "githubCatalog" }));
        Ok(json!({
            "connected": true,
            "repositories": [{ "fullName": "octo/app", "private": false, "canWrite": true, "events": ["issues"] }],
        }))
    }

    async fn options(&self, repository: &str) -> Outcome<Value> {
        self.0.note(json!({ "call": "githubOptions", "repository": repository }));
        if repository == "octo/gone" {
            return Err(store_error("refused", "GitHub has no such repository."));
        }
        Ok(json!({ "labels": ["bug"], "assignees": [], "branches": ["main"] }))
    }

    fn watch(&self, repositories: Vec<String>) {
        self.0.note(json!({ "call": "watchGitHub", "repositories": repositories }));
    }
}

fn check(actual: &Value, expected: &Value, what: &str, ts: &mut Ids, rust: &mut Ids) {
    let actual = rust.canon(actual);
    let expected = ts.canon(expected);
    assert_eq!(actual, expected, "{what}");
}

/// What the services saw, in order. The notices are compared in their own order: the recorder runs the TypeScript
/// pass (`rustPlanner: null`), which sends a notice while it adds steps; the Rust engine plans the pass
/// (`advanceWithPlan`), which sends the notices after the plan's writes, so only their place among the events differs.
fn check_seen(actual: &Value, expected: &Value, at: &str, ts: &mut Ids, rust: &mut Ids) {
    let split = |value: &Value| -> (Value, Value) {
        let (notices, rest): (Vec<Value>, Vec<Value>) =
            value.as_array().cloned().unwrap_or_default().into_iter().partition(|entry| entry["call"] == "notify");
        (Value::Array(rest), Value::Array(notices))
    };
    let (actual_rest, actual_notices) = split(actual);
    let (expected_rest, expected_notices) = split(expected);
    check(&actual_rest, &expected_rest, &format!("what the services saw in {at}"), ts, rust);
    check(&actual_notices, &expected_notices, &format!("the notices of {at}"), ts, rust);
}

fn make(root: &std::path::Path, db: &Arc<MainDb>, services: &AppServices, seen: &Arc<Seen>) -> Arc<Workflows> {
    let workflows = Workflows::new(WorkflowsConfig {
        db: Database::new(Arc::clone(db), root.join("user-data"), Some("0.80.0".to_owned())),
        services: services.clone(),
        emit: Arc::new(|name, _| panic!("{name} was sent past the agent service")),
    });
    workflows.set_timezone(Arc::new(|| ZONE.to_owned()));
    workflows.set_github(Arc::new(GitHub(Arc::clone(seen))));
    // `notify(notice)`: the desktop notices of the engine.
    let notes = Arc::clone(seen);
    std::mem::forget(workflows.notices().subscribe(move |name, args| {
        if name == "notice" {
            notes.note(json!({ "call": "notify", "notice": args[0] }));
        }
    }));
    workflows
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_rust_workflow_channels_give_the_electron_answers() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/workflows/fixtures.json"))
        .expect("the fixtures (CODEBOT_WRITE_WORKFLOWS_FIXTURES=1 vitest run src/main/rust-bridge/workflows-parity.test.ts)");
    let fixture: Value = serde_json::from_str(&text).expect("the fixtures are JSON");
    let steps = fixture["steps"].as_array().expect("steps");
    let temp = tempfile::tempdir().expect("a temporary folder");
    let root = std::fs::canonicalize(temp.path()).expect("the real folder");
    let root_text = root.to_string_lossy().into_owned();
    std::fs::create_dir_all(root.join("user-data")).expect("the data folder");
    let db = Arc::new(MainDb::new(Some(root.join("user-data"))));
    db.call("db:init", &json!({ "userData": root.join("user-data"), "appVersion": "0.80.0" })).expect("db:init");
    workflows::set_test_ids(true);
    let services = AppServices::not_ready();
    let seen = Arc::new(Seen::default());
    services.install_agents(Arc::new(Agents(Arc::clone(&seen))));
    services.install_host(Arc::new(Host(Arc::clone(&seen))));
    let mut app = make(&root, &db, &services, &seen);
    let mut ts = Ids::new(&TS_ID);
    let mut rust = Ids::new(&RUST_ID);
    let mut calls = 0;
    for (index, step) in steps.iter().enumerate() {
        let at = format!("step {index}: {step}");
        match step["kind"].as_str().expect("a kind") {
            "clock" => {
                let now = parse_iso_millis(step["now"].as_str().expect("now")).expect("a time");
                set_test_now_millis(Some(now));
            }
            "write" => {
                let path = step["path"].as_str().expect("path").replace("<root>", &root_text);
                std::fs::write(path, step["text"].as_str().expect("text")).expect("write");
            }
            "sql" => {
                let params: Vec<rusqlite::types::Value> = step["params"]
                    .as_array()
                    .expect("params")
                    .iter()
                    .map(|param| sql_param(&rust_value(param, &ts, &rust, &root_text)))
                    .collect();
                db.with_db(|db| {
                    db.connection()
                        .execute(step["sql"].as_str().expect("sql"), rusqlite::params_from_iter(params))
                        .expect("seed")
                })
                .expect("the database is open");
            }
            "delivery" => {
                let id = step["deliveryId"].as_str().expect("delivery").to_owned();
                let mut deliveries = seen.deliveries.lock().expect("deliveries");
                match step["status"].as_str() {
                    Some(status) => deliveries.insert(id, status.to_owned()),
                    None => deliveries.remove(&id),
                };
            }
            "sweep" => {
                seen.take();
                app.sweep().await;
                let actual_seen = rooted(&Value::Array(seen.take()), &root_text);
                check_seen(&actual_seen, &step["seen"], &at, &mut ts, &mut rust);
            }
            "restart" => {
                app = make(&root, &db, &services, &seen);
            }
            "call" => {
                calls += 1;
                let channel = step["channel"].as_str().expect("channel");
                let payload = rust_value(step.get("payload").unwrap_or(&Value::Null), &ts, &rust, &root_text);
                seen.take();
                let outcome: Outcome<Value> = match workflows::check(channel, &payload) {
                    Ok(parsed) => workflows::answer(&app, channel, parsed).await,
                    Err(failure) => Err::<Value, Failure>(failure),
                };
                let actual = match outcome {
                    Ok(value) => json!({ "result": rooted(&value, &root_text) }),
                    Err(failure) => json!({ "error": {
                        "message": failure.message.replace(&root_text, "<root>"),
                        "reference": failure.reference,
                    } }),
                };
                let expected = match step.get("error") {
                    Some(error) => json!({ "error": error }),
                    None => json!({ "result": step.get("result").cloned().unwrap_or(Value::Null) }),
                };
                check(&actual, &expected, &at, &mut ts, &mut rust);
                let actual_seen = rooted(&Value::Array(seen.take()), &root_text);
                check_seen(&actual_seen, &step["seen"], &at, &mut ts, &mut rust);
            }
            "dump" => {
                for (table, expected) in step["tables"].as_object().expect("tables") {
                    let sql = DUMPS.iter().find(|(name, _)| name == table).expect("a known dump").1;
                    let actual = db.with_db(|db| rows(db.connection(), sql)).expect("the database is open");
                    let actual = rooted(&actual, &root_text);
                    check(&actual, expected, &format!("table {table} of {at}"), &mut ts, &mut rust);
                }
                for (path, expected) in step["files"].as_object().expect("files") {
                    let real = path.replace("<root>", &root_text);
                    let actual = std::fs::read_to_string(real).ok().map_or(Value::Null, |text| json!(text));
                    let actual = rooted(&actual, &root_text);
                    check(&actual, expected, &format!("file {path} of {at}"), &mut ts, &mut rust);
                }
            }
            other => panic!("unknown step {other}"),
        }
    }
    set_test_now_millis(None);
    assert!(calls > 100, "only {calls} calls were replayed");
}
