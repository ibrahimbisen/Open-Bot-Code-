use super::{column_exists, Migration, Result};
use rusqlite::Connection;

// Migration 54: one thread for each routine of an agent.
pub const V54_AGENT_THREAD_ROUTINE_INDEX_SQL: &str = r#"
  CREATE UNIQUE INDEX IF NOT EXISTS agent_threads_routine ON projection_agent_threads(agent_id, routine_id)
    WHERE routine_id IS NOT NULL;
"#;

// Migration 54. The routine link, added with no default: no rebuild, no data change, and every existing
// thread gets null, which is a thread of no routine.
const V54_AGENT_THREAD_ROUTINE_COLUMN_SQL: &str = "routine_id TEXT";

// Migration 54 links a side thread to the routine whose runs go to it.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    // A development profile that ran this version before it shipped has the column already.
    if !column_exists(db, "projection_agent_threads", "routine_id")? {
        db.execute_batch(&format!(
            "ALTER TABLE projection_agent_threads ADD COLUMN {V54_AGENT_THREAD_ROUTINE_COLUMN_SQL}"
        ))?;
    }
    db.execute_batch(V54_AGENT_THREAD_ROUTINE_INDEX_SQL)
}

// Adds one column with no default and an index: no rebuild, so no foreign-key pause and no vacuum.
// Every existing thread gets null, which is a thread of no routine, as it was before.
pub static MIGRATION: Migration = Migration {
    version: 54,
    name: "agent-thread-routine",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
