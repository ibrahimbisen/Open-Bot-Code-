use super::{Migration, Result};
use crate::migrations::m0017::widen_provider_sessions_check;
use rusqlite::Connection;

// Migration 26 adds the Cline provider. Frozen with the migration, like V22.
const V26_PROVIDER_SESSIONS_CHECK_SQL: &str = r####"provider TEXT NOT NULL CHECK(provider IN ('codex', 'claude', 'grok', 'opencode', 'antigravity', 'acp', 'cursor', 'cline')),"####;

// Migration 26 adds the Cline provider with the same rebuild and the same skip.
fn migrate_provider_sessions_for_cline(db: &Connection) -> Result<()> {
    widen_provider_sessions_check(db, "'cline'", V26_PROVIDER_SESSIONS_CHECK_SQL, "projection_provider_sessions_v26")
}

fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    migrate_provider_sessions_for_cline(db)
}

pub static MIGRATION: Migration = Migration {
    version: 26,
    name: "provider-sessions-cline",
    // The same rebuild as migrations 17, 22, 23 and 24, with foreign keys off for the same reason.
    disable_foreign_keys: true,
    vacuum_after_commit: false,
    up,
};
