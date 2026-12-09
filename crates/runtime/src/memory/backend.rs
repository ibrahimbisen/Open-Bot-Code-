//! The agent-memory store as the agent code uses it (`AgentMemoryBackend` of `agent-memory-backend.ts`).
//!
//! [`MemoryBackend`] is the seam. The replay tests plug a scripted backend in (recorded TypeScript results);
//! [`DbMemoryBackend`] (feature `memory-db`) runs on `codebot_db::memory::AgentMemoryStore`.
//! All calls are blocking and short (SQLite), like the TypeScript ones.

use crate::js_text::utf16_len;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const AGENT_MEMORY_CONTEXT_BUDGET_BYTES: usize = 8192;
pub const AGENT_MEMORY_TEXT_MAX: usize = 500;
pub const IDENTIFIER_MAX: usize = 128;

/// A failure of the store. `selection` marks the TypeScript `AgentMemorySelectionError` (its message is for the model);
/// any other failure shows the generic "memory operation failed" text in a tool answer.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryError {
    pub selection: bool,
    pub message: String,
}

impl MemoryError {
    pub fn selection(message: impl Into<String>) -> Self {
        Self {
            selection: true,
            message: message.into(),
        }
    }
    pub fn other(message: impl Into<String>) -> Self {
        Self {
            selection: false,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for MemoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub type MemResult<T> = Result<T, MemoryError>;

/// `AgentMemory` (a `MemoryEntry` plus its agent). Key order is the TypeScript object order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMemory {
    pub id: String,
    pub text: String,
    /// `automatic` or `manual`.
    pub origin: String,
    pub source_turn_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    pub agent_id: String,
}

/// `AgentMemorySelection`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub memory_id: String,
    /// `essential` or `searchable`.
    pub inclusion: String,
    pub user_controlled: bool,
    pub revision: i64,
}

/// `AgentMemorySelectionState`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionState {
    pub selections: Vec<Selection>,
    pub used_bytes: usize,
    pub budget_bytes: usize,
}

/// `AgentMemorySelectionChange`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionChange {
    pub memory_id: String,
    /// `essential`, `searchable` or `automatic`.
    pub inclusion: String,
    pub expected_revision: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Actor {
    User,
    Agent,
}

impl Actor {
    pub fn as_str(self) -> &'static str {
        match self {
            Actor::User => "user",
            Actor::Agent => "agent",
        }
    }
}

/// `RetrievedAgentMemory`: a memory with its selection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetrievedMemory {
    #[serde(flatten)]
    pub memory: AgentMemory,
    pub inclusion: String,
    pub user_controlled: bool,
    pub revision: i64,
}

/// `AgentMemorySearchResult` and `AgentMemoryListPage`: `next_cursor` is `Some` only for a list page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryPage {
    pub memories: Vec<RetrievedMemory>,
    pub has_more: bool,
    #[serde(
        default,
        deserialize_with = "present_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub next_cursor: Option<Option<String>>,
}

/// A key that is present (even as `null`) is `Some`.
fn present_option<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(deserializer).map(Some)
}

/// `SaveAutomaticMemoryInput`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SaveAutomatic {
    pub agent_id: String,
    pub memory_id: Option<String>,
    pub text: String,
    pub source_turn_id: String,
    pub expected_updated_at: Option<Option<String>>,
    pub expected_selection_revision: Option<i64>,
    pub site: Option<String>,
}

/// `RememberCommit`: a staged `remember` call.
#[derive(Debug, Clone, PartialEq, Default)]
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

/// `essentialMemoryBytes`: the size of the `<agent_memories>` block of these memories.
pub fn essential_memory_bytes<'a>(memories: impl IntoIterator<Item = ContextMemory<'a>>) -> usize {
    let entries: Vec<Value> = memories
        .into_iter()
        .map(|m| {
            let mut entry = serde_json::Map::new();
            entry.insert("id".into(), Value::String(m.id.into()));
            entry.insert("text".into(), Value::String(m.text.into()));
            entry.insert("origin".into(), Value::String(m.origin.into()));
            if let Some(site) = m.site.filter(|s| !s.is_empty()) {
                entry.insert("site".into(), Value::String(site.into()));
            }
            Value::Object(entry)
        })
        .collect();
    let json = serde_json::to_string(&entries).unwrap_or_default();
    format!(
        "<agent_memories count=\"{}\">\n{json}\n</agent_memories>",
        entries.len()
    )
    .len()
}

