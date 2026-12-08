use super::{Migration, Result};
use crate::migrations::m0017::widen_provider_sessions_check;
use rusqlite::Connection;

// Migration 24 adds the Cursor provider. Frozen with the migration, like V22.
const V24_PROVIDER_SESSIONS_CHECK_SQL: &str = r####"provider TEXT NOT NULL CHECK(provider IN ('codex', 'claude', 'grok', 'opencode', 'antigravity', 'acp', 'cursor')),"####;

// Migration 24 adds the Cursor provider with the same rebuild and the same skip.
fn migrate_provider_sessions_for_cursor(db: &Connection) -> Result<()> {
    widen_provider_sessions_check(db, "'cursor'", V24_PROVIDER_SESSIONS_CHECK_SQL, "projection_provider_sessions_v24")
}

fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    migrate_provider_sessions_for_cursor(db)
}

pub static MIGRATION: Migration = Migration {
    version: 24,
    name: "provider-sessions-cursor",
    // The same rebuild as migrations 17, 22 and 23, with foreign keys off for the same reason.
    disable_foreign_keys: true,
    vacuum_after_commit: false,
    up,
};
