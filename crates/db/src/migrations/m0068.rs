use super::{column_exists, Migration, Result};
use rusqlite::Connection;

pub const V68_WORKFLOW_PAUSED_COLUMN_SQL: &str = r#"paused INTEGER NOT NULL DEFAULT 0 CHECK(paused IN (0, 1))"#;

fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    if !column_exists(db, "workflows", "paused")? {
        db.execute_batch(&format!("ALTER TABLE workflows ADD COLUMN {V68_WORKFLOW_PAUSED_COLUMN_SQL}"))?;
    }
    Ok(())
}

pub static MIGRATION: Migration = Migration {
    version: 68,
    name: "workflow-paused",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