/// The fields of a memory that the context block shows (`Pick<MemoryEntry, "id" | "text" | "origin" | "site">`).
#[derive(Debug, Clone, Copy)]
pub struct ContextMemory<'a> {
    pub id: &'a str,
    pub text: &'a str,
    pub origin: &'a str,
    pub site: Option<&'a str>,
}

impl<'a> From<&'a AgentMemory> for ContextMemory<'a> {
    fn from(m: &'a AgentMemory) -> Self {
        Self {
            id: &m.id,
            text: &m.text,
            origin: &m.origin,
            site: m.site.as_deref(),
        }
    }
}

/// The store. Each method has the meaning of the method with the same name in `AgentMemoryBackend`.
pub trait MemoryBackend {
    fn limit(&mut self) -> usize;
    fn list(&mut self, agent_id: &str) -> MemResult<Vec<AgentMemory>>;
    fn get(&mut self, agent_id: &str, memory_id: &str) -> MemResult<Option<AgentMemory>>;
    fn create_manual(&mut self, agent_id: &str, text: &str) -> MemResult<AgentMemory>;
    fn update_manual(
        &mut self,
        agent_id: &str,
        memory_id: &str,
        text: &str,
    ) -> MemResult<AgentMemory>;
    fn save_automatic(&mut self, input: &SaveAutomatic) -> MemResult<Option<AgentMemory>>;
    /// `expected_updated_at`: `None` is "not given"; `Some(None)` is a given `null`.
    fn delete(
        &mut self,
        agent_id: &str,
        memory_id: &str,
        expected_updated_at: Option<Option<&str>>,
    ) -> MemResult<bool>;
    fn clear(&mut self, agent_id: &str) -> MemResult<usize>;
    fn duplicate(
        &mut self,
        source_agent_id: &str,
        target_agent_id: &str,
    ) -> MemResult<Vec<AgentMemory>>;
    fn list_selections(&mut self, agent_id: &str) -> MemResult<Vec<Selection>>;
    fn get_selection(&mut self, agent_id: &str, memory_id: &str) -> MemResult<Option<Selection>>;
    fn selection_state(&mut self, agent_id: &str) -> MemResult<SelectionState>;
    fn set_inclusions(
        &mut self,
        agent_id: &str,
        changes: &[SelectionChange],
        actor: Actor,
    ) -> MemResult<SelectionState>;
    fn initialize_selection(&mut self, agent_id: &str) -> MemResult<()>;
    /// `limit`: `None` is the default of the store (5).
    fn search(
        &mut self,
        agent_id: &str,
        query: &str,
        limit: Option<usize>,
    ) -> MemResult<MemoryPage>;
    fn list_page(&mut self, agent_id: &str, after: Option<&str>) -> MemResult<MemoryPage>;
    /// `withMemoryTransaction`: the steps of `operation` commit together or not at all.
    fn transaction(
        &mut self,
        operation: &mut dyn FnMut(&mut dyn MemoryBackend) -> MemResult<()>,
    ) -> MemResult<()>;
    /// `commitRemember` of the Rust store: the whole commit in one call. The default runs the TypeScript steps.
    fn commit_remember(&mut self, commit: &RememberCommit) -> MemResult<()> {
        commit_remember_steps(self, commit)
    }
}

