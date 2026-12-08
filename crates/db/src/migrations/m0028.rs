use super::{Migration, Result};
use crate::migrations::m0017::rebuild_provider_sessions;
use rusqlite::Connection;

// Migration 28 removes the provider CHECK, so a new provider no longer needs a table rebuild. The write path
// validates the provider instead: `ProviderSessions.bindProviderSession` and the thread replay accept only
// `AGENT_PROVIDERS`. Frozen with the migration.
pub const V28_PROVIDER_SESSIONS_COLUMN_SQL: &str = r####"provider TEXT NOT NULL,"####;

// Migration 28 removes the provider CHECK. It rebuilds the table with no guard: every shipped table has the
// CHECK, and a rebuild of a table that has none, which a replay over a new database meets, keeps every row.
fn remove_provider_sessions_check(db: &Connection) -> Result<()> {
    rebuild_provider_sessions(db, V28_PROVIDER_SESSIONS_COLUMN_SQL, "projection_provider_sessions_v28")
}

fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    remove_provider_sessions_check(db)
}

pub static MIGRATION: Migration = Migration {
    version: 28,
    name: "provider-sessions-no-check",
    // The same rebuild as migrations 17, 22, 23, 24 and 26, with foreign keys off for the same reason.
    disable_foreign_keys: true,
    vacuum_after_commit: false,
    up,
};
