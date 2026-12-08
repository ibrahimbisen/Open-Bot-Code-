use super::{Migration, Result};
use rusqlite::Connection;

pub const V67_THREAD_MESSAGE_ORDINAL_INDEX_SQL: &str = r#"
  CREATE INDEX IF NOT EXISTS thread_messages_ordinal ON projection_thread_messages(thread_id, ordinal);
"#;

fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    db.execute_batch(V67_THREAD_MESSAGE_ORDINAL_INDEX_SQL)
}

pub static MIGRATION: Migration = Migration {
    version: 67,
    name: "thread-message-ordinal-index",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
