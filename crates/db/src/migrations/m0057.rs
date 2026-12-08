use super::{column_exists, Migration, Result};
use rusqlite::Connection;

// Migration 57 adds where the runs of an agent routine run: in the agent's chat, or in the routine's own
// thread. Frozen with the migration. Every existing routine gets 'chat', as before 0.61. Channel routines
// run in their channel and have no such column. ADD COLUMN puts it after the migration 33 column.
pub const V57_AGENT_ROUTINE_RUN_IN_COLUMN_SQL: &str =
    r#"run_in TEXT NOT NULL DEFAULT 'chat' CHECK(run_in IN ('chat', 'thread'))"#;

// Migration 57 adds where the runs of an agent routine run.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    // A development profile that ran this version before it shipped has the column already.
    if column_exists(db, "projection_agent_routines", "run_in")? {
        return Ok(());
    }
    db.execute_batch(&format!(
        "ALTER TABLE projection_agent_routines ADD COLUMN {V57_AGENT_ROUTINE_RUN_IN_COLUMN_SQL}"
    ))
}

// Adds one column with a constant default: no rebuild, so no foreign-key pause and no vacuum. Every
// existing agent routine gets 'chat', so its runs go back to the agent's chat, as before 0.61.
pub static MIGRATION: Migration = Migration {
    version: 57,
    name: "agent-routine-run-place",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