/// `commitRemember(memories, commit)` without the Rust shortcut: apply one staged `remember` call in a single
/// transaction. A refused precondition changes nothing.
pub fn commit_remember_steps<B: MemoryBackend + ?Sized>(
    backend: &mut B,
    commit: &RememberCommit,
) -> MemResult<()> {
    backend.transaction(&mut |memories| {
        let created: std::collections::HashSet<&str> =
            commit.created_memories.iter().map(String::as_str).collect();
        let essential_for =
            |memories: &mut dyn MemoryBackend, agent_id: &str| -> MemResult<Vec<AgentMemory>> {
                let ids: std::collections::HashSet<String> = memories
                    .list_selections(agent_id)?
                    .into_iter()
                    .filter(|entry| entry.inclusion == "essential")
                    .map(|entry| entry.memory_id)
                    .collect();
                Ok(memories
                    .list(agent_id)?
                    .into_iter()
                    .filter(|memory| ids.contains(&memory.id))
                    .collect())
            };
        let duplicate = memories.list(&commit.agent_id)?.into_iter().find(|memory| {
            Some(&memory.id) != commit.memory_id.as_ref() && memory.text == commit.text
        });
        let duplicate_selection = match &duplicate {
            Some(d) => memories.get_selection(&commit.agent_id, &d.id)?,
            None => None,
        };
        if let Some((id, revision)) = &commit.duplicate {
            if duplicate.as_ref().map(|d| &d.id) != Some(id)
                || duplicate_selection.as_ref().map(|s| s.revision) != Some(*revision)
            {
                return Ok(());
            }
        } else if duplicate
            .as_ref()
            .is_some_and(|d| !created.contains(d.id.as_str()))
        {
            return Ok(());
        }
        if duplicate_selection
            .as_ref()
            .is_some_and(|s| s.user_controlled && s.inclusion != commit.inclusion)
        {
            return Ok(());
        }
        if let Some(memory_id) = &commit.memory_id {
            let current = memories.get(&commit.agent_id, memory_id)?;
            let selection = memories.get_selection(&commit.agent_id, memory_id)?;
            let (Some(current), Some(selection)) = (current, selection) else {
                return Ok(());
            };
            if Some(selection.revision) != commit.expected_selection_revision
                || (duplicate.is_some() && selection.user_controlled)
            {
                return Ok(());
            }
            if commit.inclusion == "searchable" && selection.inclusion == "essential" {
                memories.set_inclusions(
                    &commit.agent_id,
                    &[SelectionChange {
                        memory_id: current.id.clone(),
                        inclusion: "searchable".into(),
                        expected_revision: selection.revision,
                    }],
                    Actor::Agent,
                )?;
            }
        }
        let Some(memory) = memories.save_automatic(&SaveAutomatic {
            agent_id: commit.agent_id.clone(),
            memory_id: commit.memory_id.clone(),
            text: commit.text.clone(),
            source_turn_id: commit.source_turn_id.clone(),
            site: commit.site.clone(),
            ..Default::default()
        })?
        else {
            return Ok(());
        };
        let Some(selection) = memories.get_selection(&commit.agent_id, &memory.id)? else {
            return Ok(());
        };
        if selection.inclusion == commit.inclusion || selection.user_controlled {
            return Ok(());
        }
        let mut next = essential_for(memories, &commit.agent_id)?;
        next.push(memory.clone());
        if commit.inclusion == "essential"
            && essential_memory_bytes(next.iter().map(ContextMemory::from))
                > AGENT_MEMORY_CONTEXT_BUDGET_BYTES
        {
            return Ok(());
        }
        memories.set_inclusions(
            &commit.agent_id,
            &[SelectionChange {
                memory_id: memory.id.clone(),
                inclusion: commit.inclusion.clone(),
                expected_revision: selection.revision,
            }],
            Actor::Agent,
        )?;
        Ok(())
    })
}

/// `validateMemoryText`: the trimmed text, or the message of the error the store raises.
pub fn validate_memory_text(value: &str) -> Result<String, &'static str> {
    let text = crate::js_text::js_trim(value);
    if text.is_empty() {
        return Err("Memory text is required.");
    }
    if utf16_len(text) > AGENT_MEMORY_TEXT_MAX {
        return Err("Memory text is too long.");
    }
    Ok(text.to_string())
}

#[cfg(feature = "memory-db")]
pub use db::DbMemoryBackend;

#[cfg(feature = "memory-db")]
mod db {
    use super::*;
    use codebot_db::memory as store;
    use codebot_db::schema::DbError;
    use codebot_db::store::CodeBotDb;

