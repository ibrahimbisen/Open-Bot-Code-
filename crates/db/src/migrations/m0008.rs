use super::{Migration, Result, column_exists, table_sql};
use rusqlite::{Connection, OptionalExtension, params};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use serde_json::value::RawValue;

// Frozen compatibility schema for every database that predates v8.
pub const BASELINE_V8_SCHEMA_SQL: &str = r####"
  CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at TEXT NOT NULL
  );
  CREATE TABLE IF NOT EXISTS orchestration_events (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    command_id TEXT NOT NULL,
    aggregate_type TEXT NOT NULL,
    aggregate_id TEXT NOT NULL,
    event_type TEXT NOT NULL,
    occurred_at TEXT NOT NULL,
    payload_json TEXT NOT NULL CHECK(json_valid(payload_json))
  );
  CREATE INDEX IF NOT EXISTS orchestration_events_aggregate
    ON orchestration_events(aggregate_type, aggregate_id, sequence);
  CREATE INDEX IF NOT EXISTS orchestration_events_command
    ON orchestration_events(command_id);
  CREATE TABLE IF NOT EXISTS orchestration_command_receipts (
    command_id TEXT PRIMARY KEY,
    accepted_at TEXT NOT NULL,
    first_sequence INTEGER NOT NULL,
    last_sequence INTEGER NOT NULL,
    result_json TEXT NOT NULL CHECK(json_valid(result_json))
  );
  CREATE TABLE IF NOT EXISTS projection_threads (
    thread_id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL,
    title TEXT NOT NULL,
    active_turn_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    last_event_sequence INTEGER NOT NULL
  );
  CREATE TABLE IF NOT EXISTS projection_agents (
    agent_id TEXT PRIMARY KEY,
    thread_id TEXT,
    model TEXT NOT NULL,
    updated_at TEXT,
    sort_order INTEGER NOT NULL,
    agent_json TEXT NOT NULL CHECK(json_valid(agent_json)),
    last_event_sequence INTEGER NOT NULL
  );
  CREATE TABLE IF NOT EXISTS projection_agent_memories (
    memory_id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL,
    text TEXT NOT NULL,
    normalized_text TEXT NOT NULL,
    origin TEXT NOT NULL CHECK(origin IN ('automatic', 'manual')),
    source_turn_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    last_event_sequence INTEGER NOT NULL,
    UNIQUE(agent_id, normalized_text)
  );
  CREATE INDEX IF NOT EXISTS agent_memories_agent
    ON projection_agent_memories(agent_id, updated_at DESC, memory_id);
  CREATE TABLE IF NOT EXISTS projection_agent_routines (
    routine_id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL,
    name TEXT NOT NULL,
    instruction TEXT NOT NULL,
    active INTEGER NOT NULL CHECK(active IN (0, 1)),
    timezone TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    last_event_sequence INTEGER NOT NULL
  );
  CREATE INDEX IF NOT EXISTS agent_routines_agent
    ON projection_agent_routines(agent_id, updated_at DESC, routine_id);
  CREATE TABLE IF NOT EXISTS projection_routine_triggers (
    trigger_id TEXT PRIMARY KEY,
    routine_id TEXT NOT NULL REFERENCES projection_agent_routines(routine_id) ON DELETE CASCADE,
    schedule_json TEXT NOT NULL CHECK(json_valid(schedule_json)),
    next_run_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    last_event_sequence INTEGER NOT NULL,
    UNIQUE(routine_id)
  );
  CREATE INDEX IF NOT EXISTS routine_triggers_due
    ON projection_routine_triggers(next_run_at, routine_id);
  CREATE TABLE IF NOT EXISTS projection_routine_runs (
    run_id TEXT PRIMARY KEY,
    routine_id TEXT NOT NULL REFERENCES projection_agent_routines(routine_id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL,
    trigger_id TEXT,
    run_kind TEXT NOT NULL CHECK(run_kind IN ('scheduled', 'manual')),
    scheduled_for TEXT NOT NULL,
    routine_name TEXT NOT NULL,
    instruction TEXT NOT NULL,
    delivery_id TEXT,
    status TEXT NOT NULL CHECK(status IN (
      'queued', 'running', 'needs-attention', 'succeeded', 'failed', 'interrupted', 'cancelled'
    )),
    error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    last_event_sequence INTEGER NOT NULL,
    UNIQUE(trigger_id, scheduled_for)
  );
  CREATE INDEX IF NOT EXISTS routine_runs_routine
    ON projection_routine_runs(routine_id, created_at DESC, run_id);
  CREATE UNIQUE INDEX IF NOT EXISTS routine_runs_delivery
    ON projection_routine_runs(delivery_id) WHERE delivery_id IS NOT NULL;
  CREATE TABLE IF NOT EXISTS projection_provider_sessions (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES projection_threads(thread_id) ON DELETE CASCADE,
    provider TEXT NOT NULL CHECK(provider IN ('codex', 'claude', 'grok')),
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
  CREATE INDEX IF NOT EXISTS provider_sessions_thread
    ON projection_provider_sessions(thread_id, provider, state);
  CREATE TABLE IF NOT EXISTS projection_turns (
    turn_id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES projection_threads(thread_id) ON DELETE CASCADE,
    provider_session_id TEXT REFERENCES projection_provider_sessions(id) ON DELETE SET NULL,
    status TEXT NOT NULL,
    started_at TEXT NOT NULL,
    completed_at TEXT,
    last_event_sequence INTEGER NOT NULL
  );
  CREATE TABLE IF NOT EXISTS projection_thread_messages (
    thread_id TEXT NOT NULL REFERENCES projection_threads(thread_id) ON DELETE CASCADE,
    message_id TEXT NOT NULL,
    turn_id TEXT,
    author TEXT NOT NULL,
    status TEXT NOT NULL,
    item_type TEXT,
    created_at TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    message_json TEXT NOT NULL CHECK(json_valid(message_json)),
    last_event_sequence INTEGER NOT NULL,
    PRIMARY KEY(thread_id, message_id)
  );
  CREATE INDEX IF NOT EXISTS thread_messages_order
    ON projection_thread_messages(thread_id, created_at, ordinal);
  CREATE INDEX IF NOT EXISTS thread_messages_page_order
    ON projection_thread_messages(thread_id, created_at, ordinal, message_id);
  CREATE TABLE IF NOT EXISTS projection_thread_reads (
    thread_id TEXT NOT NULL REFERENCES projection_threads(thread_id) ON DELETE CASCADE,
    member_id TEXT NOT NULL,
    through_message_id TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY(thread_id, member_id)
  );
  CREATE TABLE IF NOT EXISTS projection_thread_read_baselines (
    thread_id TEXT PRIMARY KEY REFERENCES projection_threads(thread_id) ON DELETE CASCADE,
    through_message_id TEXT,
    initialized_at TEXT NOT NULL
  );
  CREATE TABLE IF NOT EXISTS projection_thread_activities (
    activity_id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES projection_threads(thread_id) ON DELETE CASCADE,
    turn_id TEXT,
    activity_type TEXT NOT NULL,
    payload_json TEXT NOT NULL CHECK(json_valid(payload_json)),
    created_at TEXT NOT NULL,
    last_event_sequence INTEGER NOT NULL
  );
  CREATE TABLE IF NOT EXISTS projection_mailbox_messages (
    message_id TEXT PRIMARY KEY,
    sender_kind TEXT NOT NULL,
    sender_agent_id TEXT,
    text TEXT NOT NULL,
    reply_to_message_id TEXT,
    created_at TEXT NOT NULL,
    message_json TEXT NOT NULL CHECK(json_valid(message_json)),
    last_event_sequence INTEGER NOT NULL
  );
  CREATE TABLE IF NOT EXISTS projection_deliveries (
    delivery_id TEXT PRIMARY KEY,
    message_id TEXT NOT NULL REFERENCES projection_mailbox_messages(message_id) ON DELETE CASCADE,
    recipient_agent_id TEXT NOT NULL,
    status TEXT NOT NULL,
    turn_id TEXT,
    error TEXT,
    created_at TEXT NOT NULL,
    delivery_json TEXT NOT NULL CHECK(json_valid(delivery_json)),
    last_event_sequence INTEGER NOT NULL
  );
  CREATE TABLE IF NOT EXISTS projection_queue_state (
    agent_id TEXT PRIMARY KEY,
    paused INTEGER NOT NULL CHECK(paused IN (0, 1)),
    metadata_json TEXT NOT NULL CHECK(json_valid(metadata_json)),
    last_event_sequence INTEGER NOT NULL
  );
  CREATE TABLE IF NOT EXISTS projection_reactions (
    agent_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    emoji TEXT NOT NULL,
    actor_kind TEXT NOT NULL CHECK(actor_kind IN ('user', 'bot')),
    actor_bot_id TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    last_event_sequence INTEGER NOT NULL,
    PRIMARY KEY(agent_id, message_id, actor_kind, actor_bot_id)
  );
  CREATE TABLE IF NOT EXISTS projection_attachments (
    attachment_id TEXT PRIMARY KEY,
    owner_kind TEXT NOT NULL,
    owner_id TEXT NOT NULL,
    name TEXT NOT NULL,
    path TEXT NOT NULL,
    metadata_json TEXT NOT NULL CHECK(json_valid(metadata_json)),
    created_at TEXT NOT NULL,
    last_event_sequence INTEGER NOT NULL
  );
  CREATE TABLE IF NOT EXISTS projection_thread_summaries (
    summary_id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES projection_threads(thread_id) ON DELETE CASCADE,
    through_message_id TEXT,
    summary_text TEXT NOT NULL,
    estimated_tokens INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    last_event_sequence INTEGER NOT NULL
  );
  CREATE TABLE IF NOT EXISTS projection_direct_threads (
    thread_id TEXT PRIMARY KEY,
    member_a_id TEXT NOT NULL,
    member_b_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    last_message_id TEXT,
    last_event_sequence INTEGER NOT NULL,
    UNIQUE(member_a_id, member_b_id)
  );
  CREATE INDEX IF NOT EXISTS direct_threads_member_a
    ON projection_direct_threads(member_a_id, updated_at DESC);
  CREATE INDEX IF NOT EXISTS direct_threads_member_b
    ON projection_direct_threads(member_b_id, updated_at DESC);
  CREATE TABLE IF NOT EXISTS projection_direct_messages (
    message_id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES projection_direct_threads(thread_id) ON DELETE CASCADE,
    sender_member_id TEXT NOT NULL,
    recipient_member_id TEXT NOT NULL,
    text TEXT NOT NULL,
    created_at TEXT NOT NULL,
    message_json TEXT NOT NULL CHECK(json_valid(message_json)),
    last_event_sequence INTEGER NOT NULL
  );
  CREATE INDEX IF NOT EXISTS direct_messages_thread
    ON projection_direct_messages(thread_id, last_event_sequence);
  CREATE TABLE IF NOT EXISTS projection_direct_reads (
    thread_id TEXT NOT NULL REFERENCES projection_direct_threads(thread_id) ON DELETE CASCADE,
    member_id TEXT NOT NULL,
    last_read_sequence INTEGER NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY(thread_id, member_id)
  );
  CREATE TABLE IF NOT EXISTS file_deletion_outbox (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    reason TEXT NOT NULL,
    created_at TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT
  );
"####;

const REACTIONS_V8_SQL: &str = r####"
    CREATE TABLE projection_reactions_v8 (
      agent_id TEXT NOT NULL,
      message_id TEXT NOT NULL,
      emoji TEXT NOT NULL,
      actor_kind TEXT NOT NULL CHECK(actor_kind IN ('user', 'bot')),
      actor_bot_id TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      last_event_sequence INTEGER NOT NULL,
      PRIMARY KEY(agent_id, message_id, actor_kind, actor_bot_id)
    );
    INSERT INTO projection_reactions_v8 (
      agent_id, message_id, emoji, actor_kind, actor_bot_id, updated_at, last_event_sequence
    )
    SELECT agent_id, message_id, emoji, 'user', '', updated_at, last_event_sequence
    FROM projection_reactions;
    DROP TABLE projection_reactions;
    ALTER TABLE projection_reactions_v8 RENAME TO projection_reactions;
  "####;

const PROVIDER_SESSIONS_GROK_SQL: &str = r####"
    CREATE TABLE projection_provider_sessions_v7 (
      id TEXT PRIMARY KEY,
      thread_id TEXT NOT NULL REFERENCES projection_threads(thread_id) ON DELETE CASCADE,
      provider TEXT NOT NULL CHECK(provider IN ('codex', 'claude', 'grok')),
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
    INSERT INTO projection_provider_sessions_v7 (
      id, thread_id, provider, external_session_id, model, effort, state,
      created_at, updated_at, resume_cursor, last_event_sequence
    ) SELECT
      id, thread_id, provider, external_session_id, model, effort, state,
      created_at, updated_at, resume_cursor, last_event_sequence
    FROM projection_provider_sessions;
    DROP TABLE projection_provider_sessions;
    ALTER TABLE projection_provider_sessions_v7 RENAME TO projection_provider_sessions;
    CREATE INDEX provider_sessions_thread
      ON projection_provider_sessions(thread_id, provider, state);
  "####;

fn migrate_to_baseline_v8(db: &Connection, applied_at: &str) -> Result<()> {
    db.execute_batch(BASELINE_V8_SCHEMA_SQL)?;
    db.execute(
        "INSERT OR IGNORE INTO projection_thread_read_baselines (
       thread_id, through_message_id, initialized_at
     )
     SELECT thread.thread_id,
       (
         SELECT message.message_id
         FROM projection_thread_messages message
         WHERE message.thread_id = thread.thread_id
         ORDER BY message.created_at DESC, message.ordinal DESC, message.message_id DESC
         LIMIT 1
       ),
       ?
     FROM projection_threads thread",
        [applied_at],
    )?;
    db.execute(
        "INSERT OR IGNORE INTO projection_direct_reads (
       thread_id, member_id, last_read_sequence, updated_at
     )
     SELECT thread_id, member_a_id, last_event_sequence, ?
     FROM projection_direct_threads",
        [applied_at],
    )?;
    db.execute(
        "INSERT OR IGNORE INTO projection_direct_reads (
       thread_id, member_id, last_read_sequence, updated_at
     )
     SELECT thread_id, member_b_id, last_event_sequence, ?
     FROM projection_direct_threads",
        [applied_at],
    )?;
    compact_conversation_history(db)?;
    compact_mailbox_history(db)?;
    migrate_provider_sessions_for_grok(db)?;
    migrate_reactions_for_actors(db)
}

