use super::{Migration, Result};
use rusqlite::Connection;

const REFRESH_PROVIDER_SESSIONS_SQL: &str = r####"UPDATE projection_provider_sessions
     SET state = 'inactive', updated_at = ?
     WHERE state = 'active'"####;

// Shared by migrations 9, 10, 11 and 14: every one of them deactivates the live provider sessions.
pub fn refresh_provider_sessions_for_dynamic_tools(db: &Connection, applied_at: &str) -> Result<()> {
    db.execute(REFRESH_PROVIDER_SESSIONS_SQL, [applied_at])?;
    Ok(())
}

fn up(db: &Connection, applied_at: &str) -> Result<()> {
    refresh_provider_sessions_for_dynamic_tools(db, applied_at)
}

pub static MIGRATION: Migration = Migration {
    version: 9,
    name: "refresh-provider-sessions-1",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
