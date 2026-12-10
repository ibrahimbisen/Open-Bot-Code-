//! Replays `tests/agent_groups/fixtures.json` (recorded from the Electron handlers by
//! `src/main/rust-bridge/agent-groups-parity.test.ts`) through `codebot_core::agent_groups` on a fresh data folder:
//! every call must give the same result, or the same error text and reference, and send the same `agent:event`
//! events; the table dumps must match. Ids made up at run time (TypeScript's counters, Rust's v4 ids) are compared by
//! the order in which they first appear, and an id that a later payload names is given as the Rust id of the same
//! place.
use codebot_core::agent_groups::{AgentGroups, Folders};
use codebot_core::app_prefs::AppPreferences;
use codebot_db::endpoints::MainDb;
use codebot_db::schema::{parse_iso_millis, set_test_now_millis};
use regex::Regex;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};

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
            Value::Object(map) => Value::Object(map.iter().map(|(key, item)| (key.clone(), self.canon(item))).collect()),
            Value::Number(number) => js_number(number.as_f64().unwrap_or(f64::NAN)),
            other => other.clone(),
        }
    }
}

/// The label number of `<id-N>`.
fn label_number(item: &Value) -> Option<u64> {
    let id = item.get("id").or_else(|| item.get("memoryId"))?;
    id.as_str()?.strip_prefix("<id-")?.strip_suffix('>')?.parse().ok()
}

/// Lists ordered by `updatedAt` and then by id (`ORDER BY updated_at DESC, memory_id`): the run-time ids of the two
/// sides sort differently (TypeScript's counters in creation order, Rust's v4 ids at random), so the items of one
/// `updatedAt` are put in label order (the creation order) on both sides. The order by `updatedAt` stays checked.
/// Lists without `updatedAt` (the selections, `ORDER BY memory_id`) are put in label order as a whole.
fn ties_in_label_order(value: Value) -> Value {
    match value {
        Value::Array(items) => {
            let mut items: Vec<Value> = items.into_iter().map(ties_in_label_order).collect();
            let mut start = 0;
            while start < items.len() {
                let key = items[start].get("updatedAt").cloned();
                let mut end = start + 1;
                while end < items.len() && items[end].get("updatedAt") == key.as_ref() {
                    end += 1;
                }
                if items[start..end].iter().all(|item| label_number(item).is_some()) {
                    items[start..end].sort_by_key(|item| label_number(item));
                }
                start = end;
            }
            Value::Array(items)
        }
        Value::Object(map) => Value::Object(map.into_iter().map(|(key, item)| (key, ties_in_label_order(item))).collect()),
        other => other,
    }
}

/// `usedBytes` of a memory selection counts the ids of the essential memories, and the run-time ids of the two sides
/// differ in length (`uuid-000002` and a v4 id): the expected count gets the difference of each essential memory.
fn id_lengths_in_used_bytes(expected: &mut Value, ts: &Ids, rust: &Ids) {
    let Some(result) = expected.get_mut("result") else { return };
    let (Some(used), Some(selections)) = (result.get("usedBytes").and_then(Value::as_i64), result.get("selections").and_then(Value::as_array))
    else {
        return;
    };
    let delta: i64 = selections
        .iter()
        .filter(|selection| selection["inclusion"] == "essential")
        .filter_map(|selection| {
            let label = selection["memoryId"].as_str()?;
            Some(rust.raw.get(label)?.len() as i64 - ts.raw.get(label)?.len() as i64)
        })
        .sum();
    result["usedBytes"] = json!(used + delta);
}

fn js_number(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() < 9.007_199_254_740_992e15 {
        json!(number as i64)
    } else {
        json!(number)
    }
}

/// A payload of the fixture with the Rust ids of the places its TypeScript ids had.
fn rust_payload(value: &Value, ts: &Ids, rust: &Ids) -> Value {
    match value {
        Value::String(text) => Value::String(
            TS_ID
                .replace_all(text, |found: &regex::Captures<'_>| {
                    let label = ts.labels.get(&found[0]).unwrap_or_else(|| panic!("{} was not seen before", &found[0]));
                    rust.raw.get(label).cloned().unwrap_or_else(|| panic!("no Rust id for {label}"))
                })
                .into_owned(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(|item| rust_payload(item, ts, rust)).collect()),
        Value::Object(map) => {
            Value::Object(map.iter().map(|(key, item)| (key.clone(), rust_payload(item, ts, rust))).collect())
        }
        other => other.clone(),
    }
}

