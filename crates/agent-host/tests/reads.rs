//! Replays `tests/fixtures/read-store-scenarios.json` (recorded from the TypeScript `ConversationReadStore` by
//! `tools/record-reads.ts`) on `codebot_agent_host::reads::read_store`, each scenario on a new database in a temporary
//! folder, and compares each step: the result or the error, the new events and receipts, and the read rows.
use codebot_agent_host::reads::read_store;
use codebot_agent_host::store::StoreDb;
use codebot_agent_host::store::agent::js_value;
use codebot_db::endpoints::MainDb;
use codebot_db::schema::DbError;
use codebot_db::store::CodeBotDb;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;

fn fixture() -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/read-store-scenarios.json");
    codebot_agent_host::files::js_json_parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The recorder's normalizer: each UUID is `<uuid:n>` in the order of first appearance, each ISO time is `<time>`.
struct Normalizer {
    ids: HashMap<String, usize>,
    uuid: Regex,
    time: Regex,
}

impl Normalizer {
    fn new() -> Self {
        Self {
            ids: HashMap::new(),
            uuid: Regex::new(r"(?i)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap(),
            time: Regex::new(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z").unwrap(),
        }
    }

    fn text(&mut self, value: &str) -> String {
        let mut out = String::new();
        let mut last = 0;
        for found in self.uuid.find_iter(value) {
            out.push_str(&value[last..found.start()]);
            let key = found.as_str().to_lowercase();
            let next = self.ids.len() + 1;
            let n = *self.ids.entry(key).or_insert(next);
            out.push_str(&format!("<uuid:{n}>"));
            last = found.end();
        }
        out.push_str(&value[last..]);
        self.time.replace_all(&out, "<time>").into_owned()
    }

    fn value(&mut self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.text(text)),
            Value::Array(items) => Value::Array(items.iter().map(|item| self.value(item)).collect()),
            Value::Object(fields) => {
                Value::Object(fields.iter().map(|(key, item)| (self.text(key), self.value(item))).collect())
            }
            other => other.clone(),
        }
    }
}

fn arg(args: &[Value], index: usize) -> &Value {
    args.get(index).unwrap_or(&Value::Null)
}

fn opt(args: &[Value], index: usize) -> Option<&str> {
    arg(args, index).as_str()
}

fn options(args: &[Value], index: usize) -> Value {
    args.get(index).filter(|value| !value.is_null()).cloned().unwrap_or_else(|| json!({}))
}

fn run_op(db: &CodeBotDb, op: &str, args: &[Value]) -> codebot_db::schema::Result<Value> {
    let text = |index: usize| arg(args, index).as_str().unwrap_or_default();
    match op {
        "sql" => {
            db.connection().execute_batch(text(0)).map_err(DbError::Sqlite)?;
            Ok(Value::Null)
        }
        "readStateForThread" => read_store::read_state_for_thread(db, text(0), opt(args, 1), &options(args, 2)),
        "markReadForThread" => read_store::mark_read_for_thread(db, text(0), opt(args, 1), opt(args, 2), &options(args, 3)),
        "markUnreadForThread" => {
            read_store::mark_unread_for_thread(db, text(0), opt(args, 1), opt(args, 2), &options(args, 3))
        }
        "adoptMemberState" => read_store::adopt_member_state(db, text(0), text(1)).map(|()| Value::Null),
        "listStates" => {
            let agents: Vec<(String, Option<String>)> = arg(args, 1)
                .as_array()
                .unwrap()
                .iter()
                .map(|agent| {
                    (agent["id"].as_str().unwrap().to_string(), agent["threadId"].as_str().map(str::to_string))
                })
                .collect();
            read_store::list_states(db, text(0), &agents, &options(args, 2))
        }
        "readState" => read_store::read_state_of_snapshot(db, text(0), arg(args, 1)),
        "markRead" => read_store::mark_read(db, text(0), arg(args, 1), opt(args, 2), &options(args, 3)),
        "markUnread" => read_store::mark_unread(db, text(0), arg(args, 1)),
        other => panic!("unknown op {other}"),
    }
}

