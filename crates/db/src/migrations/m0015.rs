use super::{Migration, Result};
use rusqlite::Connection;

// IF NOT EXISTS throughout, because this text is both migration 15 and the tail of the latest schema.
pub const ANALYTICS_SCHEMA_SQL: &str = r#"
  CREATE TABLE IF NOT EXISTS agent_usage_records (
    agent_id TEXT NOT NULL,
    record_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    occurred_at TEXT NOT NULL,
    tokens_json TEXT NOT NULL CHECK(json_valid(tokens_json)),
    estimated_cost_usd REAL,
    rate_basis TEXT,
    recorded_at TEXT NOT NULL,
    PRIMARY KEY(agent_id, record_id)
  );
  CREATE INDEX IF NOT EXISTS agent_usage_date ON agent_usage_records(agent_id, occurred_at);
  CREATE TABLE IF NOT EXISTS agent_usage_checkpoints (
    agent_id TEXT NOT NULL,
    counter_id TEXT NOT NULL,
    tokens_json TEXT NOT NULL CHECK(json_valid(tokens_json)),
    PRIMARY KEY(agent_id, counter_id)
  );
  CREATE TABLE IF NOT EXISTS agent_usage_activity (
    agent_id TEXT NOT NULL,
    activity_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('turn', 'user', 'assistant')),
    occurred_at TEXT NOT NULL,
    PRIMARY KEY(agent_id, activity_id)
  );
  CREATE INDEX IF NOT EXISTS agent_usage_activity_date ON agent_usage_activity(agent_id, occurred_at);
"#;

fn up(db: &Connection, _applied_at: &str) -> Result<()> {
    db.execute_batch(ANALYTICS_SCHEMA_SQL)
}

pub static MIGRATION: Migration = Migration {
    version: 15,
    name: "agent-usage",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up,
};
