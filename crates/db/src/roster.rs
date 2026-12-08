//! Agent roster (`projection_agents`): port of the read and `replaceAgents` parts of `database/agent-roster.ts`.
//!
//! Agents travel as JSON TEXT (`agent_json`), exactly as `JSON.stringify` made it on the TypeScript side, so the
//! stored bytes stay identical to what the TS store writes. Rust reads `id`, `threadId`, `model`, `updatedAt`
//! and `name` out of the text and never re-serializes it.
//!
//! Not ported yet: `hardDeleteAgent` (needs `revokeRoutineWebhooks`, workflow and routine tables).

use crate::schema::{DbError, Result, now_iso};
use crate::store::{CodeBotDb, EventInput};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnclaimedThread {
    pub thread_id: String,
    pub agent_id: String,
}

/// One agent from the wire: the exact JSON text plus the fields the projection needs.
struct AgentRow {
    json: String,
    id: String,
    thread_id: Option<String>,
    model: Option<String>,
    updated_at: Option<String>,
    name: Option<String>,
}

fn text_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn parse_agent(json: &str) -> Result<AgentRow> {
    let value: Value = serde_json::from_str(json).map_err(|e| DbError::Message(format!("Invalid agent JSON: {e}")))?;
    let Some(id) = text_field(&value, "id") else {
        return Err(DbError::Message("Invalid agent JSON: id is required.".into()));
    };
    Ok(AgentRow {
        json: json.to_owned(),
        id,
        thread_id: text_field(&value, "threadId"),
        model: text_field(&value, "model"),
        updated_at: text_field(&value, "updatedAt"),
        name: text_field(&value, "name"),
    })
}

pub struct AgentRoster<'a> {
    db: &'a CodeBotDb,
}

impl<'a> AgentRoster<'a> {
    pub fn new(db: &'a CodeBotDb) -> Self {
        Self { db }
    }

    /// `listAgents`, as the stored JSON texts in roster order.
    pub fn list_agents(&self) -> Result<Vec<String>> {
        let mut statement =
            self.db.connection().prepare("SELECT agent_json FROM projection_agents ORDER BY sort_order, agent_id")?;
        Ok(statement.query_map([], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?)
    }

    pub fn get_agent(&self, agent_id: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .connection()
            .prepare_cached("SELECT agent_json FROM projection_agents WHERE agent_id = ?")?
            .query_row([agent_id], |r| r.get(0))
            .optional()?)
    }

    pub fn unclaimed_threads(&self) -> Result<Vec<UnclaimedThread>> {
        let mut statement = self.db.connection().prepare(
            "SELECT thread_id, agent_id FROM projection_threads
           WHERE thread_id NOT IN (SELECT thread_id FROM projection_agents WHERE thread_id IS NOT NULL)
             AND thread_id NOT IN (SELECT thread_id FROM projection_channel_contexts)
             AND thread_id NOT IN (SELECT thread_id FROM projection_messaging_threads)
             AND thread_id NOT IN (SELECT thread_id FROM projection_agent_threads)
           ORDER BY thread_id",
        )?;
        let rows = statement.query_map([], |r| Ok(UnclaimedThread { thread_id: r.get(0)?, agent_id: r.get(1)? }))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// `latestRosterAgents`: the agents of the newest roster event, each as JSON text. Anything unexpected is `[]`.
    pub fn latest_roster_agents(&self) -> Result<Vec<String>> {
        let payload: Option<String> = self
            .db
            .connection()
            .query_row(
                "SELECT payload_json FROM orchestration_events
           WHERE aggregate_type = 'agents' AND aggregate_id = 'agents'
           ORDER BY sequence DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let Some(payload) = payload else { return Ok(Vec::new()) };
        #[derive(serde::Deserialize)]
        struct Payload {
            agents: Vec<Box<serde_json::value::RawValue>>,
        }
        Ok(serde_json::from_str::<Payload>(&payload)
            .map(|p| p.agents.iter().map(|a| a.get().to_owned()).collect())
            .unwrap_or_default())
    }

    /// `replaceAgents`. `payload_json` is the event payload text (`{"agents":[...]}` with an optional
    /// `modelChange`), built by the caller with `JSON.stringify`.
    pub fn replace_agents(&self, command_id: &str, agents: &[String], event_type: &str, payload_json: &str) -> Result<()> {
        let rows = agents.iter().map(|a| parse_agent(a)).collect::<Result<Vec<_>>>()?;
        self.db.dispatch(
            command_id,
            &[EventInput {
                aggregate_type: "agents".into(),
                aggregate_id: "agents".into(),
                event_type: event_type.into(),
                payload_json: payload_json.into(),
                occurred_at: None,
            }],
            |db, sequences| {
                let sequence = sequences.first().copied().unwrap_or(0);
                let conn = db.connection();
                let unique = rows.iter().map(|a| a.id.as_str()).collect::<HashSet<_>>().len() == rows.len();
                if unique {
                    write_changed_agents(conn, &rows, sequence)?;
                } else {
                    conn.execute_batch("DELETE FROM projection_agents")?;
                    for (index, agent) in rows.iter().enumerate() {
                        insert_agent_row(conn, agent, index, sequence)?;
                        if agent.thread_id.is_some() {
                            ensure_thread_projection(conn, agent, sequence)?;
                        }
                    }
                }
                prune_roster_events(conn, sequence)?;
                Ok(Value::Null)
            },
        )?;
        Ok(())
    }
}

fn insert_agent_row(conn: &rusqlite::Connection, agent: &AgentRow, index: usize, sequence: i64) -> Result<()> {
    conn.prepare_cached(
        "
  INSERT INTO projection_agents
    (agent_id, thread_id, model, updated_at, sort_order, agent_json, last_event_sequence)
  VALUES (?, ?, ?, ?, ?, ?, ?)",
    )?
    .execute(params![agent.id, agent.thread_id, agent.model, agent.updated_at, index as i64, agent.json, sequence])?;
    Ok(())
}

fn write_changed_agents(conn: &rusqlite::Connection, agents: &[AgentRow], sequence: i64) -> Result<()> {
    let mut stored: HashMap<String, (i64, String)> = HashMap::new();
    {
        let mut statement = conn.prepare_cached("SELECT agent_id, sort_order, agent_json FROM projection_agents")?;
        let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get::<_, i64>(1)?, r.get::<_, String>(2)?))))?;
        for row in rows {
            let (id, value) = row?;
            stored.insert(id, value);
        }
    }
    let kept: HashSet<&str> = agents.iter().map(|a| a.id.as_str()).collect();
    for id in stored.keys() {
        if !kept.contains(id.as_str()) {
            conn.prepare_cached("DELETE FROM projection_agents WHERE agent_id = ?")?.execute([id])?;
        }
    }
    for (index, agent) in agents.iter().enumerate() {
        let row = stored.get(&agent.id);
        let changed = row.is_none_or(|(sort_order, json)| *sort_order != index as i64 || *json != agent.json);
        if changed && row.is_some() {
            conn.prepare_cached(
                "UPDATE projection_agents
         SET thread_id = ?, model = ?, updated_at = ?, sort_order = ?, agent_json = ?, last_event_sequence = ?
         WHERE agent_id = ?",
            )?
            .execute(params![agent.thread_id, agent.model, agent.updated_at, index as i64, agent.json, sequence, agent.id])?;
        } else if changed {
            insert_agent_row(conn, agent, index, sequence)?;
        }
        if agent.thread_id.is_some() {
            if changed {
                ensure_thread_projection(conn, agent, sequence)?;
            } else {
                claim_thread_projection(conn, agent, sequence)?;
            }
        }
    }
    Ok(())
}

