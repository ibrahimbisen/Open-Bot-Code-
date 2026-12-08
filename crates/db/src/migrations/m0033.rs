use super::{column_exists, Migration, Result};
use rusqlite::Connection;

// Migration 33 adds what a routine does with the occurrences that came due while CodeBot was closed, and
// the run columns that record those occurrences on one cancelled run. Frozen with the migration. The policy
// goes after the migration 27 column. ADD COLUMN puts a run column before the UNIQUE constraint that ends
// the run tables, so the latest schema puts the two run columns there as well.
pub const V33_ROUTINE_MISSED_POLICY_COLUMN_SQL: &str =
    "missed_policy TEXT NOT NULL DEFAULT 'skip' CHECK(missed_policy IN ('skip', 'run-once'))";
pub const V33_ROUTINE_RUN_MISSED_COLUMNS_SQL: [&str; 2] = [
    "missed_count INTEGER CHECK(missed_count IS NULL OR missed_count >= 1)",
    "missed_until TEXT",
];

// Migration 33 adds the missed-run policy to the routine tables and the missed-run record to the run tables.
fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    let mut additions: Vec<(&str, &str, &str)> = vec![
        ("projection_agent_routines", "missed_policy", V33_ROUTINE_MISSED_POLICY_COLUMN_SQL),
        ("projection_channel_routines", "missed_policy", V33_ROUTINE_MISSED_POLICY_COLUMN_SQL),
    ];
    for table in ["projection_routine_runs", "projection_channel_routine_runs"] {
        for column in V33_ROUTINE_RUN_MISSED_COLUMNS_SQL {
            let name = column.split(' ').next().unwrap_or(column);
            additions.push((table, name, column));
        }
    }
    for (table, name, column) in additions {
        // A development profile that ran this version before it shipped has the column already.
        if column_exists(db, table, name)? {
            continue;
        }
        db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column}"))?;
    }
    Ok(())
}

pub static MIGRATION: Migration = Migration {
    version: 33,
    name: "routine-missed-runs",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