    /// The memory store on `codebot_db::memory::AgentMemoryStore`. `limit` is read at each call (the user can change it).
    pub struct DbMemoryBackend<'a> {
        db: &'a CodeBotDb,
        limit: Box<dyn Fn() -> usize + 'a>,
    }

    impl<'a> DbMemoryBackend<'a> {
        pub fn new(db: &'a CodeBotDb) -> Self {
            Self {
                db,
                limit: Box::new(|| store::DEFAULT_AGENT_MEMORY_LIMIT),
            }
        }

        pub fn with_limit(db: &'a CodeBotDb, limit: impl Fn() -> usize + 'a) -> Self {
            Self {
                db,
                limit: Box::new(limit),
            }
        }

        fn store(&self) -> store::AgentMemoryStore<'a> {
            store::AgentMemoryStore::with_limit(self.db, (self.limit)())
        }
    }

    fn error(e: DbError) -> MemoryError {
        match e {
            DbError::Memory { message, .. } => MemoryError::selection(message),
            other => MemoryError::other(other.to_string()),
        }
    }

    fn memory(m: store::Memory) -> AgentMemory {
        AgentMemory {
            agent_id: m.agent_id.unwrap_or_default(),
            id: m.id,
            text: m.text,
            origin: m.origin,
            source_turn_id: m.source_turn_id,
            created_at: m.created_at,
            updated_at: m.updated_at,
            site: m.site,
        }
    }

    fn selection(s: store::Selection) -> Selection {
        Selection {
            memory_id: s.memory_id,
            inclusion: s.inclusion,
            user_controlled: s.user_controlled,
            revision: s.revision,
        }
    }

    fn state(s: store::SelectionState) -> SelectionState {
        SelectionState {
            selections: s.selections.into_iter().map(selection).collect(),
            used_bytes: s.used_bytes,
            budget_bytes: s.budget_bytes,
        }
    }

    fn page(p: store::MemoryPage) -> MemoryPage {
        MemoryPage {
            memories: p
                .memories
                .into_iter()
                .map(|r| RetrievedMemory {
                    memory: memory(r.memory),
                    inclusion: r.inclusion,
                    user_controlled: r.user_controlled,
                    revision: r.revision,
                })
                .collect(),
            has_more: p.has_more,
            next_cursor: p.next_cursor,
        }
    }

    impl MemoryBackend for DbMemoryBackend<'_> {
        fn limit(&mut self) -> usize {
            (self.limit)()
        }
        fn list(&mut self, agent_id: &str) -> MemResult<Vec<AgentMemory>> {
            Ok(self
                .store()
                .list(agent_id)
                .map_err(error)?
                .into_iter()
                .map(memory)
                .collect())
        }
        fn get(&mut self, agent_id: &str, memory_id: &str) -> MemResult<Option<AgentMemory>> {
            Ok(self
                .store()
                .get(agent_id, memory_id)
                .map_err(error)?
                .map(memory))
        }
        fn create_manual(&mut self, agent_id: &str, text: &str) -> MemResult<AgentMemory> {
            self.store()
                .create_manual(agent_id, text)
                .map(memory)
                .map_err(error)
        }
        fn update_manual(
            &mut self,
            agent_id: &str,
            memory_id: &str,
            text: &str,
        ) -> MemResult<AgentMemory> {
            self.store()
                .update_manual(agent_id, memory_id, text)
                .map(memory)
                .map_err(error)
        }
        fn save_automatic(&mut self, input: &SaveAutomatic) -> MemResult<Option<AgentMemory>> {
            let expected = input.expected_updated_at.as_ref().map(|e| e.as_deref());
            let site = input.site.as_deref().map(Some);
            self.store()
                .save_automatic(
                    &input.agent_id,
                    input.memory_id.as_deref(),
                    &input.text,
                    &input.source_turn_id,
                    expected,
                    input.expected_selection_revision,
                    site,
                )
                .map(|m| m.map(memory))
                .map_err(error)
        }
        fn delete(
            &mut self,
            agent_id: &str,
            memory_id: &str,
            expected_updated_at: Option<Option<&str>>,
        ) -> MemResult<bool> {
            self.store()
                .delete(agent_id, memory_id, expected_updated_at)
                .map_err(error)
        }
        fn clear(&mut self, agent_id: &str) -> MemResult<usize> {
            self.store().clear(agent_id).map_err(error)
        }
        fn duplicate(
            &mut self,
            source_agent_id: &str,
            target_agent_id: &str,
        ) -> MemResult<Vec<AgentMemory>> {
            Ok(self
                .store()
                .duplicate(source_agent_id, target_agent_id)
                .map_err(error)?
                .into_iter()
                .map(memory)
                .collect())
        }
        fn list_selections(&mut self, agent_id: &str) -> MemResult<Vec<Selection>> {
            Ok(self
                .store()
                .list_selections(agent_id)
                .map_err(error)?
                .into_iter()
                .map(selection)
                .collect())
        }
        fn get_selection(
            &mut self,
            agent_id: &str,
            memory_id: &str,
        ) -> MemResult<Option<Selection>> {
            Ok(self
                .store()
                .get_selection(agent_id, memory_id)
                .map_err(error)?
                .map(selection))
        }
        fn selection_state(&mut self, agent_id: &str) -> MemResult<SelectionState> {
            self.store()
                .selection_state(agent_id)
                .map(state)
                .map_err(error)
        }
        fn set_inclusions(
            &mut self,
            agent_id: &str,
            changes: &[SelectionChange],
            actor: Actor,
        ) -> MemResult<SelectionState> {
            let changes: Vec<store::SelectionChange> = changes
                .iter()
                .map(|c| store::SelectionChange {
                    memory_id: c.memory_id.clone(),
                    inclusion: c.inclusion.clone(),
                    expected_revision: c.expected_revision,
                })
                .collect();
            self.store()
                .set_inclusions(agent_id, &changes, actor == Actor::User)
                .map(state)
                .map_err(error)
        }
        fn initialize_selection(&mut self, agent_id: &str) -> MemResult<()> {
            self.store().initialize_selection(agent_id).map_err(error)
        }
        fn search(
            &mut self,
            agent_id: &str,
            query: &str,
            limit: Option<usize>,
        ) -> MemResult<MemoryPage> {
            self.store()
                .search(agent_id, query, limit.unwrap_or(5))
                .map(page)
                .map_err(error)
        }
        fn list_page(&mut self, agent_id: &str, after: Option<&str>) -> MemResult<MemoryPage> {
            self.store()
                .list_page(agent_id, after)
                .map(page)
                .map_err(error)
        }
        fn transaction(
            &mut self,
            operation: &mut dyn FnMut(&mut dyn MemoryBackend) -> MemResult<()>,
        ) -> MemResult<()> {
            // The store's own transaction runs the closure; a failure inside it rolls back and comes out as a `DbError`
            // that carries our error text, so keep the original error on the side.
            let mut failure: Option<MemoryError> = None;
            let outcome = self
                .store()
                .with_memory_transaction(|| match operation(&mut *self) {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        let message = e.message.clone();
                        let code = if e.selection {
                            DbError::Memory {
                                code: "conflict",
                                message,
                            }
                        } else {
                            DbError::Message(message)
                        };
                        failure = Some(e);
                        Err(code)
                    }
                });
            match (outcome, failure) {
                (_, Some(e)) => Err(e),
                (Err(e), None) => Err(error(e)),
                (Ok(()), None) => Ok(()),
            }
        }
        fn commit_remember(&mut self, commit: &RememberCommit) -> MemResult<()> {
            let c = store::RememberCommit {
                agent_id: commit.agent_id.clone(),
                memory_id: commit.memory_id.clone(),
                text: commit.text.clone(),
                source_turn_id: commit.source_turn_id.clone(),
                expected_selection_revision: commit.expected_selection_revision,
                duplicate: commit.duplicate.clone(),
                inclusion: commit.inclusion.clone(),
                site: commit.site.clone(),
                created_memories: commit.created_memories.clone(),
            };
            self.store().commit_remember(&c).map(|_| ()).map_err(error)
        }
    }
}
