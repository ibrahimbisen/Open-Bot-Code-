//! Typed API for the agent memory tables: port of `memory-store.ts` + `agent-memory-store.ts`
//! (the list/get/count/save/delete/clear/duplicate and selection parts). The read-only search and paging
//! live in `codebot-catalog` (`memory.rs`). Writes go through the event log (`CodeBotDb::dispatch`), so a
//! TS reader sees the same rows and events.

use crate::schema::{DbError, Result, iso_from_millis, now_iso, parse_iso_millis};
use crate::store::{CodeBotDb, DispatchOutcome, EventInput};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

pub const AGENT_MEMORY_TEXT_MAX: usize = 500;
pub const DEFAULT_AGENT_MEMORY_LIMIT: usize = 256;
pub const AGENT_MEMORY_CONTEXT_BUDGET_BYTES: usize = 8192;
const AGGREGATE: &str = "agent-memory";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    pub id: String,
    pub text: String,
    pub origin: String,
    pub source_turn_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    /// Set on agent memories (`AgentMemoryStore` adds it last), absent in the bare entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub memory_id: String,
    pub inclusion: String,
    pub user_controlled: bool,
    pub revision: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionState {
    pub selections: Vec<Selection>,
    pub used_bytes: usize,
    pub budget_bytes: usize,
}

pub struct SelectionChange {
    pub memory_id: String,
    /// `essential`, `searchable` or `automatic`.
    pub inclusion: String,
    pub expected_revision: i64,
}

#[derive(Default, Clone)]
pub struct SaveInput {
    pub memory_id: Option<String>,
    pub text: String,
    pub origin: String,
    pub source_turn_id: Option<String>,
    pub command_id: Option<String>,
    pub uncapped: bool,
    /// `None`: keep the old site; `Some(None)`: clear it; `Some(Some(x))`: set it.
    pub site: Option<Option<String>>,
}

pub struct AgentMemoryStore<'a> {
    db: &'a CodeBotDb,
    limit: usize,
}

fn memory_error(code: &'static str, message: &str) -> DbError {
    DbError::Memory { code, message: message.to_string() }
}
fn conflict() -> DbError {
    memory_error("conflict", "The memory changed. Reload it and try again.")
}
fn gone() -> DbError {
    memory_error("missing", "This memory no longer exists.")
}
fn budget() -> DbError {
    // English text of `error.backend.memoryEssentialBudget`.
    memory_error("budget", MEMORY_ESSENTIAL_BUDGET)
}
const MEMORY_ESSENTIAL_BUDGET: &str = "The essential memories exceed the prompt limit. Set an entry to search when needed, then try again.";

/// JS `String.prototype.trim` whitespace.
fn js_trim(text: &str) -> &str {
    text.trim_matches(crate::store::is_js_whitespace)
}
fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn validate_memory_text(value: &str) -> Result<String> {
    let text = js_trim(value);
    if text.is_empty() {
        return Err(DbError::Message("Memory text is required.".into()));
    }
    if utf16_len(text) > AGENT_MEMORY_TEXT_MAX {
        return Err(DbError::Message("Memory text is too long.".into()));
    }
    Ok(text.to_string())
}

#[derive(Serialize)]
struct ContextMemory<'a> {
    id: &'a str,
    text: &'a str,
    origin: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    site: Option<&'a str>,
}

/// `essentialMemoryBytes`.
pub fn essential_memory_bytes(memories: &[&Memory]) -> usize {
    let entries: Vec<ContextMemory> = memories
        .iter()
        .map(|m| ContextMemory {
            id: &m.id,
            text: &m.text,
            origin: &m.origin,
            site: m.site.as_deref().filter(|s| !s.is_empty()),
        })
        .collect();
    let json = serde_json::to_string(&entries).unwrap_or_default();
    format!("<agent_memories count=\"{}\">\n{json}\n</agent_memories>", entries.len()).len()
}

const COLUMNS: &str = "memory_id, text, origin, source_turn_id, created_at, updated_at, site";

fn memory_from_row(row: &rusqlite::Row<'_>, agent_id: &str) -> rusqlite::Result<Memory> {
    let origin: String = row.get("origin")?;
    if origin != "automatic" && origin != "manual" {
        return Err(rusqlite::Error::InvalidParameterName("Invalid memory origin.".into()));
    }
    let site: Option<String> = row.get("site")?;
    Ok(Memory {
        id: row.get("memory_id")?,
        text: row.get("text")?,
        origin,
        source_turn_id: row.get("source_turn_id")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        site: site.filter(|s| !s.is_empty()),
        agent_id: Some(agent_id.to_string()),
    })
}

impl<'a> AgentMemoryStore<'a> {
    pub fn new(db: &'a CodeBotDb) -> Self {
        Self { db, limit: DEFAULT_AGENT_MEMORY_LIMIT }
    }

    pub fn with_limit(db: &'a CodeBotDb, limit: usize) -> Self {
        Self { db, limit }
    }

