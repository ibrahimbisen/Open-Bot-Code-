use super::{column_exists, Migration, Result};
use rusqlite::Connection;

// Migration 48. The branch link, added with no default: no rebuild, no data change, and every existing
// thread gets null, which is a thread that is not a branch.
const V48_AGENT_THREAD_BRANCH_COLUMNS_SQL: [&str; 3] = [
    "branch_source_thread_id TEXT",
    "branch_source_message_id TEXT",
    "branch_through_message_id TEXT",
];

// Migration 48 links a branch to the thread and message it was copied from.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    for column in V48_AGENT_THREAD_BRANCH_COLUMNS_SQL {
        let name = column.split(' ').next().unwrap_or(column);
        // A development profile that ran this version before it shipped has the columns already.
        if column_exists(db, "projection_agent_threads", name)? {
            continue;
        }
        db.execute_batch(&format!("ALTER TABLE projection_agent_threads ADD COLUMN {column}"))?;
    }
    Ok(())
}

pub static MIGRATION: Migration = Migration {
    version: 48,
    name: "agent-thread-branch",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
