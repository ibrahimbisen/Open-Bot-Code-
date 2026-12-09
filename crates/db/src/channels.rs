//! Channels area (`db:channels.*`, switch `CODEBOT_RUST_DB_CHANNELS`): stores around channels and conversations that
//! run SQL through TypeScript today. Same row-level split as the workflow stores: TypeScript keeps the logic and
//! validation, Rust runs the SQL. Single statements are a named catalogue behind `db:channels.q` (`{op, args}`);
//! multi-step writes are their own endpoints.
//!
//! First store: `conversation-read-store.ts` (`projection_thread_reads` cursors over `projection_thread_messages`).
//! Channel deletion is the existing `db:routines.deleteChannel`.

use crate::mcp::row_json;
use crate::schema::{DbError, Result};
use crate::store::{CodeBotDb, EventInput};
use rusqlite::{params_from_iter, types::Value as Sql};
use serde_json::{Value, json};

const ORDERED: &str = "WITH ordered AS (
  SELECT created_at, ordinal, message_id, author, item_type, group_start, group_first, group_id, turn_rank
  FROM projection_thread_messages WHERE thread_id = ?
)";
const KEY: &str = "group_start, group_first, group_id, turn_rank, created_at, ordinal, message_id";
const KEY_DESC: &str = "group_start DESC, group_first DESC, group_id DESC, turn_rank DESC, created_at DESC, ordinal DESC, message_id DESC";

#[derive(Clone, Copy)]
enum Mode {
    All,
    Get,
}

/// `(mode, sql)`; `{filter}` is the unread filter TypeScript sends (a fixed expression built from constants).
fn statement(op: &str, filter: &str) -> Option<(Mode, String)> {
    Some(match op {
        "readStored" => (Mode::Get, "SELECT through_message_id FROM projection_thread_reads WHERE thread_id = ? AND member_id = ?".into()),
        "readOfMember" => (Mode::All, "SELECT thread_id, through_message_id FROM projection_thread_reads WHERE member_id = ?".into()),
        "readBaseline" => (Mode::Get, "SELECT through_message_id FROM projection_thread_read_baselines WHERE thread_id = ?".into()),
        "messageExists" => (Mode::Get, "SELECT 1 AS found FROM projection_thread_messages WHERE thread_id = ? AND message_id = ? LIMIT 1".into()),
        "orderKey" => (Mode::Get, format!("{ORDERED} SELECT {KEY} FROM ordered WHERE message_id = ?")),
        "isAfter" => (Mode::Get, format!("{ORDERED} SELECT 1 AS found FROM ordered WHERE message_id = ? AND ({KEY}) > (?, ?, ?, ?, ?, ?, ?)")),
        "messageBefore" => (Mode::Get, format!("{ORDERED} SELECT message_id FROM ordered WHERE ({KEY}) < (?, ?, ?, ?, ?, ?, ?) ORDER BY {KEY_DESC} LIMIT 1")),
        "latestMessage" => (Mode::Get, format!("{ORDERED} SELECT message_id FROM ordered ORDER BY {KEY_DESC} LIMIT 1")),
        "unreadFirst" => (Mode::Get, format!("{ORDERED} SELECT message_id, COUNT(*) OVER () AS unread_count FROM ordered WHERE 1 = 1  AND {filter} ORDER BY {KEY} LIMIT 1")),
        "unreadFirstAfter" => (Mode::Get, format!("{ORDERED} SELECT message_id, COUNT(*) OVER () AS unread_count FROM ordered WHERE 1 = 1 AND ({KEY}) > (?, ?, ?, ?, ?, ?, ?) AND {filter} ORDER BY {KEY} LIMIT 1")),
        _ => return None,
    })
}

fn arg(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::String(t) => Sql::Text(t.clone()),
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Number(n) if n.is_i64() => Sql::Integer(n.as_i64().unwrap_or(0)),
        Value::Number(n) => n.as_f64().map_or(Sql::Null, Sql::Real),
        other => Sql::Text(other.to_string()),
    }
}

fn str_of<'a>(input: &'a Value, key: &str) -> &'a str {
    input.get(key).and_then(Value::as_str).unwrap_or("")
}

pub fn call(db: &CodeBotDb, op: &str, input: &Value) -> Result<Value> {
    match op {
        "q" => {
            let name = str_of(input, "op");
            let (mode, sql) = statement(name, str_of(input, "filter")).ok_or_else(|| DbError::Message(format!("Unknown statement {name}")))?;
            let args: Vec<Sql> = input.get("args").and_then(Value::as_array).map(|a| a.iter().map(arg).collect()).unwrap_or_default();
            let mut prepared = db.connection().prepare(&sql)?;
            let rows = prepared.query_map(params_from_iter(args), row_json)?.collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(match mode {
                Mode::All => Value::Array(rows),
                Mode::Get => rows.into_iter().next().unwrap_or(Value::Null),
            })
        }
        // ConversationReadStore.#saveCursor: the event and the cursor upsert in one dispatch.
        "saveThreadRead" => {
            let thread = str_of(input, "threadId");
            let member = str_of(input, "memberId");
            let at = str_of(input, "updatedAt");
            let events = [EventInput {
                aggregate_type: "thread-read".into(),
                aggregate_id: format!("{thread}:{member}"),
                event_type: format!("thread-read.{}", str_of(input, "event")),
                payload_json: str_of(input, "payloadJson").into(),
                occurred_at: Some(at.into()),
            }];
            db.dispatch(str_of(input, "commandId"), &events, |db, _| {
                db.connection().execute(
                    "INSERT INTO projection_thread_reads (thread_id, member_id, through_message_id, updated_at) VALUES (?, ?, ?, ?)
                     ON CONFLICT(thread_id, member_id) DO UPDATE SET through_message_id = excluded.through_message_id, updated_at = excluded.updated_at",
                    rusqlite::params![thread, member, input.get("throughMessageId").and_then(Value::as_str), at],
                )?;
                Ok(Value::Null)
            })?;
            Ok(json!(null))
        }
        other => Err(DbError::Message(format!("Unknown method db:channels.{other}"))),
    }
}

pub const METHODS: &[&str] = &["q", "saveThreadRead"];
