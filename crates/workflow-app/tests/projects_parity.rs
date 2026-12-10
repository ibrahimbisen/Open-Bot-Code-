//! Replays `tests/projects/fixtures.json` (recorded from the Electron handlers by
//! `src/main/rust-bridge/projects-parity.test.ts`) through `codebot_workflow_app` on a fresh data folder, with the same
//! agent host double: every call must give the same result, or the same error text and reference, and send the same
//! project events (while it runs, and after it: `#settle`); agent events must send the same events; the table dumps,
//! the files and the agent host calls must match. Ids made up at run time (TypeScript's counters, Rust's v4 ids) are
//! compared by the order in which they first appear, and an id that a later payload names is given as the Rust id of
//! the same place. Paths are written `<root>` on both sides.
#![cfg(unix)]

use async_trait::async_trait;
use codebot_app_services::{AgentService, AppServices, HostService, ServiceError};
use codebot_db::endpoints::MainDb;
use codebot_db::schema::{parse_iso_millis, set_test_now_millis};
use codebot_workflow_app::{WorkflowApp, WorkflowAppConfig};
use regex::Regex;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

static TS_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"uuid-[0-9]{6}").expect("pattern"));
static RUST_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}").expect("pattern")
});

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

/// A payload of the fixture with the Rust ids of the places its TypeScript ids had, and the real folder for `<root>`.
fn rust_payload(value: &Value, ts: &Ids, rust: &Ids, root: &str) -> Value {
    match value {
        Value::String(text) => {
            let text = TS_ID.replace_all(text, |found: &regex::Captures<'_>| {
                let label = ts.labels.get(&found[0]).unwrap_or_else(|| panic!("{} was not seen before", &found[0]));
                rust.raw.get(label).cloned().unwrap_or_else(|| panic!("no Rust id for {label}"))
            });
            Value::String(text.replace("<root>", root))
        }
        Value::Array(items) => Value::Array(items.iter().map(|item| rust_payload(item, ts, rust, root)).collect()),
        Value::Object(map) => {
            Value::Object(map.iter().map(|(key, item)| (key.clone(), rust_payload(item, ts, rust, root))).collect())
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
    ("cb_projects", "SELECT * FROM cb_projects ORDER BY created_at, project_id"),
    ("cb_project_chats", "SELECT * FROM cb_project_chats ORDER BY thread_id"),
    (
        "orchestration_events",
        "SELECT event_id, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json FROM orchestration_events WHERE aggregate_type IN ('project', 'projects', 'project-chat') ORDER BY sequence",
    ),
    (
        "orchestration_command_receipts",
        "SELECT command_id, accepted_at, result_json FROM orchestration_command_receipts WHERE command_id IN (SELECT command_id FROM orchestration_events WHERE aggregate_type IN ('project', 'projects', 'project-chat')) ORDER BY rowid",
    ),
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

/// The state of the agent host double (the `AgentHost` class of the recorder).
#[derive(Default)]
struct HostState {
    agents: Vec<Value>,
    calls: Vec<Value>,
    tasks: HashMap<String, Vec<Value>>,
    attention: Vec<String>,
    unread: HashMap<String, u64>,
    next: u64,
    next_task: u64,
    sender: Option<Value>,
}

/// The agent service and host double: the rules of the recorder's `AgentHost`.
struct Double {
    root: PathBuf,
    db: Arc<MainDb>,
    services: AppServices,
    state: Mutex<HostState>,
}

impl Double {
    fn state(&self) -> std::sync::MutexGuard<'_, HostState> {
        self.state.lock().expect("the double")
    }

    fn record(&self, call: Value) {
        self.state().calls.push(call);
    }

    fn make(&self, input: &Value) -> Value {
        let mut state = self.state();
        state.next += 1;
        let workspace = self.root.join("agents").join(format!("agent-{}", state.next));
        std::fs::create_dir_all(&workspace).expect("the agent folder");
        let mut agent = json!({
            "id": format!("agent-{}", state.next),
            "name": input["name"],
            "title": input.get("role").cloned().unwrap_or(json!("")),
            "provider": input.get("provider").cloned().unwrap_or(json!("codex")),
            "model": input.get("model").cloned().unwrap_or(json!("model-1")),
            "reasoningEffort": input.get("reasoningEffort").cloned().unwrap_or(json!("medium")),
            "workspacePath": workspace.to_string_lossy(),
            "avatarSeed": "seed",
            "avatarHue": null,
            "avatarColor": null,
        });
        if let Some(project) = input.get("projectId") {
            agent["projectId"] = project.clone();
        }
        state.agents.push(agent.clone());
        agent
    }

    fn emit(&self, event: Value) {
        self.services.agent_events().publish("event", &json!([event]));
    }
}

/// The double as the app's agent service, through a handle (the app keeps the `Arc` of the installed service).
struct Agents(Arc<Double>);
struct Host(Arc<Double>);

#[async_trait]
impl AgentService for Agents {
    async fn list_agents(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(self.0.state().agents.clone())
    }

    fn agents_loaded(&self) -> bool {
        true
    }

    async fn shared_root(&self) -> Result<PathBuf, ServiceError> {
        Ok(self.0.root.join("CodeBot").join("Shared"))
    }

    async fn create_project_agent(&self, input: Value) -> Result<Value, ServiceError> {
        self.0.record(json!({ "call": "createProjectAgent", "input": input }));
        if input["name"] == "Refused" {
            return Err(ServiceError::new("The agent limit is reached."));
        }
        Ok(self.0.make(&input))
    }

    async fn update_agent(
        &self,
        input: Value,
        _initiating_agent_id: Option<&str>,
        _queue_while_busy: bool,
    ) -> Result<Value, ServiceError> {
        self.0.record(json!({ "call": "updateAgent", "input": input }));
        let mut state = self.0.state();
        let id = input["agentId"].as_str().unwrap_or_default().to_owned();
        let Some(agent) = state.agents.iter_mut().find(|agent| agent["id"] == id.as_str()) else {
            return Err(ServiceError::new(format!("Agent {id} was not found.")));
        };
        for (key, value) in input.as_object().expect("an update") {
            if key != "agentId" {
                agent[key] = value.clone();
            }
        }
        Ok(agent.clone())
    }

    async fn delete_agent(&self, agent_id: &str) -> Result<(), ServiceError> {
        self.0.record(json!({ "call": "deleteAgent", "agentId": agent_id }));
        self.0.state().agents.retain(|agent| agent["id"] != agent_id);
        Ok(())
    }

    async fn agent_project_changed(&self, agent_ids: Vec<String>) -> Result<(), ServiceError> {
        self.0.record(json!({ "call": "agentProjectChanged", "agentIds": agent_ids }));
        Ok(())
    }

    async fn start_task(&self, input: Value, sender: Value, _timezone: Option<&str>) -> Result<Value, ServiceError> {
        self.0.record(json!({ "call": "startTask", "input": input, "sender": sender }));
        if input["text"] == "refuse" {
            return Err(ServiceError::new("The agent is busy."));
        }
        let (task, tasks) = {
            let mut state = self.0.state();
            state.next_task += 1;
            let now = codebot_db::schema::now_iso();
            let text = input["text"].as_str().unwrap_or_default();
            let title: String = text.encode_utf16().take(40).collect::<Vec<u16>>().pipe_string();
            let task = json!({
                "id": format!("task-{}", state.next_task),
                "agentId": input["agentId"],
                "threadId": format!("thread-{}", state.next_task),
                "title": title,
                "state": "running",
                "hold": null,
                "closedAt": null,
                "routineId": null,
                "createdAt": now,
                "updatedAt": now,
            });
            let agent_id = input["agentId"].as_str().unwrap_or_default().to_owned();
            let tasks = state.tasks.entry(agent_id).or_default();
            tasks.push(task.clone());
            (task, tasks.clone())
        };
        let (thread, agent, id, title, now) = (
            task["threadId"].as_str().unwrap_or_default(),
            task["agentId"].as_str().unwrap_or_default(),
            task["id"].as_str().unwrap_or_default(),
            task["title"].as_str().unwrap_or_default(),
            task["createdAt"].as_str().unwrap_or_default(),
        );
        self.0
            .db
            .with_db(|db| {
                db.connection().execute(
                    "INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, ?, ?, NULL, ?, ?, 0)",
                    rusqlite::params![thread, agent, title, now, now],
                )?;
                db.connection().execute(
                    "INSERT INTO projection_agent_threads (thread_id, agent_id, legacy_task_id, origin, title, title_source, outcome, error, created_at, updated_at, archived_at, last_event_sequence) VALUES (?, ?, ?, 'user', ?, 'auto', NULL, NULL, ?, ?, NULL, 0)",
                    rusqlite::params![thread, agent, id, title, now, now],
                )
            })
            .expect("the database is open")
            .expect("the thread rows");
        self.0.emit(json!({ "type": "agent-tasks-changed", "snapshot": { "agentId": agent, "tasks": tasks } }));
        Ok(task)
    }

    async fn list_tasks(&self, agent_id: &str) -> Result<Value, ServiceError> {
        let tasks = self.0.state().tasks.get(agent_id).cloned().unwrap_or_default();
        Ok(json!({ "agentId": agent_id, "tasks": tasks }))
    }

    async fn close_task(&self, input: Value) -> Result<(), ServiceError> {
        self.0.record(json!({ "call": "closeTask", "input": input }));
        Ok(())
    }

    async fn reopen_task(&self, input: Value) -> Result<(), ServiceError> {
        self.0.record(json!({ "call": "reopenTask", "input": input }));
        Ok(())
    }

    async fn task_read_states(
        &self,
        member_id: &str,
        thread_ids: Vec<String>,
        _options: Value,
    ) -> Result<Map<String, Value>, ServiceError> {
        self.0.record(json!({ "call": "taskReadStates", "memberId": member_id, "threadIds": thread_ids }));
        let state = self.0.state();
        let mut states = Map::new();
        for thread in thread_ids {
            if let Some(count) = state.unread.get(&thread) {
                states.insert(thread.clone(), json!({ "threadId": thread, "memberId": member_id, "unreadCount": count }));
            }
        }
        Ok(states)
    }

    async fn attention_thread_ids(&self) -> Result<Vec<String>, ServiceError> {
        Ok(self.0.state().attention.clone())
    }

    async fn set_project_providers_on(&self, mut providers: Vec<String>) -> Result<(), ServiceError> {
        providers.sort();
        self.0.record(json!({ "call": "setProjectProvidersOn", "providers": providers }));
        Ok(())
    }

    async fn provider_globally_on(&self, provider: &str) -> Result<bool, ServiceError> {
        Ok(provider != "claude")
    }
}

#[async_trait]
impl HostService for Host {
    async fn conversation_sender(&self) -> Option<Value> {
        self.0.state().sender.clone()
    }
}

trait PipeString {
    fn pipe_string(self) -> String;
}

impl PipeString for Vec<u16> {
    fn pipe_string(self) -> String {
        String::from_utf16_lossy(&self)
    }
}

struct Replay {
    root: PathBuf,
    root_text: String,
    db: Arc<MainDb>,
    services: AppServices,
    double: Arc<Double>,
    app: Arc<WorkflowApp>,
    ts: Ids,
    rust: Ids,
}

impl Replay {
    fn app(root: &Path, db: &Arc<MainDb>, services: &AppServices) -> Arc<WorkflowApp> {
        let app = WorkflowApp::new(WorkflowAppConfig {
            user_data: root.join("user-data"),
            app_version: Some("0.80.0".to_owned()),
            db: Arc::clone(db),
            services: services.clone(),
            emit: Arc::new(|name, _| panic!("{name} was sent outside of a call or a wait")),
        });
        app.hold_wakes();
        app
    }

    fn events(&self, events: Vec<(&'static str, Value)>) -> Value {
        let list = events.into_iter().map(|(channel, payload)| json!({ "channel": channel, "payload": payload }));
        rooted(&Value::Array(list.collect()), &self.root_text)
    }

    fn check(&mut self, actual: &Value, expected: &Value, what: &str) {
        let actual = self.rust.canon(actual);
        let expected = self.ts.canon(expected);
        assert_eq!(actual, expected, "{what}");
    }

    fn joined(first: &Value, second: &Value) -> Value {
        let mut all = first.as_array().cloned().unwrap_or_default();
        all.extend(second.as_array().cloned().unwrap_or_default());
        Value::Array(all)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_rust_project_channels_give_the_electron_answers() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/projects/fixtures.json"))
        .expect("the fixtures (CODEBOT_WRITE_PROJECTS_FIXTURES=1 vitest run src/main/rust-bridge/projects-parity.test.ts)");
    let fixture: Value = serde_json::from_str(&text).expect("the fixtures are JSON");
    let steps = fixture["steps"].as_array().expect("steps");
    let temp = tempfile::tempdir().expect("a temporary folder");
    let root = std::fs::canonicalize(temp.path()).expect("the real folder");
    let root_text = root.to_string_lossy().into_owned();
    let db = Arc::new(MainDb::new(Some(root.join("user-data"))));
    db.call("db:init", &json!({ "userData": root.join("user-data"), "appVersion": "0.80.0" })).expect("db:init");
    let services = AppServices::not_ready();
    let double = Arc::new(Double {
        root: root.clone(),
        db: Arc::clone(&db),
        services: services.clone(),
        state: Mutex::default(),
    });
    services.install_agents(Arc::new(Agents(Arc::clone(&double))));
    services.install_host(Arc::new(Host(Arc::clone(&double))));
    let app = Replay::app(&root, &db, &services);
    let mut replay = Replay {
        root: root.clone(),
        root_text,
        db,
        services,
        double,
        app,
        ts: Ids::new(&TS_ID),
        rust: Ids::new(&RUST_ID),
    };
    let mut calls = 0;
    for (index, step) in steps.iter().enumerate() {
        let at = format!("step {index}: {step}");
        match step["kind"].as_str().expect("a kind") {
            "clock" => {
                let now = parse_iso_millis(step["now"].as_str().expect("now")).expect("a time");
                set_test_now_millis(Some(now));
            }
            "mkdir" => {
                let path = step["path"].as_str().expect("path").replace("<root>", &replay.root_text);
                std::fs::create_dir_all(path).expect("mkdir");
            }
            "write" => {
                let path = step["path"].as_str().expect("path").replace("<root>", &replay.root_text);
                std::fs::write(path, step["text"].as_str().expect("text")).expect("write");
            }
            "sql" => {
                let params: Vec<rusqlite::types::Value> =
                    step["params"].as_array().expect("params").iter().map(sql_param).collect();
                replay
                    .db
                    .with_db(|db| {
                        db.connection()
                            .execute(step["sql"].as_str().expect("sql"), rusqlite::params_from_iter(params))
                            .expect("seed")
                    })
                    .expect("the database is open");
            }
            "sender" => {
                replay.double.state().sender = step["sender"].as_object().map(|sender| Value::Object(sender.clone()));
            }
            "attention" => {
                replay.double.state().attention = serde_json::from_value(step["threadIds"].clone()).expect("ids");
            }
            "unread" => {
                let thread = step["threadId"].as_str().expect("thread").to_owned();
                replay.double.state().unread.insert(thread, step["count"].as_u64().expect("count"));
            }
            "taskState" => {
                let mut state = replay.double.state();
                let tasks = state.tasks.get_mut(step["agentId"].as_str().expect("agent")).expect("tasks");
                let task = tasks.iter_mut().find(|task| task["id"] == step["taskId"]).expect("a task");
                task["state"] = step["state"].clone();
                task["closedAt"] =
                    if step["closed"] == true { json!(codebot_db::schema::now_iso()) } else { Value::Null };
            }
            "makeAgent" => {
                replay.double.make(&step["input"]);
            }
            "dropAgent" => {
                let id = step["agentId"].clone();
                replay.double.state().agents.retain(|agent| agent["id"] != id);
            }
            "clearTasks" => {
                replay.double.state().tasks.insert(step["agentId"].as_str().expect("agent").to_owned(), Vec::new());
            }
            "restart" => {
                replay.app.stop();
                replay.app = Replay::app(&replay.root, &replay.db, &replay.services);
            }
            "start" => {
                let started = replay.app.start().await.expect("the projects start");
                let events = replay.events(started);
                let after = replay.app.handle_pending().await;
                let after = replay.events(after);
                replay.check(&events, &step["events"], &format!("events of {at}"));
                replay.check(&after, &step["after"], &format!("later events of {at}"));
            }
            "agentEvent" | "taskRead" => {
                let (name, args) = if step["kind"] == "agentEvent" {
                    ("event", json!([rust_payload(&step["event"], &replay.ts, &replay.rust, &replay.root_text)]))
                } else {
                    ("taskRead", json!([step["agentId"], step["taskId"], step["unreadCount"]]))
                };
                replay.services.agent_events().publish(name, &args);
                let events = replay.app.handle_pending().await;
                let events = replay.events(events);
                let expected = Replay::joined(&step["events"], &step["after"]);
                replay.check(&events, &expected, &format!("events of {at}"));
            }
            "call" => {
                calls += 1;
                let channel = step["channel"].as_str().expect("channel");
                let payload = rust_payload(step.get("payload").unwrap_or(&Value::Null), &replay.ts, &replay.rust, &replay.root_text);
                let (outcome, events) = replay.app.answer(channel, &payload).await;
                let actual = match outcome {
                    Ok(value) => json!({ "result": rooted(&value, &replay.root_text) }),
                    Err(failure) => json!({ "error": {
                        "message": failure.message.replace(&replay.root_text, "<root>"),
                        "reference": failure.reference,
                    } }),
                };
                let expected = match step.get("error") {
                    Some(error) => json!({ "error": error }),
                    None => json!({ "result": step.get("result").cloned().unwrap_or(Value::Null) }),
                };
                replay.check(&actual, &expected, &at);
                let events = replay.events(events);
                replay.check(&events, &step["events"], &format!("events of {at}"));
                let after = replay.app.handle_pending().await;
                let after = replay.events(after);
                replay.check(&after, &step["after"], &format!("later events of {at}"));
            }
            "dump" => {
                for (table, expected) in step["tables"].as_object().expect("tables") {
                    let sql = DUMPS.iter().find(|(name, _)| name == table).expect("a known dump").1;
                    let actual = replay.db.with_db(|db| rows(db.connection(), sql)).expect("the database is open");
                    let actual = rooted(&actual, &replay.root_text);
                    replay.check(&actual, expected, &format!("table {table} of {at}"));
                }
                for (path, expected) in step["files"].as_object().expect("files") {
                    let real = path.replace("<root>", &replay.root_text);
                    let actual = std::fs::read_to_string(real).ok().map_or(Value::Null, |text| json!(text));
                    let actual = rooted(&actual, &replay.root_text);
                    replay.check(&actual, expected, &format!("file {path} of {at}"));
                }
                let recorded = std::mem::take(&mut replay.double.state().calls);
                let actual = rooted(&Value::Array(recorded), &replay.root_text);
                replay.check(&actual, &step["calls"], &format!("agent host calls of {at}"));
            }
            other => panic!("unknown step {other}"),
        }
    }
    set_test_now_millis(None);
    assert!(calls > 120, "only {calls} calls were replayed");
}