    pub fn list(&self, agent_id: &str) -> Result<Vec<Memory>> {
        let mut statement = self.db.connection().prepare_cached(&format!(
            "SELECT {COLUMNS}
           FROM projection_agent_memories
           WHERE agent_id = ?
           ORDER BY updated_at DESC, memory_id"
        ))?;
        let rows = statement.query_map([agent_id], |row| memory_from_row(row, agent_id))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn get(&self, agent_id: &str, memory_id: &str) -> Result<Option<Memory>> {
        Ok(self
            .db
            .connection()
            .prepare_cached(&format!(
                "SELECT {COLUMNS}
           FROM projection_agent_memories
           WHERE agent_id = ? AND memory_id = ?"
            ))?
            .query_row([agent_id, memory_id], |row| memory_from_row(row, agent_id))
            .optional()?)
    }

    pub fn count(&self, agent_id: &str) -> Result<usize> {
        let count: i64 = self.db.connection().query_row(
            "SELECT COUNT(*) AS count FROM projection_agent_memories WHERE agent_id = ?",
            [agent_id],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }

    fn find_by_normalized_text(&self, agent_id: &str, normalized: &str) -> Result<Option<Memory>> {
        Ok(self
            .db
            .connection()
            .prepare_cached(&format!(
                "SELECT {COLUMNS}
           FROM projection_agent_memories
           WHERE agent_id = ? AND normalized_text = ?"
            ))?
            .query_row([agent_id, normalized], |row| memory_from_row(row, agent_id))
            .optional()?)
    }

    pub fn create_manual(&self, agent_id: &str, text: &str) -> Result<Memory> {
        self.save(agent_id, &SaveInput { text: text.into(), origin: "manual".into(), ..Default::default() })
    }

    pub fn update_manual(&self, agent_id: &str, memory_id: &str, text: &str) -> Result<Memory> {
        self.save(
            agent_id,
            &SaveInput {
                memory_id: Some(memory_id.into()),
                text: text.into(),
                origin: "manual".into(),
                ..Default::default()
            },
        )
    }

    /// `saveAutomatic`: `expected_updated_at` is `Some(Some(t))`/`Some(None)` when the caller sent it.
    #[allow(clippy::too_many_arguments)] // mirrors the TS `saveAutomatic` input; a struct would only move the list
    pub fn save_automatic(
        &self,
        agent_id: &str,
        memory_id: Option<&str>,
        text: &str,
        source_turn_id: &str,
        expected_updated_at: Option<Option<&str>>,
        expected_selection_revision: Option<i64>,
        site: Option<Option<&str>>,
    ) -> Result<Option<Memory>> {
        if let (Some(id), Some(revision)) = (memory_id, expected_selection_revision)
            && self.get_selection(agent_id, id)?.map(|s| s.revision) != Some(revision)
        {
            return Ok(None);
        }
        if let (Some(id), Some(expected)) = (memory_id, expected_updated_at) {
            match self.get(agent_id, id)? {
                Some(current) if Some(current.updated_at.as_str()) == expected => {}
                _ => return Ok(None),
            }
        }
        Ok(Some(self.save(
            agent_id,
            &SaveInput {
                memory_id: memory_id.map(Into::into),
                text: text.into(),
                origin: "automatic".into(),
                source_turn_id: Some(source_turn_id.into()),
                site: site.map(|s| s.map(Into::into)),
                ..Default::default()
            },
        )?))
    }

    pub fn list_for_sites(&self, agent_id: &str, sites: &[String], limit: usize) -> Result<Vec<Memory>> {
        if sites.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; sites.len()].join(", ");
        let ids: Vec<String> = {
            let mut statement = self.db.connection().prepare(&format!(
                "SELECT m.memory_id FROM projection_agent_memories m
       LEFT JOIN agent_memory_selections s ON s.memory_id = m.memory_id
       WHERE m.agent_id = ? AND m.site IN ({placeholders})
         AND COALESCE(s.inclusion, 'searchable') <> 'essential'
       ORDER BY m.updated_at DESC, m.memory_id LIMIT ?"
            ))?;
            let mut values: Vec<rusqlite::types::Value> = vec![agent_id.to_string().into()];
            values.extend(sites.iter().map(|s| rusqlite::types::Value::from(s.clone())));
            values.push((limit as i64).into());
            statement
                .query_map(rusqlite::params_from_iter(values), |row| row.get::<_, String>(0))?
                .collect::<std::result::Result<_, _>>()?
        };
        let mut out = Vec::new();
        for id in ids {
            if let Some(memory) = self.get(agent_id, &id)? {
                out.push(memory);
            }
        }
        Ok(out)
    }

    /// `withMemoryTransaction`: one transaction (an empty event dispatch carries it).
    pub fn with_memory_transaction<T>(&self, operation: impl FnOnce() -> Result<T>) -> Result<T> {
        let mut output: Option<T> = None;
        let command = format!("agent-memory:batch:{}", uuid::Uuid::new_v4());
        self.db.dispatch(&command, &[], |_, _| {
            output = Some(operation()?);
            Ok(Value::Null)
        })?;
        output.ok_or_else(|| DbError::Message("Memory transaction did not run.".into()))
    }

    pub fn delete(&self, agent_id: &str, memory_id: &str, expected_updated_at: Option<Option<&str>>) -> Result<bool> {
        let Some(current) = self.get(agent_id, memory_id)? else { return Ok(false) };
        if let Some(expected) = expected_updated_at
            && Some(current.updated_at.as_str()) != expected
        {
            return Ok(false);
        }
        let payload = serde_json::to_string(&serde_json::json!({ "agentId": agent_id, "memoryId": memory_id }))
            .map_err(|e| DbError::Message(e.to_string()))?;
        self.db.dispatch(
            &format!("{AGGREGATE}:delete:{}", uuid::Uuid::new_v4()),
            &[EventInput {
                aggregate_type: AGGREGATE.into(),
                aggregate_id: memory_id.into(),
                event_type: format!("{AGGREGATE}.deleted"),
                payload_json: payload,
                occurred_at: None,
            }],
            |db, sequences| {
                forget_events_before(db, memory_id, sequences.first().copied().unwrap_or(0))?;
                db.connection().execute(
                    "DELETE FROM projection_agent_memories WHERE agent_id = ? AND memory_id = ?",
                    [agent_id, memory_id],
                )?;
                Ok(true)
            },
        )?;
        Ok(true)
    }

    pub fn clear(&self, agent_id: &str) -> Result<usize> {
        let memories = self.list(agent_id)?;
        if memories.is_empty() {
            return Ok(0);
        }
        let events: Vec<EventInput> = memories
            .iter()
            .map(|memory| EventInput {
                aggregate_type: AGGREGATE.into(),
                aggregate_id: memory.id.clone(),
                event_type: format!("{AGGREGATE}.deleted"),
                payload_json: serde_json::json!({ "agentId": agent_id, "memoryId": memory.id }).to_string(),
                occurred_at: None,
            })
            .collect();
        let outcome = self.db.dispatch(&format!("{AGGREGATE}:clear:{}", uuid::Uuid::new_v4()), &events, |db, sequences| {
            for (index, memory) in memories.iter().enumerate() {
                forget_events_before(db, &memory.id, sequences.get(index).copied().unwrap_or(0))?;
            }
            db.connection().execute("DELETE FROM projection_agent_memories WHERE agent_id = ?", [agent_id])?;
            Ok(memories.len())
        })?;
        Ok(match outcome {
            DispatchOutcome::Done(count) => count,
            DispatchOutcome::Replayed(value) => value.as_u64().unwrap_or(0) as usize,
        })
    }

    pub fn duplicate(&self, source: &str, target: &str) -> Result<Vec<Memory>> {
        self.with_memory_transaction(|| {
            let selections = self.list_selections(source)?;
            let originals = self.list(source)?;
            let mut copied = Vec::new();
            for memory in &originals {
                copied.push(self.save(
                    target,
                    &SaveInput {
                        text: memory.text.clone(),
                        origin: memory.origin.clone(),
                        uncapped: true,
                        site: Some(memory.site.clone()),
                        ..Default::default()
                    },
                )?);
            }
            for (index, memory) in copied.iter().enumerate() {
                let selection = originals.get(index).and_then(|o| selections.iter().find(|s| s.memory_id == o.id));
                if let Some(selection) = selection {
                    self.db.connection().execute(
                        "UPDATE agent_memory_selections SET inclusion = ?, user_controlled = ? WHERE memory_id = ?",
                        params![selection.inclusion, selection.user_controlled as i64, memory.id],
                    )?;
                }
            }
            self.assert_budget(target)?;
            Ok(copied)
        })
    }

    pub fn list_selections(&self, agent_id: &str) -> Result<Vec<Selection>> {
        let mut statement = self.db.connection().prepare(
            "SELECT s.memory_id, s.inclusion, s.user_controlled, s.revision FROM agent_memory_selections s
       JOIN projection_agent_memories m ON m.memory_id = s.memory_id WHERE m.agent_id = ? ORDER BY s.memory_id",
        )?;
        let rows = statement.query_map([agent_id], |row| {
            let inclusion: String = row.get("inclusion")?;
            if inclusion != "essential" && inclusion != "searchable" {
                return Err(rusqlite::Error::InvalidParameterName("Invalid memory inclusion.".into()));
            }
            Ok(Selection {
                memory_id: row.get("memory_id")?,
                inclusion,
                user_controlled: row.get::<_, i64>("user_controlled")? == 1,
                revision: row.get("revision")?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn get_selection(&self, agent_id: &str, memory_id: &str) -> Result<Option<Selection>> {
        Ok(self.list_selections(agent_id)?.into_iter().find(|s| s.memory_id == memory_id))
    }

    pub fn selection_state(&self, agent_id: &str) -> Result<SelectionState> {
        let selections = self.list_selections(agent_id)?;
        let essential: Vec<&str> =
            selections.iter().filter(|s| s.inclusion == "essential").map(|s| s.memory_id.as_str()).collect();
        let memories = self.list(agent_id)?;
        let chosen: Vec<&Memory> = memories.iter().filter(|m| essential.contains(&m.id.as_str())).collect();
        Ok(SelectionState {
            used_bytes: essential_memory_bytes(&chosen),
            selections,
            budget_bytes: AGENT_MEMORY_CONTEXT_BUDGET_BYTES,
        })
    }

    pub fn set_inclusions(&self, agent_id: &str, changes: &[SelectionChange], actor_is_user: bool) -> Result<SelectionState> {
        self.with_memory_transaction(|| {
            if changes.len() > 25 {
                return Err(conflict());
            }
            let mut seen: Vec<&str> = Vec::new();
            let mut updates: Vec<Selection> = Vec::new();
            for change in changes {
                let current = self.get_selection(agent_id, &change.memory_id)?;
                let Some(current) = current else { return Err(conflict()) };
                if current.revision != change.expected_revision || seen.contains(&change.memory_id.as_str()) {
                    return Err(conflict());
                }
                seen.push(&change.memory_id);
                if !actor_is_user && (current.user_controlled || change.inclusion == "automatic") {
                    return Err(memory_error(
                        "user-controlled",
                        "The user controls this memory selection. Keep the user's choice.",
                    ));
                }
                updates.push(Selection {
                    memory_id: change.memory_id.clone(),
                    inclusion: if change.inclusion == "automatic" { current.inclusion.clone() } else { change.inclusion.clone() },
                    user_controlled: actor_is_user && change.inclusion != "automatic",
                    revision: current.revision + 1,
                });
            }
            let essential_ids: Vec<String> = self
                .list_selections(agent_id)?
                .into_iter()
                .map(|entry| updates.iter().find(|u| u.memory_id == entry.memory_id).cloned().unwrap_or(entry))
                .filter(|entry| entry.inclusion == "essential")
                .map(|entry| entry.memory_id)
                .collect();
            let memories = self.list(agent_id)?;
            let chosen: Vec<&Memory> = memories.iter().filter(|m| essential_ids.contains(&m.id)).collect();
            if essential_memory_bytes(&chosen) > AGENT_MEMORY_CONTEXT_BUDGET_BYTES {
                return Err(budget());
            }
            for selection in &updates {
                self.db.connection().execute(
                    "UPDATE agent_memory_selections SET inclusion = ?, user_controlled = ?, revision = ? WHERE memory_id = ?",
                    params![selection.inclusion, selection.user_controlled as i64, selection.revision, selection.memory_id],
                )?;
            }
            self.selection_state(agent_id)
        })
    }

    fn assert_budget(&self, agent_id: &str) -> Result<()> {
        if self.selection_state(agent_id)?.used_bytes > AGENT_MEMORY_CONTEXT_BUDGET_BYTES {
            return Err(budget());
        }
        Ok(())
    }

    fn merged_selection(&self, agent_id: &str, source_id: &str, target_id: &str) -> Result<Selection> {
        let (Some(source), Some(target)) = (self.get_selection(agent_id, source_id)?, self.get_selection(agent_id, target_id)?)
        else {
            return Err(gone());
        };
        if source.user_controlled && target.user_controlled && source.inclusion != target.inclusion {
            return Err(conflict());
        }
        if target.user_controlled {
            return Ok(target);
        }
        if source.user_controlled {
            return Ok(Selection { memory_id: target_id.to_string(), ..source });
        }
        let inclusion = if source.inclusion == "essential" { "essential".to_string() } else { target.inclusion.clone() };
        Ok(Selection { inclusion, ..target })
    }

    /// `AgentMemoryStore.save` (selection rules) around the base `MemoryStore.save`.
    pub fn save(&self, agent_id: &str, input: &SaveInput) -> Result<Memory> {
        self.with_memory_transaction(|| {
            let trimmed = js_trim(&input.text).to_string();
            let duplicate = match &input.memory_id {
                Some(id) => self.list(agent_id)?.into_iter().find(|m| &m.id != id && m.text == trimmed),
                None => None,
            };
            let merge = match (&input.memory_id, &duplicate) {
                (Some(id), Some(dup)) => Some(self.merged_selection(agent_id, id, &dup.id)?),
                _ => None,
            };
            if let (None, Some(id)) = (&duplicate, &input.memory_id)
                && self.get_selection(agent_id, id)?.is_some_and(|s| s.inclusion == "essential")
            {
                let essential: Vec<String> = self
                    .list_selections(agent_id)?
                    .into_iter()
                    .filter(|e| e.inclusion == "essential")
                    .map(|e| e.memory_id)
                    .collect();
                let proposed: Vec<Memory> = self
                    .list(agent_id)?
                    .into_iter()
                    .filter(|m| essential.contains(&m.id))
                    .map(|m| if &m.id == id { Memory { text: trimmed.clone(), origin: input.origin.clone(), ..m } } else { m })
                    .collect();
                let refs: Vec<&Memory> = proposed.iter().collect();
                if essential_memory_bytes(&refs) > AGENT_MEMORY_CONTEXT_BUDGET_BYTES {
                    return Err(budget());
                }
            }
            let memory = self.base_save(agent_id, input)?;
            if let Some(merge) = merge {
                self.db.connection().execute(
                    "UPDATE agent_memory_selections SET inclusion = ?, user_controlled = ?, revision = revision + 1
           WHERE memory_id = ?",
                    params![merge.inclusion, merge.user_controlled as i64, memory.id],
                )?;
                self.assert_budget(agent_id)?;
            }
            Ok(memory)
        })
    }

    fn base_save(&self, agent_id: &str, input: &SaveInput) -> Result<Memory> {
        let text = validate_memory_text(&input.text)?;
        let normalized = text.clone();
        if let Some(duplicate) = self.find_by_normalized_text(agent_id, &normalized)?
            && Some(&duplicate.id) != input.memory_id.as_ref()
        {
            if let Some(id) = &input.memory_id {
                self.delete(agent_id, id, None)?;
            }
            if let Some(new_site) = &input.site
                && new_site.as_ref() != duplicate.site.as_ref()
            {
                return self.save(
                    agent_id,
                    &SaveInput {
                        memory_id: Some(duplicate.id.clone()),
                        text: duplicate.text.clone(),
                        origin: duplicate.origin.clone(),
                        source_turn_id: duplicate.source_turn_id.clone(),
                        site: Some(new_site.clone()),
                        ..Default::default()
                    },
                );
            }
            return Ok(duplicate);
        }
        let previous = match &input.memory_id {
            Some(id) => Some(self.get(agent_id, id)?.ok_or_else(gone)?),
            None => None,
        };
        if previous.is_none() && !input.uncapped && self.count(agent_id)? >= self.limit {
            return Err(DbError::Message(format!("An agent can have up to {} memories.", self.limit)));
        }
        let now = now_iso();
        let updated_at = match &previous {
            Some(p) if now <= p.updated_at => {
                let parsed = parse_iso_millis(&p.updated_at).ok_or_else(|| DbError::Message("Invalid time value".into()))?;
                iso_from_millis(parsed + 1)
            }
            _ => now.clone(),
        };
        let site = match &input.site {
            None => previous.as_ref().and_then(|p| p.site.clone()),
            Some(site) => site.clone(),
        }
        .filter(|s| !s.is_empty());
        let memory = Memory {
            id: previous.as_ref().map_or_else(|| uuid::Uuid::new_v4().to_string(), |p| p.id.clone()),
            text,
            origin: input.origin.clone(),
            source_turn_id: input.source_turn_id.clone(),
            created_at: previous.as_ref().map_or(now, |p| p.created_at.clone()),
            updated_at,
            site,
            agent_id: Some(agent_id.to_string()),
        };
        let event_type = format!("{AGGREGATE}.{}", if previous.is_some() { "updated" } else { "created" });
        let payload = format!(
            "{{\"memory\":{}}}",
            serde_json::to_string(&memory).map_err(|e| DbError::Message(e.to_string()))?
        );
        let command = input.command_id.clone().unwrap_or_else(|| format!("{AGGREGATE}:{event_type}:{}", uuid::Uuid::new_v4()));
        self.db.dispatch(
            &command,
            &[EventInput {
                aggregate_type: AGGREGATE.into(),
                aggregate_id: memory.id.clone(),
                event_type: event_type.clone(),
                payload_json: payload,
                occurred_at: None,
            }],
            |db, sequences| {
                db.connection().execute(
                    "INSERT INTO projection_agent_memories (
             memory_id, agent_id, text, normalized_text, origin, source_turn_id,
             created_at, updated_at, last_event_sequence, site
           ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
           ON CONFLICT(memory_id) DO UPDATE SET
             text = excluded.text,
             normalized_text = excluded.normalized_text,
             origin = excluded.origin,
             source_turn_id = excluded.source_turn_id,
             updated_at = excluded.updated_at,
             last_event_sequence = excluded.last_event_sequence, site = excluded.site",
                    params![
                        memory.id,
                        agent_id,
                        memory.text,
                        normalized,
                        memory.origin,
                        memory.source_turn_id,
                        memory.created_at,
                        memory.updated_at,
                        sequences.first().copied().unwrap_or(0),
                        memory.site
                    ],
                )?;
                // The receipt keeps what the TS dispatch callback returns: the entry without `agentId`.
                Ok(Memory { agent_id: None, ..memory.clone() })
            },
        )?;
        Ok(memory)
    }
}

fn forget_events_before(db: &CodeBotDb, memory_id: &str, deletion_sequence: i64) -> Result<()> {
    db.connection().execute(
        "DELETE FROM orchestration_command_receipts WHERE command_id IN (
       SELECT DISTINCT command_id
       FROM orchestration_events
       WHERE aggregate_type = ? AND aggregate_id = ? AND sequence < ?
     )",
        params![AGGREGATE, memory_id, deletion_sequence],
    )?;
    db.connection().execute(
        "DELETE FROM orchestration_events
     WHERE aggregate_type = ? AND aggregate_id = ? AND sequence < ?",
        params![AGGREGATE, memory_id, deletion_sequence],
    )?;
    Ok(())
}

// ---- search and paging (moved from codebot-catalog so the SQL lives in one place) ----------

pub const SEARCH_QUERY_MESSAGE: &str = "Enter one or more search words, up to 256 characters.";

/// A memory with its selection, as `AgentMemoryStore.#retrieved` returns it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RetrievedMemory {
    #[serde(flatten)]
    pub memory: Memory,
    pub inclusion: String,
    pub user_controlled: bool,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryPage {
    pub memories: Vec<RetrievedMemory>,
    pub has_more: bool,
    /// Only present on `list_page` results.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<Option<String>>,
}

fn term_pattern() -> &'static regex::Regex {
    static TERM: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"[\p{L}\p{N}\p{M}]+").expect("regex"));
    &TERM
}

impl AgentMemoryStore<'_> {
    fn retrieved(&self, agent_id: &str, memory_id: &str) -> Result<RetrievedMemory> {
        match (self.get(agent_id, memory_id)?, self.get_selection(agent_id, memory_id)?) {
            (Some(memory), Some(selection)) => Ok(RetrievedMemory {
                memory,
                inclusion: selection.inclusion,
                user_controlled: selection.user_controlled,
                revision: selection.revision,
            }),
            _ => Err(gone()),
        }
    }

    /// `AgentMemoryStore.search(agentId, query, limit)`.
    pub fn search(&self, agent_id: &str, query: &str, limit: usize) -> Result<MemoryPage> {
        use std::collections::BTreeSet;
        let terms: Vec<&str> = term_pattern().find_iter(query).map(|m| m.as_str()).collect();
        if utf16_len(query) > 256 || terms.is_empty() || !(1..=10).contains(&limit) {
            return Err(memory_error("query", SEARCH_QUERY_MESSAGE));
        }
        let mut seen = BTreeSet::new();
        let mut parts: Vec<String> = Vec::new();
        for term in &terms {
            let letters: Vec<char> = term.chars().collect();
            let mut candidates = vec![format!("\"{term}\"")];
            if letters.len() >= 6 {
                let keep = 4.max(letters.len() - 3);
                candidates.push(format!("\"{}\"*", letters[..keep].iter().collect::<String>()));
            }
            for candidate in candidates {
                if seen.insert(candidate.clone()) {
                    parts.push(candidate);
                }
            }
        }
        let expression = parts.join(" OR ");
        let indexed: Vec<String> = {
            let mut statement = self.db.connection().prepare(
                "SELECT m.memory_id FROM agent_memory_search JOIN projection_agent_memories m ON m.rowid = agent_memory_search.rowid
       WHERE agent_memory_search MATCH ? AND m.agent_id = ?
       ORDER BY bm25(agent_memory_search), m.updated_at DESC, m.memory_id LIMIT ?",
            )?;
            statement
                .query_map(params![expression, agent_id, (limit + 1) as i64], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?
        };
        let ids: Vec<String> = if indexed.len() > limit {
            indexed
        } else {
            let unique: Vec<&str> = {
                let mut s = BTreeSet::new();
                terms.iter().copied().filter(|t| s.insert(*t)).collect()
            };
            let clauses = vec!["text LIKE ?"; unique.len()].join(" OR ");
            let sql = format!(
                "SELECT memory_id, text FROM projection_agent_memories
       WHERE agent_id = ? AND ({clauses})
       ORDER BY updated_at DESC, memory_id"
            );
            let mut values: Vec<rusqlite::types::Value> = vec![agent_id.to_string().into()];
            values.extend(unique.iter().map(|t| rusqlite::types::Value::from(format!("%{t}%"))));
            let mut statement = self.db.connection().prepare(&sql)?;
            let rows: Vec<(String, String)> = statement
                .query_map(rusqlite::params_from_iter(values), |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<_, _>>()?;
            let mut merged = indexed;
            for (id, text) in rows {
                if unique.iter().any(|t| unindexed_term_matches(t, &text)) && !merged.contains(&id) {
                    merged.push(id);
                }
            }
            merged.truncate(limit + 1);
            merged
        };
        let mut memories: Vec<RetrievedMemory> = Vec::new();
        let mut has_more = ids.len() > limit;
        for id in ids.iter().take(limit) {
            let memory = self.retrieved(agent_id, id)?;
            memories.push(memory);
            let probe = serde_json::json!({ "memories": memories, "hasMore": false }).to_string();
            if probe.len() > AGENT_MEMORY_CONTEXT_BUDGET_BYTES {
                memories.pop();
                has_more = true;
                break;
            }
        }
        Ok(MemoryPage { memories, has_more, next_cursor: None })
    }

    /// `AgentMemoryStore.listPage(agentId, after)`.
    pub fn list_page(&self, agent_id: &str, after: Option<&str>) -> Result<MemoryPage> {
        let ids: Vec<String> = {
            let mut statement = self.db.connection().prepare(
                "SELECT memory_id FROM projection_agent_memories WHERE agent_id = ? AND (? IS NULL OR memory_id > ?)
       ORDER BY memory_id LIMIT 26",
            )?;
            statement.query_map(params![agent_id, after, after], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?
        };
        let mut has_more = ids.len() > 25;
        let mut memories: Vec<RetrievedMemory> = Vec::new();
        for id in ids.iter().take(25) {
            let memory = self.retrieved(agent_id, id)?;
            memories.push(memory);
            let probe = serde_json::json!({ "memories": memories, "hasMore": true, "nextCursor": id }).to_string();
            if probe.len() > AGENT_MEMORY_CONTEXT_BUDGET_BYTES {
                memories.pop();
                has_more = true;
                break;
            }
        }
        let next = if has_more { memories.last().map(|m| m.memory.id.clone()) } else { None };
        Ok(MemoryPage { memories, has_more, next_cursor: Some(next) })
    }
}

// ---- unindexed (CJK and similar) term matching --------------------------------------------

fn is_unspaced_script(c: char) -> bool {
    matches!(c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x20000..=0x2A6DF | 0x2A700..=0x2EBEF | 0x30000..=0x323AF | 0xF900..=0xFAFF | 0x2E80..=0x2FDF | 0x3005 | 0x3007 | 0x3021..=0x3029 | 0x3038..=0x303B // Han
        | 0x3041..=0x3096 | 0x309D..=0x309F | 0x1B001..=0x1B11F | 0x1F200 // Hiragana
        | 0x30A1..=0x30FA | 0x30FD..=0x30FF | 0x31F0..=0x31FF | 0x32D0..=0x32FE | 0x3300..=0x3357 | 0xFF66..=0xFF6F | 0xFF71..=0xFF9D // Katakana
        | 0x1100..=0x11FF | 0x3131..=0x318E | 0xA960..=0xA97C | 0xAC00..=0xD7A3 | 0xD7B0..=0xD7FB | 0xFFA0..=0xFFDC // Hangul
        | 0x0E01..=0x0E3A | 0x0E40..=0x0E5B // Thai
        | 0x0E81..=0x0EDF // Lao
        | 0x1780..=0x17FF | 0x19E0..=0x19FF // Khmer
        | 0x1000..=0x109F | 0xA9E0..=0xA9FE | 0xAA60..=0xAA7F // Myanmar
    )
}

fn is_edge(c: char) -> bool {
    is_unspaced_script(c) || !(c.is_alphanumeric() || is_mark(c))
}

fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x064B..=0x065F | 0x0900..=0x0903 | 0x093A..=0x094F | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0x3099..=0x309A)
}

/// `unindexedTermMatcher(term).pattern.test(text)`: a term made of unspaced-script letters matches anywhere;
/// any other term matches only when it touches unspaced-script text (the index covers the rest).
pub fn unindexed_term_matches(term: &str, text: &str) -> bool {
    let needle: Vec<char> = term.to_lowercase().chars().collect();
    let hay: Vec<char> = text.to_lowercase().chars().collect();
    if needle.is_empty() {
        return true;
    }
    let spaced_contains = |at: usize| hay[at..at + needle.len()] == needle[..];
    if term.chars().any(is_unspaced_script) {
        return hay.windows(needle.len()).any(|w| w == &needle[..]);
    }
    if hay.len() < needle.len() {
        return false;
    }
    (0..=hay.len() - needle.len()).any(|at| {
        if !spaced_contains(at) {
            return false;
        }
        let before = at.checked_sub(1).map(|i| hay[i]);
        let after = hay.get(at + needle.len()).copied();
        let a = before.is_some_and(is_unspaced_script) && after.is_none_or(is_edge);
        let b = before.is_none_or(is_edge) && after.is_some_and(is_unspaced_script);
        a || b
    })
}

// ---- selection initialisation and the atomic "remember" commit --------------------------------

/// What `AgentMemories.#commitRemember` needs (a staged `remember` tool call).
#[derive(Debug, Clone, Default)]
pub struct RememberCommit {
    pub agent_id: String,
    pub memory_id: Option<String>,
    pub text: String,
    pub source_turn_id: String,
    pub expected_selection_revision: Option<i64>,
    /// `(memoryId, expectedRevision)` of the duplicate the model saw.
    pub duplicate: Option<(String, i64)>,
    /// `essential` or `searchable`.
    pub inclusion: String,
    pub site: Option<String>,
    /// Ids created earlier in the same turn (a duplicate of those is allowed).
    pub created_memories: Vec<String>,
}

impl AgentMemoryStore<'_> {
    /// `initializeAgentMemorySelection` + `#assertBudget` (`AgentMemoryStore.initializeSelection`).
    pub fn initialize_selection(&self, agent_id: &str) -> Result<()> {
        self.with_memory_transaction(|| {
            struct Row {
                id: String,
                text: String,
                origin: String,
                user_controlled: bool,
                essential: bool,
            }
            let rows: Vec<Row> = {
                let mut statement = self.db.connection().prepare(
                    "SELECT m.memory_id, m.text, m.origin, s.inclusion, s.user_controlled FROM projection_agent_memories m
     LEFT JOIN agent_memory_selections s USING(memory_id) WHERE m.agent_id = ?
     ORDER BY CASE m.origin WHEN 'manual' THEN 0 ELSE 1 END, m.updated_at DESC, m.memory_id",
                )?;
                statement
                    .query_map([agent_id], |r| {
                        let inclusion: Option<String> = r.get(3)?;
                        let controlled: Option<i64> = r.get(4)?;
                        Ok(Row {
                            id: r.get(0)?,
                            text: r.get(1)?,
                            origin: r.get(2)?,
                            user_controlled: controlled == Some(1),
                            essential: inclusion.as_deref() == Some("essential"),
                        })
                    })?
                    .collect::<std::result::Result<_, _>>()?
            };
            let entry = |row: &Row| Memory {
                id: row.id.clone(),
                text: row.text.clone(),
                origin: row.origin.clone(),
                source_turn_id: None,
                created_at: String::new(),
                updated_at: String::new(),
                site: None,
                agent_id: None,
            };
            if let Some(bad) = rows.iter().find(|r| r.origin != "manual" && r.origin != "automatic") {
                return Err(DbError::Message(format!("Invalid memory origin. ({})", bad.id)));
            }
            let mut selected: Vec<Memory> = rows.iter().filter(|r| r.user_controlled && r.essential).map(entry).collect();
            for row in rows.iter().filter(|r| !r.user_controlled) {
                let memory = entry(row);
                let mut probe: Vec<&Memory> = selected.iter().collect();
                probe.push(&memory);
                let essential = essential_memory_bytes(&probe) <= AGENT_MEMORY_CONTEXT_BUDGET_BYTES;
                if essential {
                    selected.push(memory);
                }
                self.db.connection().execute(
                    "INSERT INTO agent_memory_selections(memory_id, inclusion) VALUES (?, ?)
      ON CONFLICT(memory_id) DO UPDATE SET inclusion = excluded.inclusion, revision = revision + 1
      WHERE user_controlled = 0",
                    params![row.id, if essential { "essential" } else { "searchable" }],
                )?;
            }
            self.assert_budget(agent_id)
        })
    }

    /// `AgentMemories.#commitRemember`: one transaction; a refused precondition returns `Ok(false)` and changes nothing.
    pub fn commit_remember(&self, c: &RememberCommit) -> Result<bool> {
        self.with_memory_transaction(|| {
            let agent = c.agent_id.as_str();
            let duplicate = self.list(agent)?.into_iter().find(|m| Some(&m.id) != c.memory_id.as_ref() && m.text == c.text);
            let duplicate_selection = match &duplicate {
                Some(d) => self.get_selection(agent, &d.id)?,
                None => None,
            };
            if let Some((id, revision)) = &c.duplicate {
                if duplicate.as_ref().map(|d| &d.id) != Some(id) || duplicate_selection.as_ref().map(|s| s.revision) != Some(*revision) {
                    return Ok(false);
                }
            } else if duplicate.as_ref().is_some_and(|d| !c.created_memories.contains(&d.id)) {
                return Ok(false);
            }
            if duplicate_selection.as_ref().is_some_and(|s| s.user_controlled && s.inclusion != c.inclusion) {
                return Ok(false);
            }
            if let Some(memory_id) = &c.memory_id {
                let current = self.get(agent, memory_id)?;
                let selection = self.get_selection(agent, memory_id)?;
                let (Some(current), Some(selection)) = (current, selection) else { return Ok(false) };
                if Some(selection.revision) != c.expected_selection_revision || (duplicate.is_some() && selection.user_controlled) {
                    return Ok(false);
                }
                if c.inclusion == "searchable" && selection.inclusion == "essential" {
                    self.set_inclusions(
                        agent,
                        &[SelectionChange { memory_id: current.id.clone(), inclusion: "searchable".into(), expected_revision: selection.revision }],
                        false,
                    )?;
                }
            }
            let saved = self.save_automatic(
                agent,
                c.memory_id.as_deref(),
                &c.text,
                &c.source_turn_id,
                None,
                None,
                c.site.as_deref().filter(|s| !s.is_empty()).map(Some),
            )?;
            let Some(memory) = saved else { return Ok(false) };
            let Some(selection) = self.get_selection(agent, &memory.id)? else { return Ok(false) };
            if selection.inclusion == c.inclusion || selection.user_controlled {
                return Ok(true);
            }
            let essential_ids: Vec<String> =
                self.list_selections(agent)?.into_iter().filter(|s| s.inclusion == "essential").map(|s| s.memory_id).collect();
            let mut next: Vec<Memory> = self.list(agent)?.into_iter().filter(|m| essential_ids.contains(&m.id)).collect();
            next.push(memory.clone());
            let refs: Vec<&Memory> = next.iter().collect();
            if c.inclusion == "essential" && essential_memory_bytes(&refs) > AGENT_MEMORY_CONTEXT_BUDGET_BYTES {
                return Ok(true);
            }
            self.set_inclusions(
                agent,
                &[SelectionChange { memory_id: memory.id.clone(), inclusion: c.inclusion.clone(), expected_revision: selection.revision }],
                false,
            )?;
            Ok(true)
        })
    }
}