fn migrate_reactions_for_actors(db: &Connection) -> Result<()> {
    if column_exists(db, "projection_reactions", "actor_kind")? {
        return Ok(());
    }
    db.execute_batch(REACTIONS_V8_SQL)
}

fn migrate_provider_sessions_for_grok(db: &Connection) -> Result<()> {
    match table_sql(db, "projection_provider_sessions")? {
        Some(sql) if !sql.contains("'grok'") => db.execute_batch(PROVIDER_SESSIONS_GROK_SQL),
        _ => Ok(()),
    }
}

/// A JSON object that keeps key order and the exact text of every value, like a JS object does.
#[derive(Default, Clone)]
struct Ordered(Vec<(String, String)>);

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Pairs;
        impl<'de> Visitor<'de> for Pairs {
            type Value = Ordered;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Ordered, A::Error> {
                let mut out = Ordered::default();
                while let Some((key, value)) = map.next_entry::<String, Box<RawValue>>()? {
                    out.set(key, value.get().to_string());
                }
                Ok(out)
            }
        }
        deserializer.deserialize_map(Pairs)
    }
}

impl Ordered {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
    /// Like a JS property assignment: an existing key keeps its place.
    fn set(&mut self, key: String, value: String) {
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = value,
            None => self.0.push((key, value)),
        }
    }
    fn to_json(&self) -> String {
        let parts: Vec<String> =
            self.0.iter().map(|(k, v)| format!("{}:{v}", serde_json::to_string(k).unwrap_or_default())).collect();
        format!("{{{}}}", parts.join(","))
    }
}

