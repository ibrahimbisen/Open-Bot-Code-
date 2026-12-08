use super::{column_exists, Migration, Result};
use rusqlite::Connection;

// Migration 35 records what started a manual run: a test, a local script or a webhook. Frozen with the
// migration. A run from before it has no source, and a scheduled run never has one. ADD COLUMN puts it after
// the migration 33 columns, before the UNIQUE constraint.
pub const V35_ROUTINE_RUN_SOURCE_COLUMN_SQL: &str =
    "run_source TEXT CHECK(run_source IS NULL OR run_source IN ('test', 'script', 'webhook'))";

// Migration 35 adds the run source to the run tables.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    for table in ["projection_routine_runs", "projection_channel_routine_runs"] {
        // A development profile that ran this version before it shipped has the column already.
        if column_exists(db, table, "run_source")? {
            continue;
        }
        db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {V35_ROUTINE_RUN_SOURCE_COLUMN_SQL}"))?;
    }
    Ok(())
}

pub static MIGRATION: Migration = Migration {
    version: 35,
    name: "routine-run-source",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