fn ensure_thread_projection(conn: &rusqlite::Connection, agent: &AgentRow, sequence: i64) -> Result<()> {
    let Some(thread_id) = &agent.thread_id else { return Ok(()) };
    let updated = agent.updated_at.clone().unwrap_or_else(now_iso);
    conn.prepare_cached(
        "
      INSERT INTO projection_threads
        (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence)
      VALUES (?, ?, ?, NULL, ?, ?, ?)
      ON CONFLICT(thread_id) DO UPDATE SET
        agent_id = excluded.agent_id,
        title = excluded.title,
        updated_at = excluded.updated_at,
        last_event_sequence = MAX(projection_threads.last_event_sequence, excluded.last_event_sequence)
    ",
    )?
    .execute(params![thread_id, agent.id, agent.name, updated, updated, sequence])?;
    Ok(())
}

fn claim_thread_projection(conn: &rusqlite::Connection, agent: &AgentRow, sequence: i64) -> Result<()> {
    let Some(thread_id) = &agent.thread_id else { return Ok(()) };
    let updated = agent.updated_at.clone().unwrap_or_else(now_iso);
    conn.prepare_cached(
        "
    INSERT INTO projection_threads
      (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence)
    VALUES (?, ?, ?, NULL, ?, ?, ?)
    ON CONFLICT(thread_id) DO UPDATE SET
      agent_id = excluded.agent_id,
      title = excluded.title,
      updated_at = excluded.updated_at,
      last_event_sequence = MAX(projection_threads.last_event_sequence, excluded.last_event_sequence)
    WHERE projection_threads.agent_id IS NOT excluded.agent_id OR projection_threads.title IS NOT excluded.title
  ",
    )?
    .execute(params![thread_id, agent.id, agent.name, updated, updated, sequence])?;
    Ok(())
}

/// `pruneRosterEvents` with `deleteReceiptsOf`.
fn prune_roster_events(conn: &rusqlite::Connection, retained: i64) -> Result<()> {
    let older = "aggregate_type = 'agents' AND aggregate_id = 'agents' AND sequence < ?
      AND event_type <> 'agent.model-changed'";
    let ids: Vec<String> = {
        let mut statement = conn.prepare(&format!("SELECT command_id FROM orchestration_events WHERE {older}"))?;
        statement.query_map([retained], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?
    };
    if ids.is_empty() {
        return Ok(());
    }
    conn.execute(&format!("DELETE FROM orchestration_events WHERE {older}"), [retained])?;
    for id in &ids {
        conn.prepare_cached(
            "DELETE FROM orchestration_command_receipts
     WHERE command_id = ?
       AND NOT EXISTS (SELECT 1 FROM orchestration_events WHERE command_id = ?)",
        )?
        .execute([id, id])?;
    }
    Ok(())
}
