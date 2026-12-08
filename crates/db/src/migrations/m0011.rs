use super::{Migration, Result};
use rusqlite::Connection;

fn up(db: &Connection, applied_at: &str) -> Result<()> {
    super::m0009::refresh_provider_sessions_for_dynamic_tools(db, applied_at)
}

pub static MIGRATION: Migration = Migration {
    version: 11,
    name: "refresh-provider-sessions-3",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