struct SnapshotEvent {
    sequence: i64,
    command_id: String,
    thread_id: String,
    payload: Ordered,
}

fn json_error(error: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

fn compact_conversation_history(db: &Connection) -> Result<()> {
    // Last snapshot event of each thread, in (aggregate_id, sequence) order; a later one replaces an earlier one.
    let mut latest: Vec<SnapshotEvent> = Vec::new();
    let mut positions: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    {
        let mut statement = db.prepare(
            "SELECT sequence, command_id, aggregate_id, payload_json
       FROM orchestration_events
       WHERE aggregate_type = 'thread'
       ORDER BY aggregate_id, sequence",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let (Ok(sequence), Ok(command_id), Ok(thread_id), Ok(payload_json)) = (
                row.get::<_, i64>(0),
                row.get::<_, String>(1),
                row.get::<_, String>(2),
                row.get::<_, String>(3),
            ) else {
                continue;
            };
            let Ok(payload) = serde_json::from_str::<Ordered>(&payload_json) else {
                // Not an object (JS: `isDynamicRecord` false) - skipped; invalid JSON would have thrown, and
                // the column has a json_valid CHECK.
                continue;
            };
            let snapshot_is_object = payload
                .get("snapshot")
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .is_some_and(|value| value.is_object());
            if !snapshot_is_object {
                continue;
            }
            let event = SnapshotEvent { sequence, command_id, thread_id: thread_id.clone(), payload };
            match positions.get(&thread_id) {
                Some(index) => latest[*index] = event,
                None => {
                    positions.insert(thread_id, latest.len());
                    latest.push(event);
                }
            }
        }
    }
    for event in latest {
        let detail = match event.payload.get("detail") {
            None | Some("null") => "{}".to_string(),
            Some(text) => text.to_string(),
        };
        let mut recovery = event
            .payload
            .get("recovery")
            .filter(|text| text.trim_start().starts_with('{'))
            .and_then(|text| serde_json::from_str::<Ordered>(text).ok())
            .unwrap_or_default();
        recovery.set("turnProviderSessionIds".to_string(), turn_provider_session_ids(db, &event.thread_id)?.to_json());
        let mut payload = event.payload.clone();
        payload.set("recovery".to_string(), recovery.to_json());
        db.execute(
            "UPDATE orchestration_events SET payload_json = ? WHERE sequence = ?",
            params![payload.to_json(), event.sequence],
        )?;
        db.execute(
            "UPDATE orchestration_command_receipts SET result_json = ? WHERE command_id = ?",
            params![format!("{{\"revision\":{}}}", event.sequence), event.command_id],
        )?;
        db.execute(
            "UPDATE projection_thread_activities SET payload_json = ?
     WHERE thread_id = ? AND last_event_sequence = ?",
            params![detail, event.thread_id, event.sequence],
        )?;
        db.execute(
            "DELETE FROM projection_thread_activities
     WHERE thread_id = ? AND last_event_sequence IN (
       SELECT sequence FROM orchestration_events
       WHERE aggregate_type = 'thread' AND aggregate_id = ? AND sequence < ?
         AND json_type(payload_json, '$.snapshot') = 'object'
     )",
            params![event.thread_id, event.thread_id, event.sequence],
        )?;
        db.execute(
            "DELETE FROM orchestration_events
     WHERE aggregate_type = 'thread' AND aggregate_id = ? AND sequence < ?
       AND json_type(payload_json, '$.snapshot') = 'object'",
            params![event.thread_id, event.sequence],
        )?;
    }
    delete_orphan_receipts(db)
}

