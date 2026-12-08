use super::{Migration, Result, column_exists};
use rusqlite::Connection;

// Migration 27 adds what a routine does while the provider plan of its agent is spent. Frozen with the
// migration. ADD COLUMN appends the declaration at the end of the stored CREATE statement, so the latest
// schema puts it last as well. Both routine tables end with a column, not a table constraint.
pub const V27_ROUTINE_LIMIT_POLICY_COLUMN_SQL: &str =
    r####"limit_policy TEXT NOT NULL DEFAULT 'wait' CHECK(limit_policy IN ('wait', 'skip'))"####;

// Migration 27 adds the routine limit policy to the agent and the channel routine tables.
fn add_routine_limit_policy(db: &Connection) -> Result<()> {
    for table in ["projection_agent_routines", "projection_channel_routines"] {
        // A development profile that ran this version before it shipped has the column already.
        if column_exists(db, table, "limit_policy")? {
            continue;
        }
        db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {V27_ROUTINE_LIMIT_POLICY_COLUMN_SQL}"))?;
    }
    Ok(())
}

// Adds a column with a constant default to two tables: no rebuild, so no foreign-key pause and no
// vacuum. Every existing routine keeps waiting, which is what it did before.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    add_routine_limit_policy(db)
}

pub static MIGRATION: Migration = Migration {
    version: 27,
    name: "routine-limit-policy",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
