use super::{Migration, Result, table_sql};
use rusqlite::Connection;

const V17_PROVIDER_SESSIONS_CHECK_SQL: &str =
    r####"provider TEXT NOT NULL CHECK(provider IN ('codex', 'claude', 'grok', 'opencode')),"####;

// The provider list is a CHECK constraint, which SQLite can only widen by rebuilding the table. Guarding
// on the stored SQL rather than on the schema version keeps this a no-op for a database `createLatestDatabase`
// already built with the wider list, which is how a test replays an older version forward over a fresh file.
// The index goes with the table it indexes, so it has to be recreated by name after the rename.
pub fn migrate_provider_sessions_for_opencode(db: &Connection) -> Result<()> {
    widen_provider_sessions_check(db, "'opencode'", V17_PROVIDER_SESSIONS_CHECK_SQL, "projection_provider_sessions_v17")
}

// Migrations 17, 22, 23, 24 and 26 share this SQL. Each migration gives its own CHECK line and staging table name, so the
// SQL that migration 17 runs is the same text as before this function was shared.
pub fn widen_provider_sessions_check(
    db: &Connection,
    provider_literal: &str,
    provider_check_sql: &str,
    staging_table: &str,
) -> Result<()> {
    let Some(sql) = table_sql(db, "projection_provider_sessions")? else {
        return Ok(());
    };
    if sql.contains(provider_literal) {
        return Ok(());
    }
    rebuild_provider_sessions(db, provider_check_sql, staging_table)
}

// The rebuild that migrations 17, 22, 23, 24, 26 and 28 run. `provider_column_sql` is the whole provider column line.
pub fn rebuild_provider_sessions(db: &Connection, provider_column_sql: &str, staging_table: &str) -> Result<()> {
    let sql = format!(
        r####"
    CREATE TABLE {staging_table} (
      id TEXT PRIMARY KEY,
      thread_id TEXT NOT NULL REFERENCES projection_threads(thread_id) ON DELETE CASCADE,
      {provider_column_sql}
      external_session_id TEXT NOT NULL,
      model TEXT NOT NULL,
      effort TEXT NOT NULL,
      state TEXT NOT NULL CHECK(state IN ('active', 'inactive', 'failed')),
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      resume_cursor TEXT,
      last_event_sequence INTEGER NOT NULL,
      UNIQUE(provider, external_session_id)
    );
    INSERT INTO {staging_table} (
      id, thread_id, provider, external_session_id, model, effort, state,
      created_at, updated_at, resume_cursor, last_event_sequence
    ) SELECT
      id, thread_id, provider, external_session_id, model, effort, state,
      created_at, updated_at, resume_cursor, last_event_sequence
    FROM projection_provider_sessions;
    DROP TABLE projection_provider_sessions;
    ALTER TABLE {staging_table} RENAME TO projection_provider_sessions;
    CREATE INDEX provider_sessions_thread
      ON projection_provider_sessions(thread_id, provider, state);
  "####
    );
    db.execute_batch(&sql)
}

fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    migrate_provider_sessions_for_opencode(db)
}

pub static MIGRATION: Migration = Migration {
    version: 17,
    name: "provider-sessions-opencode",
    // `projection_turns.provider_session_id` is a child reference with ON DELETE SET NULL. Dropping the
    // parent with foreign keys on would fire that action and blank the column on every turn ever taken,
    // so the rebuild runs with them off - the same reason migration 13 does.
    disable_foreign_keys: true,
    vacuum_after_commit: false,
    up,
};