/// The events of one command (`clear` forgets several memories in one command) come in the order of `list`, which
/// breaks `updated_at` ties by the memory id: counters in TypeScript, random v4 ids in Rust. The rows of one command
/// are put in label order (the creation order) on both sides; the `sequence` numbers and event ids stay where they were.
fn command_rows_in_label_order(value: Value) -> Value {
    let Value::Array(mut rows) = value else { return value };
    let mut start = 0;
    while start < rows.len() {
        let command = rows[start].get("command_id").cloned();
        let mut end = start + 1;
        while end < rows.len() && command.is_some() && rows[end].get("command_id") == command.as_ref() {
            end += 1;
        }
        let label = |row: &Value| {
            row.get("aggregate_id")?.as_str()?.strip_prefix("<id-")?.strip_suffix('>')?.parse::<u64>().ok()
        };
        if end - start > 1 && rows[start..end].iter().all(|row| label(row).is_some()) {
            let places: Vec<(Value, Value)> =
                rows[start..end].iter().map(|row| (row["sequence"].clone(), row["event_id"].clone())).collect();
            rows[start..end].sort_by_key(|row| label(row));
            for (row, (sequence, event_id)) in rows[start..end].iter_mut().zip(places) {
                row["sequence"] = sequence;
                row["event_id"] = event_id;
            }
        }
        start = end;
    }
    Value::Array(rows)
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
    ("projection_agent_memories", "SELECT * FROM projection_agent_memories ORDER BY agent_id, created_at, rowid"),
    ("agent_memory_selections", "SELECT * FROM agent_memory_selections ORDER BY rowid"),
    (
        "projection_channel_memories",
        "SELECT * FROM projection_channel_memories ORDER BY channel_id, created_at, rowid",
    ),
    (
        "orchestration_events",
        "SELECT * FROM orchestration_events WHERE aggregate_type IN ('agent-memory', 'channel-memory') ORDER BY sequence",
    ),
    ("orchestration_command_receipts", "SELECT * FROM orchestration_command_receipts ORDER BY rowid"),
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

#[test]
fn the_rust_channels_give_the_electron_answers() {
    let fixture: Value =
        serde_json::from_str(include_str!("agent_groups/fixtures.json")).expect("the fixtures are JSON");
    let steps = fixture["steps"].as_array().expect("steps");
    let root = tempfile::tempdir().expect("a temporary folder");
    let user_data = root.path().join("user-data");
    let shared_root = root.path().join("CodeBot").join("Shared");
    let db = Arc::new(MainDb::new(Some(user_data.clone())));
    let preferences = AppPreferences::new(user_data);
    let groups = AgentGroups::new(
        Folders { db: Arc::clone(&db), shared_root: shared_root.clone() },
        Some(Arc::clone(&preferences.agent_memory_limit)),
    );
    groups.open(Some("0.80.0"));
    let mut ts = Ids::new(&TS_ID);
    let mut rust = Ids::new(&RUST_ID);
    let mut calls = 0;
    for (index, step) in steps.iter().enumerate() {
        let at = || format!("step {index}: {step}");
        match step["kind"].as_str().expect("a kind") {
            "clock" => {
                let now = parse_iso_millis(step["now"].as_str().expect("now")).expect("a time");
                set_test_now_millis(Some(now));
            }
            "sql" => {
                let params: Vec<rusqlite::types::Value> =
                    step["params"].as_array().expect("params").iter().map(sql_param).collect();
                db.with_db(|db| {
                    db.connection()
                        .execute(step["sql"].as_str().expect("sql"), rusqlite::params_from_iter(params))
                        .expect("seed")
                })
                .expect("the database is open");
            }
            "agentSql" => {
                std::fs::create_dir_all(shared_root.join("Data")).expect("the Data folder");
                let connection = rusqlite::Connection::open(shared_root.join("Data").join("agent-data.db")).expect("open");
                connection.execute_batch(step["sql"].as_str().expect("sql")).expect("seed the shared tables");
            }
            "memoryLimit" => {
                preferences.agent_memory_limit.set_blocking(json!({ "limit": step["limit"] })).expect("the limit");
            }
            "call" => {
                calls += 1;
                let channel = step["channel"].as_str().expect("channel");
                let payload = rust_payload(step.get("payload").unwrap_or(&Value::Null), &ts, &rust);
                let outcome = groups.answer(channel, &payload).unwrap_or_else(|| panic!("{channel} is not answered"));
                let (actual, actual_events) = match outcome {
                    Ok(answer) => (
                        json!({ "result": answer.value }),
                        answer.events.into_iter().map(|(channel, payload)| json!({ "channel": channel, "payload": payload })).collect(),
                    ),
                    Err(failure) => {
                        (json!({ "error": { "message": failure.message, "reference": failure.reference } }), Vec::new())
                    }
                };
                let expected = match step.get("error") {
                    Some(error) => json!({ "error": error }),
                    None => json!({ "result": step.get("result").cloned().unwrap_or(Value::Null) }),
                };
                let (actual, mut expected) = (ties_in_label_order(rust.canon(&actual)), ties_in_label_order(ts.canon(&expected)));
                id_lengths_in_used_bytes(&mut expected, &ts, &rust);
                assert_eq!(actual, expected, "{}", at());
                assert_eq!(rust.canon(&Value::Array(actual_events)), ts.canon(&step["events"]), "events of {}", at());
            }
            "dump" => {
                let tables = step["tables"].as_object().expect("tables");
                for (table, expected) in tables {
                    let actual = if table == "codebot_metadata" {
                        let path = shared_root.join("Data").join("agent-data.db");
                        let connection = rusqlite::Connection::open_with_flags(
                            Path::new(&path),
                            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                        )
                        .expect("open the shared tables");
                        rows(&connection, "SELECT table_name, owner_agent_id FROM codebot_metadata ORDER BY table_name")
                    } else {
                        let sql = DUMPS.iter().find(|(name, _)| name == table).expect("a known dump").1;
                        db.with_db(|db| rows(db.connection(), sql)).expect("the database is open")
                    };
                    let (actual, expected) = (command_rows_in_label_order(rust.canon(&actual)), command_rows_in_label_order(ts.canon(expected)));
                    assert_eq!(actual, expected, "table {table} of {}", at());
                }
            }
            other => panic!("unknown step {other}"),
        }
    }
    set_test_now_millis(None);
    assert!(calls > 150, "only {calls} calls were replayed");
}
