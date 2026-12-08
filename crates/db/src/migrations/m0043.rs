use super::{Migration, Result};
use rusqlite::Connection;

// Migration 43 indexes thread events by type. Each stream flush looks up the earlier streamed-message
// events of its thread by type, which without it reads every earlier event of the thread (#2278). Only
// that lookup reads it, so it is partial: other aggregates do not pay its write cost. Frozen with the migration.
pub const V43_THREAD_EVENT_TYPE_INDEX_SQL: &str = r#"
  CREATE INDEX IF NOT EXISTS orchestration_events_thread_type
    ON orchestration_events(aggregate_id, event_type, sequence) WHERE aggregate_type = 'thread';
"#;

// Only creates an index, so no foreign-key pause and no vacuum.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    db.execute_batch(V43_THREAD_EVENT_TYPE_INDEX_SQL)
}

pub static MIGRATION: Migration = Migration {
    version: 43,
    name: "thread-event-type-index",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
