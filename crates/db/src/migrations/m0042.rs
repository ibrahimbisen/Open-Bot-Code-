use super::{Migration, Result};
use rusqlite::Connection;

// Migration 42 indexes the columns that a routine flow sweep filters on. A sweep runs on each turn and queue
// change, and without them each one is a scan of every routine run and flow step (#2283). The running steps
// index holds only running steps, in the order the sweep reads them. Frozen with the migration.
pub const V42_ROUTINE_FLOW_SWEEP_INDEX_SQL: &str = r#"
  CREATE INDEX IF NOT EXISTS routine_runs_status_updated ON projection_routine_runs(status, updated_at);
  CREATE INDEX IF NOT EXISTS routine_flow_steps_running ON routine_flow_steps(created_at, step_id)
    WHERE status = 'running';
  CREATE INDEX IF NOT EXISTS routine_flow_steps_updated ON routine_flow_steps(updated_at);
"#;

// Only creates indexes, so no foreign-key pause and no vacuum.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    db.execute_batch(V42_ROUTINE_FLOW_SWEEP_INDEX_SQL)
}

pub static MIGRATION: Migration = Migration {
    version: 42,
    name: "routine-flow-sweep-indexes",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
