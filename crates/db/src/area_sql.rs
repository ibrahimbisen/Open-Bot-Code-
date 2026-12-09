//! Helpers shared by the DB-B areas (browser, messaging, projects, routine extras, clients): parameter readers and the
//! positional-argument statement catalogue (`{ op, args }`) that `workflow_runs.rs` introduced. The SQL text of a
//! catalogue entry lives in Rust; TypeScript sends the entry name and the same positional arguments it binds on its own
//! connection, so the two paths run the same statement.

use crate::mcp::row_json;
use crate::schema::{DbError, Result};
use rusqlite::{Connection, params_from_iter, types::Value as Sql};
use serde_json::{Value, json};

pub fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

pub fn opt<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

pub fn int(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(Value::as_i64)
}

pub fn flag(value: &Value, key: &str) -> i64 {
    i64::from(value.get(key).and_then(Value::as_bool).unwrap_or(false))
}

/// One bound value the way `node:sqlite` binds it: whole numbers are integers, other numbers reals, booleans 0/1.
pub fn sql_arg(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::String(text) => Sql::Text(text.clone()),
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Number(n) if n.is_i64() => Sql::Integer(n.as_i64().unwrap_or(0)),
        Value::Number(n) => n.as_f64().map_or(Sql::Null, Sql::Real),
        other => Sql::Text(other.to_string()),
    }
}

pub fn sql_args(value: &Value) -> Vec<Sql> {
    value.get("args").and_then(Value::as_array).map(|a| a.iter().map(sql_arg).collect()).unwrap_or_default()
}

pub fn query(conn: &Connection, sql: &str, args: Vec<Sql>) -> Result<Vec<Value>> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map(params_from_iter(args), row_json)?.collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Every row as an array.
    All,
    /// The first row or null.
    Get,
    /// Statement that changes rows: the number of changes.
    Run,
}

/// Runs the catalogue entry `input.op` with `input.args`.
pub fn run_catalogue(conn: &Connection, catalogue: fn(&str) -> Option<(Mode, String)>, input: &Value) -> Result<Value> {
    let name = s(input, "op");
    let (mode, sql) = catalogue(name).ok_or_else(|| DbError::Message(format!("Unknown statement {name}")))?;
    let args = sql_args(input);
    match mode {
        Mode::All => Ok(Value::Array(query(conn, &sql, args)?)),
        Mode::Get => Ok(query(conn, &sql, args)?.into_iter().next().unwrap_or(Value::Null)),
        Mode::Run => Ok(json!(conn.execute(&sql, params_from_iter(args))?)),
    }
}

/// A new 32-character lowercase hex id (`randomBytes(16).toString("hex")`).
pub fn hex_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// `deleteAggregateHistory` for the ids of one aggregate type: their events and the receipts of those commands.
pub fn delete_aggregate_history(conn: &Connection, aggregate_type: &str, ids: &[String]) -> Result<()> {
    for id in ids {
        conn.execute(
            "DELETE FROM orchestration_command_receipts WHERE command_id IN (
               SELECT DISTINCT command_id FROM orchestration_events WHERE aggregate_type = ? AND aggregate_id = ?)",
            rusqlite::params![aggregate_type, id],
        )?;
        conn.execute(
            "DELETE FROM orchestration_events WHERE aggregate_type = ? AND aggregate_id = ?",
            rusqlite::params![aggregate_type, id],
        )?;
    }
    Ok(())
}

/// `deleteThreadAttachments`.
pub fn delete_thread_attachments(conn: &Connection, thread_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM projection_attachments WHERE owner_kind = 'thread-message' AND owner_id >= ? AND owner_id < ?",
        rusqlite::params![format!("{thread_id}:"), format!("{thread_id};")],
    )?;
    Ok(())
}
