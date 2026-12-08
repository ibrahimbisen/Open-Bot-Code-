use super::{Migration, Result};
use rusqlite::Connection;

// The threads whose old events CodeBot compacted after start (`ThreadEventCompaction`). A row means
// that each event of the thread up to `through_sequence` keeps only the `changedMessages` items that
// a replay needs; later events have the small shape that writes use since #8166 and #8794. A thread
// with no row is compacted again from its first event, so a kill during its compaction loses no
// data. The row goes with its thread.
pub const THREAD_EVENT_COMPACTION_SCHEMA_SQL: &str = r#"
  CREATE TABLE IF NOT EXISTS thread_event_compaction (
    thread_id TEXT PRIMARY KEY REFERENCES projection_threads(thread_id) ON DELETE CASCADE,
    through_sequence INTEGER NOT NULL CHECK(through_sequence >= 0),
    compacted_at TEXT NOT NULL
  );
"#;

// The progress table right after migration 65, for the migration tests of earlier versions.
// REVIEW: the TS value is a Record<string, never[]> (table name -> empty row list); ported as the list
// of table names, which is the only shape the tests read.
#[allow(dead_code)]
pub const THREAD_EVENT_COMPACTION_TABLES_AFTER_MIGRATION: &[&str] = &["thread_event_compaction"];

fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    db.execute_batch(THREAD_EVENT_COMPACTION_SCHEMA_SQL)
}

// Only creates a table, so no foreign-key pause and no vacuum. The compaction itself runs after
// start, in small transactions, and changes only event payloads, to the same shape. A release
// before this version refuses the database (`NewerDatabaseError`), so no older replay reads them.
pub static MIGRATION: Migration = Migration {
    version: 65,
    name: "thread-event-compaction",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
