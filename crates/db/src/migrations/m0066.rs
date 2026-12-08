use super::{column_exists, Migration, Result};
use rusqlite::Connection;

pub const V66_WORKFLOW_STEP_SETTINGS_COLUMN_SQL: &str =
    "settings_json TEXT CHECK(settings_json IS NULL OR json_valid(settings_json))";
pub const V66_WORKFLOW_STEP_SOURCES_COLUMN_SQL: &str =
    "sources_json TEXT CHECK(sources_json IS NULL OR json_valid(sources_json))";

const V66_COLUMNS: [(&str, &str); 2] = [
    ("settings_json", V66_WORKFLOW_STEP_SETTINGS_COLUMN_SQL),
    ("sources_json", V66_WORKFLOW_STEP_SOURCES_COLUMN_SQL),
];

fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    for (name, sql) in V66_COLUMNS {
        if !column_exists(db, "workflow_steps", name)? {
            db.execute_batch(&format!("ALTER TABLE workflow_steps ADD COLUMN {sql}"))?;
        }
    }
    Ok(())
}

pub static MIGRATION: Migration = Migration {
    version: 66,
    name: "workflow-step-settings",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
