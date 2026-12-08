use super::{Migration, Result};
use crate::migrations::m0017::widen_provider_sessions_check;
use rusqlite::Connection;

// Migration 23 adds `acp`, the one provider of every custom ACP agent. Frozen with the migration, like V22.
const V23_PROVIDER_SESSIONS_CHECK_SQL: &str = r####"provider TEXT NOT NULL CHECK(provider IN ('codex', 'claude', 'grok', 'opencode', 'antigravity', 'acp')),"####;

// Migration 23 adds the custom ACP agent provider with the same rebuild and the same skip.
fn migrate_provider_sessions_for_custom_agents(db: &Connection) -> Result<()> {
    widen_provider_sessions_check(db, "'acp'", V23_PROVIDER_SESSIONS_CHECK_SQL, "projection_provider_sessions_v23")
}

fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    migrate_provider_sessions_for_custom_agents(db)
}

pub static MIGRATION: Migration = Migration {
    version: 23,
    name: "provider-sessions-custom-agents",
    // The same rebuild as migrations 17 and 22, with foreign keys off for the same reason.
    disable_foreign_keys: true,
    vacuum_after_commit: false,
    up,
};