fn compact_mailbox_history(db: &Connection) -> Result<()> {
    let sequence: Option<i64> = db
        .query_row(
            "SELECT MAX(sequence) AS sequence FROM orchestration_events
       WHERE aggregate_type = 'mailbox' AND aggregate_id = 'mailbox'",
            [],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let Some(sequence) = sequence else { return Ok(()) };
    db.execute(
        "DELETE FROM orchestration_events
     WHERE aggregate_type = 'mailbox' AND aggregate_id = 'mailbox' AND sequence < ?",
        [sequence],
    )?;
    delete_orphan_receipts(db)
}

fn turn_provider_session_ids(db: &Connection, thread_id: &str) -> Result<Ordered> {
    let mut result = Ordered::default();
    let mut statement = db.prepare("SELECT turn_id, provider_session_id FROM projection_turns WHERE thread_id = ?")?;
    let mut rows = statement.query([thread_id])?;
    while let Some(row) = rows.next()? {
        let Ok(turn_id) = row.get::<_, String>(0) else { continue };
        let value = match row.get::<_, Option<String>>(1) {
            Ok(Some(id)) => serde_json::to_string(&id).map_err(json_error)?,
            Ok(None) => "null".to_string(),
            Err(_) => continue,
        };
        result.set(turn_id, value);
    }
    Ok(result)
}

pub fn delete_orphan_receipts(db: &Connection) -> Result<()> {
    db.execute_batch(
        "DELETE FROM orchestration_command_receipts
    WHERE NOT EXISTS (
      SELECT 1 FROM orchestration_events
      WHERE orchestration_events.command_id = orchestration_command_receipts.command_id
    )",
    )
}

pub static MIGRATION: Migration = Migration {
    version: 8,
    name: "baseline",
    disable_foreign_keys: true,
    vacuum_after_commit: true,
    up: migrate_to_baseline_v8,
};
