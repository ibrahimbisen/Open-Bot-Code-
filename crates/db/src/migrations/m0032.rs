use super::{Migration, Result};
use rusqlite::Connection;
use serde_json::json;

pub const AGENT_MEMORY_SELECTION_SCHEMA_SQL: &str = r####"
  CREATE TABLE IF NOT EXISTS agent_memory_selections (
    memory_id TEXT PRIMARY KEY REFERENCES projection_agent_memories(memory_id) ON DELETE CASCADE,
    inclusion TEXT NOT NULL DEFAULT 'searchable' CHECK(inclusion IN ('essential', 'searchable')),
    user_controlled INTEGER NOT NULL DEFAULT 0 CHECK(user_controlled IN (0, 1)),
    revision INTEGER NOT NULL DEFAULT 0 CHECK(revision >= 0)
  );
  CREATE VIRTUAL TABLE IF NOT EXISTS agent_memory_search USING fts5(
    text, content='projection_agent_memories', content_rowid='rowid', tokenize='unicode61'
  );
  CREATE TRIGGER IF NOT EXISTS agent_memory_insert AFTER INSERT ON projection_agent_memories BEGIN
    INSERT INTO agent_memory_selections(memory_id) VALUES (new.memory_id);
    INSERT INTO agent_memory_search(rowid, text) VALUES (new.rowid, new.text);
  END;
  CREATE TRIGGER IF NOT EXISTS agent_memory_update AFTER UPDATE ON projection_agent_memories BEGIN
    INSERT INTO agent_memory_search(agent_memory_search, rowid, text) VALUES ('delete', old.rowid, old.text);
    INSERT INTO agent_memory_search(rowid, text) VALUES (new.rowid, new.text);
    UPDATE agent_memory_selections SET revision = revision + 1 WHERE memory_id = new.memory_id;
  END;
  CREATE TRIGGER IF NOT EXISTS agent_memory_delete AFTER DELETE ON projection_agent_memories BEGIN
    INSERT INTO agent_memory_search(agent_memory_search, rowid, text) VALUES ('delete', old.rowid, old.text);
  END;
"####;

// Frozen copy of the memory budget and block format as this migration shipped them.
const AGENT_MEMORY_CONTEXT_BUDGET_BYTES: usize = 8192;

struct Memory {
    id: String,
    text: String,
    origin: String,
}

/// `JSON.stringify` of `{id, text, origin}` objects (key order id, text, origin).
fn essential_memory_bytes(memories: &[&Memory]) -> usize {
    let list: Vec<serde_json::Value> =
        memories.iter().map(|m| json!({ "id": m.id, "text": m.text, "origin": m.origin })).collect();
    let block = format!(
        "<agent_memories count=\"{}\">\n{}\n</agent_memories>",
        memories.len(),
        serde_json::to_string(&list).unwrap_or_default()
    );
    block.len()
}

fn initialize_agent_memory_selection(db: &Connection, agent_id: &str) -> Result<()> {
    struct Entry {
        memory: Memory,
        user_controlled: bool,
        essential: bool,
    }
    let mut entries: Vec<Entry> = Vec::new();
    {
        let mut statement = db.prepare(
            "SELECT m.memory_id, m.text, m.origin, s.inclusion, s.user_controlled FROM projection_agent_memories m
     LEFT JOIN agent_memory_selections s USING(memory_id) WHERE m.agent_id = ?
     ORDER BY CASE m.origin WHEN 'manual' THEN 0 ELSE 1 END, m.updated_at DESC, m.memory_id",
        )?;
        let mut rows = statement.query([agent_id])?;
        while let Some(row) = rows.next()? {
            let origin: String = row.get(2)?;
            if origin != "manual" && origin != "automatic" {
                return Err(rusqlite::Error::InvalidParameterName("Invalid memory origin.".into()));
            }
            let inclusion: Option<String> = row.get(3)?;
            let user_controlled: Option<i64> = row.get(4)?;
            entries.push(Entry {
                memory: Memory { id: row.get(0)?, text: row.get(1)?, origin },
                user_controlled: user_controlled == Some(1),
                essential: inclusion.as_deref() == Some("essential"),
            });
        }
    }
    let mut selected: Vec<&Memory> =
        entries.iter().filter(|e| e.user_controlled && e.essential).map(|e| &e.memory).collect();
    for entry in &entries {
        if entry.user_controlled {
            continue;
        }
        let mut with = selected.clone();
        with.push(&entry.memory);
        let essential = essential_memory_bytes(&with) <= AGENT_MEMORY_CONTEXT_BUDGET_BYTES;
        if essential {
            selected.push(&entry.memory);
        }
        db.execute(
            "INSERT INTO agent_memory_selections(memory_id, inclusion) VALUES (?, ?)
      ON CONFLICT(memory_id) DO UPDATE SET inclusion = excluded.inclusion, revision = revision + 1
      WHERE user_controlled = 0",
            rusqlite::params![entry.memory.id, if essential { "essential" } else { "searchable" }],
        )?;
    }
    Ok(())
}

fn migrate_agent_memory_selection(db: &Connection, _applied_at: &str) -> Result<()> {
    db.execute_batch(AGENT_MEMORY_SELECTION_SCHEMA_SQL)?;
    db.execute_batch("INSERT INTO agent_memory_search(agent_memory_search) VALUES ('rebuild')")?;
    let agents: Vec<String> = {
        let mut statement = db.prepare("SELECT DISTINCT agent_id FROM projection_agent_memories")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    for agent in agents {
        initialize_agent_memory_selection(db, &agent)?;
    }
    Ok(())
}

pub static MIGRATION: Migration = Migration {
    version: 32,
    name: "agent-memory-selection",
    disable_foreign_keys: false,
    vacuum_after_commit: false,
    up: migrate_agent_memory_selection,
};