/// The rows of `sql`, each as a list of its column values (in the column order).
fn rows(db: &CodeBotDb, sql: &str) -> Vec<Vec<Value>> {
    let mut statement = db.connection().prepare(sql).unwrap();
    let rows: Vec<Value> =
        statement.query_map([], codebot_db::mcp::row_json).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    rows.into_iter().map(|row| row.as_object().unwrap().values().cloned().collect()).collect()
}

fn parse(text: &Value) -> Value {
    text.as_str().map_or(Value::Null, |text| serde_json::from_str(text).unwrap())
}

#[test]
fn the_rust_read_store_replays_the_typescript_read_store() {
    let only = std::env::var("READ_SCENARIO").ok();
    let mut failures = Vec::new();
    let mut count = 0;
    for scenario in fixture()["scenarios"].as_array().unwrap() {
        let name = scenario["name"].as_str().unwrap();
        if only.as_deref().is_some_and(|only| only != name) {
            continue;
        }
        let folder = tempfile::tempdir().unwrap();
        let user_data = folder.path().join("userData");
        std::fs::create_dir_all(&user_data).unwrap();
        let store = StoreDb::new(Arc::new(MainDb::new(None)), &user_data, "0.0.0-test");
        let mut norm = Normalizer::new();
        let mut last_sequence = 0i64;
        let mut seen_receipts = std::collections::HashSet::new();
        let mut previous_reads = String::new();
        for (index, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
            count += 1;
            let op = step["op"].as_str().unwrap();
            let args = step.get("args").and_then(Value::as_array).cloned().unwrap_or_default();
            let mut entry = serde_json::Map::new();
            entry.insert("op".into(), json!(op));
            if step.get("args").is_some() {
                entry.insert("args".into(), Value::Array(args.clone()));
            }
            let outcome = store.with(|db| Ok(run_op(db, op, &args)));
            match outcome.and_then(|result| result.map_err(codebot_agent_host::store::db_failure)) {
                Ok(result) => {
                    entry.insert("result".into(), norm.value(&result));
                }
                Err(error) => {
                    entry.insert("error".into(), norm.value(&json!({ "message": error.message, "reference": error.reference })));
                }
            }
            let (events, receipts, reads) = store
                .with(|db| {
                    let events = rows(
                        db,
                        &format!("SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, payload_json FROM orchestration_events WHERE sequence > {last_sequence} ORDER BY sequence"),
                    );
                    let receipts = rows(db, "SELECT command_id, result_json FROM orchestration_command_receipts ORDER BY first_sequence, command_id");
                    let reads = rows(db, "SELECT thread_id, member_id, through_message_id, updated_at FROM projection_thread_reads ORDER BY thread_id, member_id");
                    Ok((events, receipts, reads))
                })
                .unwrap();
            if let Some(last) = events.last() {
                last_sequence = last[0].as_i64().unwrap();
            }
            let events: Vec<Value> =
                events.iter().map(|row| json!([row[1], row[2], row[3], row[4], parse(&row[5])])).collect();
            entry.insert("events".into(), norm.value(&Value::Array(events)));
            let receipts: Vec<Value> = receipts
                .into_iter()
                .filter(|row| seen_receipts.insert(row[0].as_str().unwrap_or_default().to_string()))
                .map(|row| json!([row[0], parse(&row[1])]))
                .collect();
            entry.insert("receipts".into(), norm.value(&Value::Array(receipts)));
            let raw = serde_json::to_string(&reads).unwrap();
            if raw != previous_reads {
                previous_reads = raw;
                let reads: Vec<Value> = reads.into_iter().map(Value::Array).collect();
                entry.insert("reads".into(), norm.value(&Value::Array(reads)));
            }
            let actual = js_value(Value::Object(entry)).to_string();
            let expected = js_value(step.clone()).to_string();
            if actual != expected {
                failures.push(format!("{name} step {index} ({op})\n  TypeScript: {expected}\n  Rust:       {actual}"));
            }
        }
    }
    assert!(count > 0, "no steps replayed");
    assert!(failures.is_empty(), "{} of {count} steps differ:\n{}", failures.len(), failures.join("\n"));
}
