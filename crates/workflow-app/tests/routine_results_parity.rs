//! Replays the routine result fixtures of the Electron app (`src/main/rust-bridge/routine-results-parity.test.ts`)
//! against the Rust service and its links of the app (`AppLinks`: the messaging connections in the database, an
//! outbound double with the recorder's answers, and an agent service double for the mailbox, the turn answers and the
//! `routines-changed` events), and a remote servers double (capabilities, and the scripted answers of `request`, with
//! the default decoding of `RemoteServers::request_decoded`). Every step must give the same answer or error (text and
//! reference), the same changed agents (in order), the same posts, the same remote requests, and the same tables.
#![cfg(unix)]

use async_trait::async_trait;
use codebot_app_services::{AgentService, AppServices, RemoteRequestInit, RemoteServers, ServiceError};
use codebot_db::endpoints::MainDb;
use codebot_db::schema::{parse_iso_millis, set_test_now_millis};
use codebot_workflow_app::db::Database;
use codebot_workflow_app::routine_results::links::{AppLinks, Outbound};
use codebot_workflow_app::routine_results::{self, Posted, RoutineResults};
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

fn fixtures() -> Value {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/routine_results/fixtures.json"))
        .expect("the fixtures (CODEBOT_WRITE_ROUTINE_RESULTS_FIXTURES=1 vitest run src/main/rust-bridge/routine-results-parity.test.ts)");
    serde_json::from_str(&text).expect("the fixtures are JSON")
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

/// The recorder's doubles: the mailbox, the turn answers, the changed agents, the outbound and its posts.
#[derive(Default)]
struct State {
    turns: HashMap<String, Value>,
    answers: HashMap<String, Value>,
    changed: Vec<String>,
    posts: Vec<Value>,
    places: Option<Value>,
    answers_of_posts: VecDeque<String>,
    capabilities: Value,
    remote_answers: VecDeque<Value>,
    requests: Vec<Value>,
}

#[derive(Clone, Default)]
struct Doubles(Arc<Mutex<State>>);

struct Agents(Doubles);

#[async_trait]
impl AgentService for Agents {
    async fn routine_run_turns(&self, delivery_id: &str) -> Result<Option<Value>, ServiceError> {
        Ok(self.0.0.lock().unwrap().turns.get(delivery_id).filter(|turns| !turns.is_null()).cloned())
    }

    async fn turn_answer(&self, agent_id: &str, turn_id: &str) -> Result<Option<String>, ServiceError> {
        let state = self.0.0.lock().unwrap();
        Ok(state.answers.get(&format!("{agent_id}:{turn_id}")).and_then(Value::as_str).map(str::to_owned))
    }

    fn emit_event(&self, event: Value, member_id: Option<&str>) -> bool {
        assert_eq!(member_id, None);
        assert_eq!(event["type"], "routines-changed");
        self.0.0.lock().unwrap().changed.push(event["agentId"].as_str().unwrap().to_owned());
        true
    }
}

struct Servers(Doubles);

#[async_trait]
impl RemoteServers for Servers {
    async fn supports_capability(&self, server_id: &str, capability: &str) -> bool {
        let state = self.0.0.lock().unwrap();
        state.capabilities[server_id].as_array().is_some_and(|list| list.iter().any(|known| known == capability))
    }

    async fn request(&self, server_id: &str, path: &str, init: RemoteRequestInit) -> Result<Value, ServiceError> {
        let mut state = self.0.0.lock().unwrap();
        state.requests.push(json!({ "serverId": server_id, "path": path, "method": init.method, "body": init.body }));
        Ok(state.remote_answers.pop_front().unwrap_or(Value::Null))
    }
}

struct TestOutbound(Doubles);

impl Outbound for TestOutbound {
    fn places(&self, connection_id: &str) -> Result<Vec<(String, String)>, String> {
        let state = self.0.0.lock().unwrap();
        let places = state.places.as_ref().map(|places| places[connection_id].clone()).unwrap_or(Value::Null);
        match places.as_array() {
            Some(list) => Ok(list
                .iter()
                .map(|place| (place["id"].as_str().unwrap().to_owned(), place["name"].as_str().unwrap().to_owned()))
                .collect()),
            None => Err("x".to_owned()),
        }
    }

    fn post(&self, connection_id: &str, place_id: &str, markdown: &str) -> Posted {
        let answer = {
            let mut state = self.0.0.lock().unwrap();
            state.posts.push(json!({ "connectionId": connection_id, "placeId": place_id, "markdown": markdown }));
            state.answers_of_posts.pop_front().unwrap_or_else(|| "posted".to_owned())
        };
        match answer.as_str() {
            "posted" => Posted::Posted,
            "die" => panic!("The messaging service stopped."),
            other => Posted::Failed(other.to_owned()),
        }
    }
}

struct Replay {
    db: Arc<MainDb>,
    database: Database,
    services: AppServices,
    doubles: Doubles,
    links: Arc<AppLinks>,
    results: Arc<RoutineResults>,
}

impl Replay {
    /// The step with the effects since the last step: `changed`, `posts`, `requests`.
    fn effects(&self, mut step: Value) -> Value {
        let mut state = self.doubles.0.lock().unwrap();
        step["changed"] = json!(std::mem::take(&mut state.changed));
        step["posts"] = json!(std::mem::take(&mut state.posts));
        step["requests"] = json!(std::mem::take(&mut state.requests));
        step
    }

    async fn call(&self, channel: &str, payload: &Value) -> Value {
        let answer = match routine_results::route(channel, payload) {
            Ok((Some(server_id), input)) => {
                let servers = self.services.servers();
                routine_results::remote(&*servers, &server_id, channel, &input).await
            }
            Ok((None, input)) => {
                let results = Arc::clone(&self.results);
                let channel = channel.to_owned();
                tokio::task::spawn_blocking(move || routine_results::run(&results, &channel, &input)).await.unwrap()
            }
            Err(failure) => Err(failure),
        };
        self.results.settled().await;
        let step = match answer {
            Ok(result) => json!({ "kind": "call", "channel": channel, "payload": payload, "result": result }),
            Err(failure) => json!({ "kind": "call", "channel": channel, "payload": payload,
                "error": { "message": failure.message, "reference": failure.reference } }),
        };
        self.effects(step)
    }

    fn dump(&self) -> Value {
        self.db
            .with_db(|db| {
                json!({
                    "routine_result_destinations": rows(db.connection(), "SELECT * FROM routine_result_destinations ORDER BY routine_id"),
                    "routine_result_deliveries": rows(db.connection(), "SELECT * FROM routine_result_deliveries ORDER BY run_id"),
                })
            })
            .expect("the database is open")
    }
}

/// The recorder's `changed` is a list per call of `changed(agentIds)`; the app sends one event per agent.
fn flat_changed(step: &Value) -> Value {
    Value::Array(step["changed"].as_array().unwrap().iter().flat_map(|list| list.as_array().unwrap().clone()).collect())
}

fn expected(step: &Value) -> Value {
    let mut step = step.clone();
    if step.get("changed").is_some() {
        step["changed"] = flat_changed(&step);
    }
    step
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn routine_results_answer_as_electron() {
    let fixture = fixtures();
    let folder = tempfile::tempdir().unwrap();
    let user_data = folder.path().canonicalize().unwrap().join("user-data");
    let db = Arc::new(MainDb::new(Some(user_data.clone())));
    db.call("db:init", &json!({ "userData": user_data, "appVersion": "0.80.0" })).expect("db:init");
    let services = AppServices::not_ready();
    let doubles = Doubles::default();
    services.install_agents(Arc::new(Agents(doubles.clone())));
    services.install_servers(Arc::new(Servers(doubles.clone())));
    let database = Database::new(Arc::clone(&db), user_data, Some("0.80.0".to_owned()));
    let links = Arc::new(AppLinks::new(database.clone(), services.clone(), Arc::new(|event, payload| {
        panic!("no app event while the agent service answers: {event} {payload}")
    })));
    let results = RoutineResults::new(database.clone(), Arc::clone(&links) as _);
    let mut replay = Replay { db, database, services, doubles, links, results };
    let mut checked = 0;
    for step in fixture["steps"].as_array().expect("steps") {
        let made = match step["kind"].as_str().unwrap() {
            "clock" => {
                set_test_now_millis(Some(parse_iso_millis(step["now"].as_str().unwrap()).unwrap()));
                step.clone()
            }
            "sql" => {
                let params: Vec<rusqlite::types::Value> = step["params"].as_array().unwrap().iter().map(sql_param).collect();
                replay
                    .db
                    .with_db(|db| {
                        db.connection().execute(step["sql"].as_str().unwrap(), rusqlite::params_from_iter(params)).expect("seed")
                    })
                    .expect("the database is open");
                step.clone()
            }
            "turns" => {
                let key = step["deliveryId"].as_str().unwrap().to_owned();
                replay.doubles.0.lock().unwrap().turns.insert(key, step["value"].clone());
                step.clone()
            }
            "answer" => {
                let key = format!("{}:{}", step["agentId"].as_str().unwrap(), step["turnId"].as_str().unwrap());
                replay.doubles.0.lock().unwrap().answers.insert(key, step["text"].clone());
                step.clone()
            }
            "remote" => {
                let remote = &step["remote"];
                let mut state = replay.doubles.0.lock().unwrap();
                state.capabilities = remote["capabilities"].clone();
                state.remote_answers = remote["answers"].as_array().unwrap().iter().cloned().collect();
                drop(state);
                step.clone()
            }
            "outbound" => {
                let outbound = &step["outbound"];
                if outbound.is_null() {
                    replay.links.set_outbound(None);
                    replay.doubles.0.lock().unwrap().places = None;
                } else {
                    let mut state = replay.doubles.0.lock().unwrap();
                    state.places = Some(outbound["places"].clone());
                    state.answers_of_posts =
                        outbound["answers"].as_array().unwrap().iter().map(|answer| answer.as_str().unwrap().to_owned()).collect();
                    drop(state);
                    replay.links.set_outbound(Some(Arc::new(TestOutbound(replay.doubles.clone()))));
                }
                step.clone()
            }
            "call" => replay.call(step["channel"].as_str().unwrap(), &step["payload"]).await,
            "sweep" => {
                let results = Arc::clone(&replay.results);
                tokio::task::spawn_blocking(move || results.sweep_now()).await.unwrap();
                replay.results.settled().await;
                replay.effects(json!({ "kind": "sweep" }))
            }
            "notice" => {
                replay.results.notice(&step["event"]);
                replay.results.settled().await;
                replay.effects(json!({ "kind": "notice", "event": step["event"] }))
            }
            "recover" => {
                let results = Arc::clone(&replay.results);
                tokio::task::spawn_blocking(move || results.recover()).await.unwrap();
                replay.results.settled().await;
                replay.effects(json!({ "kind": "recover" }))
            }
            "restart" => {
                replay.results.close();
                replay.results = RoutineResults::new(replay.database.clone(), Arc::clone(&replay.links) as _);
                step.clone()
            }
            "dump" => json!({ "kind": "dump", "tables": replay.dump() }),
            other => panic!("unknown step {other}"),
        };
        assert_eq!(made, expected(step), "step {checked}");
        checked += 1;
    }
    replay.results.close();
    set_test_now_millis(None);
    assert!(checked > 80, "only {checked} steps were replayed");
}
