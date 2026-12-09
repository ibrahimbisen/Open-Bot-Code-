//! Mailbox area (`db:mailbox.*`, switch `CODEBOT_RUST_DB_MAILBOX`): the SQL that sits next to the mailbox. The mailbox
//! state machine itself (`mailbox-store.ts`) holds no SQL: it keeps `StoredState` in memory and saves it through
//! `db:threads.mailbox.*` (`mailbox_projection.rs`). What is left on TypeScript connections are single read
//! statements of the history transfer, the provider history import and the Claude session resume. They are a named
//! catalogue behind `db:mailbox.q` (`{op, args}`), the same row-level split as `db:channels.q`: TypeScript keeps the
//! logic and decoding, Rust runs the statement.

use crate::mcp::row_json;
use crate::schema::{DbError, Result};
use crate::store::CodeBotDb;
use rusqlite::{params_from_iter, types::Value as Sql};
use serde_json::Value;

#[derive(Clone, Copy)]
enum Mode {
    All,
    Get,
}

fn marks(count: usize) -> String {
    vec!["?"; count].join(", ")
}

/// `(mode, sql)`; `argc` sizes the `IN (...)` list of `storedTurnMessages` (thread id first).
fn statement(op: &str, argc: usize) -> Option<(Mode, String)> {
    Some(match op {
        // agent-history-transfer.ts `#messages`
        "threadMessages" => (
            Mode::All,
            "SELECT message_json FROM projection_thread_messages WHERE thread_id = ? ORDER BY ordinal, message_id".into(),
        ),
        // claude-session-resume.ts `#chatsOfSessions`
        "chatsOfSessions" => (
            Mode::All,
            "SELECT session.external_session_id AS session_id, session.thread_id AS thread_id
           FROM projection_provider_sessions session
           JOIN projection_threads thread ON thread.thread_id = session.thread_id
           WHERE thread.agent_id = ? AND session.provider = ? AND session.state = 'active'"
                .into(),
        ),
        // provider-history-persistence.ts `findSession`
        "historyImportSession" => (
            Mode::Get,
            "SELECT session_id, state, thread_id
         FROM provider_history_imports
         WHERE provider = ? AND external_session_id = ?
         ORDER BY updated_at DESC LIMIT 1"
                .into(),
        ),
        // provider-history-persistence.ts `findProviderSession`
        "providerSession" => (
            Mode::Get,
            "SELECT id, thread_id
         FROM projection_provider_sessions
         WHERE provider = ? AND external_session_id = ?
         ORDER BY updated_at DESC LIMIT 1"
                .into(),
        ),
        // provider-history-import.ts `importResumeKey`
        "turnWaiting" => (
            Mode::Get,
            "SELECT 1 AS waiting FROM provider_history_turns
         WHERE session_id = ? AND imported = 0 AND complete = 1 LIMIT 1"
                .into(),
        ),
        // provider-history-import.ts `storedTurnReport`
        "storedTurnReport" => (
            Mode::Get,
            "SELECT 1 AS found FROM projection_thread_messages
       WHERE thread_id = ? AND turn_id = ? AND author = 'assistant'
         AND (item_type = 'question_prompt' OR json_array_length(message_json, '$.attachments') > 0)
       LIMIT 1"
                .into(),
        ),
        // provider-history-import.ts `storedPromptTurnId`
        "storedPromptTurnId" => (
            Mode::Get,
            "SELECT turn_id FROM projection_thread_messages
         WHERE thread_id = ? AND message_id = ? AND author <> 'assistant' AND turn_id IS NOT NULL
         LIMIT 1"
                .into(),
        ),
        // provider-history-import.ts `readStoredTurnMessages`, first statement
        "narrationIdentity" => (
            Mode::All,
            "SELECT message_id FROM projection_thread_messages
       WHERE thread_id = ? AND turn_id = ?
         AND substr(message_id, 1, ?) = ?
       LIMIT 1"
                .into(),
        ),
        // provider-history-import.ts `readStoredTurnMessages`, second statement (args: thread id, then message ids)
        "storedTurnMessages" => (
            Mode::All,
            format!(
                "SELECT message_json FROM projection_thread_messages
       WHERE thread_id = ? AND message_id IN ({})",
                marks(argc.saturating_sub(1))
            ),
        ),
        _ => return None,
    })
}

fn arg(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Sql::Integer(i),
            None => Sql::Real(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => Sql::Text(s.clone()),
        other => Sql::Text(other.to_string()),
    }
}

pub fn call(db: &CodeBotDb, op: &str, input: &Value) -> Result<Value> {
    match op {
        "q" => {
            let name = input.get("op").and_then(Value::as_str).unwrap_or("");
            let args: Vec<Sql> = input
                .get("args")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(arg).collect())
                .unwrap_or_default();
            let (mode, sql) = statement(name, args.len())
                .ok_or_else(|| DbError::Message(format!("Unknown statement {name}")))?;
            let mut prepared = db.connection().prepare(&sql)?;
            let rows = prepared
                .query_map(params_from_iter(args), row_json)?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(match mode {
                Mode::All => Value::Array(rows),
                Mode::Get => rows.into_iter().next().unwrap_or(Value::Null),
            })
        }
        other => Err(DbError::Message(format!(
            "Unknown method db:mailbox.{other}"
        ))),
    }
}

pub const METHODS: &[&str] = &["q"];
