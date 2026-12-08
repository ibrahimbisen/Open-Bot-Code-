//! Replays the scripts recorded from the TypeScript code (`src/main/rust-bridge/db-slices-parity.test.ts`) through the
//! `db:*` endpoint layer on fresh temp databases: seed SQL, then calls, then table dumps. Results and dumps must equal
//! what TypeScript produced. Regenerate: `CODEBOT_DB_WRITE_SLICE_FIXTURES=1 node node_modules/vitest/vitest.mjs run
//! src/main/rust-bridge/db-slices-parity.test.ts`.

use codebot_db::endpoints::MainDb;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w))),
        _ => a == b,
    }
}

fn sql_params(params: &[Value]) -> Vec<rusqlite::types::Value> {
    params
        .iter()
        .map(|p| match p {
            Value::Null => rusqlite::types::Value::Null,
            Value::String(s) => rusqlite::types::Value::Text(s.clone()),
            Value::Number(n) if n.is_i64() => rusqlite::types::Value::Integer(n.as_i64().unwrap()),
            other => panic!("unsupported SQL parameter {other}"),
        })
        .collect()
}

fn dump(db: &codebot_db::store::CodeBotDb, tables: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    for (table, _) in tables {
        // The fixture holds the TS query results; the same query text lives in the TS test, so the Rust side
        // selects the columns that appear in the first recorded row (or all columns when the table is empty).
        let expected = tables[table].as_array().unwrap();
        let columns: Vec<String> = match expected.first() {
            Some(row) => row.as_object().unwrap().keys().cloned().collect(),
            None => Vec::new(),
        };
        if columns.is_empty() {
            let count: i64 = db.connection().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap();
            out.insert(table.clone(), if count == 0 { json!([]) } else { json!(["unexpected rows"]) });
            continue;
        }
        let order = match table.as_str() {
            "projection_agents" => "agent_id",
            "projection_threads" => "thread_id",
            "orchestration_events" => "sequence",
            "orchestration_command_receipts" => "command_id",
            "agent_usage_activity" => "agent_id, activity_id",
            "agent_usage_skill_loads" => "agent_id, load_id",
            other => panic!("no order for {other}"),
        };
        let sql = format!("SELECT {} FROM {table} ORDER BY {order}", columns.join(", "));
        let mut statement = db.connection().prepare(&sql).unwrap();
        let rows: Vec<Value> = statement
            .query_map([], |row| {
                let mut map = Map::new();
                for (index, name) in columns.iter().enumerate() {
                    let value = match row.get_ref(index)? {
                        ValueRef::Null => Value::Null,
                        ValueRef::Integer(i) => json!(i),
                        ValueRef::Real(f) => json!(f),
                        ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                        ValueRef::Blob(_) => json!("<blob>"),
                    };
                    map.insert(name.clone(), value);
                }
                Ok(Value::Object(map))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        out.insert(table.clone(), Value::Array(rows));
    }
    Value::Object(out)
}

fn replay(scenario: &Value) {
    let name = scenario["name"].as_str().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let main = MainDb::new(Some(dir.path().to_path_buf()));
    main.call("db:init", &json!({})).unwrap();
    for (index, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
        let at = format!("{name} step {index}");
        match step["kind"].as_str().unwrap() {
            "sql" => {
                let params = sql_params(step["params"].as_array().unwrap());
                let sql = step["sql"].as_str().unwrap();
                main.with_db(|db| db.connection().execute(sql, rusqlite::params_from_iter(params)).unwrap()).unwrap();
            }
            "call" => {
                let method = step["method"].as_str().unwrap();
                let actual = match main.call(method, &step["params"]) {
                    Ok(value) => value,
                    Err(error) => {
                        let mut map = Map::new();
                        map.insert("error".into(), json!(error.message));
                        if let Some(reason) = error.reason {
                            map.insert("code".into(), json!(reason));
                        }
                        Value::Object(map)
                    }
                };
                assert!(same(&actual, &step["result"]), "{at} {method}\n rust: {actual}\n   ts: {}", step["result"]);
            }
            "dump" => {
                let tables = step["tables"].as_object().unwrap();
                let actual = main.with_db(|db| dump(db, tables)).unwrap();
                assert!(same(&actual, &step["tables"]), "{at} dump\n rust: {actual}\n   ts: {}", step["tables"]);
            }
            other => panic!("unknown step {other}"),
        }
    }
}

fn scenarios() -> Vec<Value> {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/slices/fixtures.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn run(name: &str) {
    let all = scenarios();
    replay(all.iter().find(|s| s["name"] == name).expect("scenario"));
}

#[test]
fn memory_search_and_paging_match_typescript() {
    run("memory");
}

#[test]
fn roster_matches_typescript() {
    run("roster");
}

#[test]
fn usage_matches_typescript() {
    run("usage");
}
