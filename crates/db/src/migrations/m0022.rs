use super::{Migration, Result};
use crate::migrations::m0017::widen_provider_sessions_check;
use rusqlite::Connection;

// Migration 22 adds the Antigravity provider. This list is frozen with the migration: do not derive it
// from `AGENT_PROVIDERS`, because a shipped migration must always write the same table.
const V22_PROVIDER_SESSIONS_CHECK_SQL: &str = r####"provider TEXT NOT NULL CHECK(provider IN ('codex', 'claude', 'grok', 'opencode', 'antigravity')),"####;

// Migration 22 uses the same rebuild as migration 17. It also skips a table that already allows the
// provider, so a replay over a database that `createLatestDatabase` built does not rebuild the table.
fn migrate_provider_sessions_for_antigravity(db: &Connection) -> Result<()> {
    widen_provider_sessions_check(db, "'antigravity'", V22_PROVIDER_SESSIONS_CHECK_SQL, "projection_provider_sessions_v22")
}

fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    migrate_provider_sessions_for_antigravity(db)
}

pub static MIGRATION: Migration = Migration {
    version: 22,
    name: "provider-sessions-antigravity",
    // The same table rebuild as migration 17, so foreign keys stay off for the same reason: with them
    // on, the DROP would set `projection_turns.provider_session_id` to NULL on every turn.
    disable_foreign_keys: true,
    vacuum_after_commit: false,
    up,
};
