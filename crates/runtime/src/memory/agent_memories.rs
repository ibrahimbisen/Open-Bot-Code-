//! `AgentMemories` (`agent/agent-memories.ts`): the user-facing memory operations, the five memory tools
//! (`search_memories`, `list_memories`, `set_memory_inclusion`, `remember`, `forget_memory`), the staging of tool-call
//! writes per turn, their commit when the turn completes (`finish_turn`) and the apply step of the memory review.
//!
//! A tool call only stages its change; the change commits when the turn finishes with status `completed`. The store sits
//! behind [`MemoryBackend`], the conversation runtime and the event bus behind [`MemoryHost`]. The order of the backend
//! calls is part of the behavior (the replay test compares it with the TypeScript call log).

use super::backend::*;
use super::site::{normalize_memory_site, normalize_memory_text};
use crate::js_text::{js_trim, utf16_len};
use crate::tools::zod::{self, S};
use crate::tools::{ToolCall, tool_failure, tool_result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

const NOT_FOUND: &str = "This memory no longer exists.";
const OPERATION_FAILED: &str = "The memory operation failed. Try again.";
const SELECTION_CONFLICT: &str = "The memory changed. Reload it and try again.";
const USER_CONTROLLED: &str = "The user controls this memory selection. Keep the user's choice.";
const ESSENTIAL_BUDGET: &str = "The essential memories exceed the prompt limit. Set an entry to search when needed, then try again.";
const SEARCH_QUERY: &str = "Enter one or more search words, up to 256 characters.";
const TEXT_REQUIRED: &str = "Memory text is required.";
const TEXT_TOO_LONG: &str = "Memory text is too long.";
const NIL_UUID: &str = "00000000-0000-0000-0000-000000000000";

/// The names of the memory tools of an agent (`AGENT_MEMORY_TOOLS` of the router).
pub const AGENT_MEMORY_TOOLS: [&str; 5] = [
    "search_memories",
    "list_memories",
    "set_memory_inclusion",
    "remember",
    "forget_memory",
];

/// What `AgentMemories` needs from the conversation runtime and the event bus.
pub trait MemoryHost {
    /// `requireKnownAgent(agentId).id`; the error text when the agent is unknown.
    fn require_known_agent(&mut self, agent_id: &str) -> Result<String, String>;
    fn unload_agent_threads(&mut self, agent_id: &str);
    fn public_thread_id(&mut self, agent_id: &str, thread_id: &str) -> String;
    fn emit(&mut self, event: Value);
    fn emit_error(&mut self, code: &str, error: &str, agent_id: Option<&str>);
}

/// `ConversationMemoryChange`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryChange {
    pub memory_id: String,
    /// `saved`, `updated`, `forgotten` or `notChanged`.
    pub action: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_text: Option<String>,
}

/// One memory of a review base.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEntry {
    pub memory: AgentMemory,
    pub inclusion: String,
    pub user_controlled: bool,
}

/// `MemoryReviewBase`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewBase {
    pub epoch: i64,
    pub limit: usize,
    pub essential_bytes: usize,
    pub memories: Vec<ReviewEntry>,
}

/// `MemoryReviewOperation`.
#[derive(Debug, Clone, PartialEq)]
pub enum ReviewOperation {
    Add {
        text: String,
        inclusion: String,
        site: Option<String>,
    },
    Update {
        memory_id: String,
        text: String,
        site: Option<String>,
    },
    Forget {
        memory_id: String,
    },
}

impl ReviewOperation {
    /// Read an operation from the JSON of the review answer.
    pub fn from_json(value: &Value) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        let site = value
            .get("site")
            .and_then(Value::as_str)
            .map(str::to_string);
        match value.get("type")?.as_str()? {
            "add" => Some(Self::Add {
                text: text("text")?,
                inclusion: text("inclusion")?,
                site,
            }),
            "update" => Some(Self::Update {
                memory_id: text("memoryId")?,
                text: text("text")?,
                site,
            }),
            "forget" => Some(Self::Forget {
                memory_id: text("memoryId")?,
            }),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
struct Lite {
    id: String,
    text: String,
    origin: String,
    site: Option<String>,
}

impl Lite {
    fn of(m: &AgentMemory) -> Self {
        Self {
            id: m.id.clone(),
            text: m.text.clone(),
            origin: m.origin.clone(),
            site: m.site.clone(),
        }
    }
    fn context(&self) -> ContextMemory<'_> {
        ContextMemory {
            id: &self.id,
            text: &self.text,
            origin: &self.origin,
            site: self.site.as_deref(),
        }
    }
}

/// A JavaScript `Map` with string keys: insertion order, `set` on a present key keeps its place.
#[derive(Debug, Clone)]
struct OMap<V> {
    items: Vec<(String, V)>,
}

impl<V> OMap<V> {
    fn new() -> Self {
        Self { items: Vec::new() }
    }
    fn get(&self, key: &str) -> Option<&V> {
        self.items.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    fn has(&self, key: &str) -> bool {
        self.items.iter().any(|(k, _)| k == key)
    }
    fn set(&mut self, key: String, value: V) {
        match self.items.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => self.items.push((key, value)),
        }
    }
    fn delete(&mut self, key: &str) {
        self.items.retain(|(k, _)| k != key);
    }
    fn iter(&self) -> impl Iterator<Item = &(String, V)> {
        self.items.iter()
    }
    fn len(&self) -> usize {
        self.items.len()
    }
}

#[derive(Debug, Clone)]
enum Staged {
    Selection {
        changes: Vec<SelectionChange>,
    },
    Remember(Remember),
    Forget {
        memory_id: String,
        expected_updated_at: String,
        expected_selection_revision: i64,
    },
}

#[derive(Debug, Clone)]
struct Remember {
    memory_id: Option<String>,
    text: String,
    source_turn_id: String,
    expected_updated_at: Option<String>,
    expected_selection_revision: Option<i64>,
    duplicate: Option<(String, i64)>,
    inclusion: String,
    site: Option<String>,
}

#[derive(Debug, Clone)]
struct Pending {
    call_id: String,
    agent_id: String,
    epoch: i64,
    staged: Staged,
}

impl Pending {
    fn memory_id(&self) -> Option<&str> {
        match &self.staged {
            Staged::Selection { .. } => None,
            Staged::Remember(r) => r.memory_id.as_deref(),
            Staged::Forget { memory_id, .. } => Some(memory_id),
        }
    }
}

/// `StagedMemoryFields`: the extra keys of a staged answer, in order.
#[derive(Default)]
struct Fields(Vec<(&'static str, Value)>);

impl Fields {
    fn with(mut self, key: &'static str, value: Value) -> Self {
        self.0.push((key, value));
        self
    }
}

#[derive(Debug, Clone)]
struct Projected {
    text: Option<String>,
    updated_at: Option<String>,
}

pub struct AgentMemories<B: MemoryBackend, H: MemoryHost> {
    backend: B,
    host: H,
    pending: Vec<(String, Vec<Pending>)>,
    epochs: HashMap<String, i64>,
}

type Res<T> = Result<T, MemoryError>;

fn host_error(message: String) -> MemoryError {
    MemoryError::other(message)
}

impl<B: MemoryBackend, H: MemoryHost> AgentMemories<B, H> {
    pub fn new(backend: B, host: H) -> Self {
        Self {
            backend,
            host,
            pending: Vec::new(),
            epochs: HashMap::new(),
        }
    }

    pub fn backend(&mut self) -> &mut B {
        &mut self.backend
    }

    pub fn host(&mut self) -> &mut H {
        &mut self.host
    }

    fn epoch(&self, agent_id: &str) -> i64 {
        self.epochs.get(agent_id).copied().unwrap_or(0)
    }

    fn require(&mut self, agent_id: &str) -> Res<String> {
        self.host.require_known_agent(agent_id).map_err(host_error)
    }

    pub fn limit(&mut self) -> usize {
        self.backend.limit()
    }

    pub fn list(&mut self, agent_id: &str) -> Res<Vec<AgentMemory>> {
        self.require(agent_id)?;
        self.backend.list(agent_id)
    }

    pub fn list_for(&mut self, agent_id: &str) -> Res<Vec<AgentMemory>> {
        self.backend.list(agent_id)
    }

    pub fn essential_for(&mut self, agent_id: &str) -> Res<Vec<AgentMemory>> {
        let ids: Vec<String> = self
            .backend
            .list_selections(agent_id)?
            .into_iter()
            .filter(|entry| entry.inclusion == "essential")
            .map(|entry| entry.memory_id)
            .collect();
        Ok(self
            .backend
            .list(agent_id)?
            .into_iter()
            .filter(|memory| ids.contains(&memory.id))
            .collect())
    }

    pub fn selection_state(&mut self, agent_id: &str) -> Res<SelectionState> {
        self.require(agent_id)?;
        self.backend.selection_state(agent_id)
    }

    /// `setInclusions(input)`: a person's choice.
    pub fn set_inclusions(
        &mut self,
        agent_id: &str,
        changes: &[SelectionChange],
    ) -> Res<SelectionState> {
        self.require(agent_id)?;
        let result = self
            .backend
            .set_inclusions(agent_id, changes, Actor::User)?;
        self.state_changed(agent_id)?;
        Ok(result)
    }

    pub fn initialize_selection(&mut self, agent_id: &str) -> Res<()> {
        self.require(agent_id)?;
        self.backend.initialize_selection(agent_id)?;
        self.state_changed(agent_id)
    }

    pub fn create(&mut self, agent_id: &str, text: &str) -> Res<AgentMemory> {
        self.require(agent_id)?;
        let memory = self.backend.create_manual(agent_id, text)?;
        self.state_changed(agent_id)?;
        Ok(memory)
    }

    pub fn update(&mut self, agent_id: &str, memory_id: &str, text: &str) -> Res<AgentMemory> {
        self.require(agent_id)?;
        let memory = self.backend.update_manual(agent_id, memory_id, text)?;
        self.state_changed(agent_id)?;
        Ok(memory)
    }

    pub fn delete(&mut self, agent_id: &str, memory_id: &str) -> Res<()> {
        self.require(agent_id)?;
        if !self.backend.delete(agent_id, memory_id, None)? {
            return Err(MemoryError::other(NOT_FOUND));
        }
        self.state_changed(agent_id)
    }

    pub fn clear(&mut self, agent_id: &str) -> Res<()> {
        self.require(agent_id)?;
        let next = self.epoch(agent_id) + 1;
        self.epochs.insert(agent_id.to_string(), next);
        if self.backend.clear(agent_id)? > 0 {
            self.state_changed(agent_id)?;
        }
        Ok(())
    }

    pub fn duplicate(&mut self, source_agent_id: &str, target_agent_id: &str) -> Res<()> {
        self.backend.duplicate(source_agent_id, target_agent_id)?;
        Ok(())
    }

    /// `reviewBase(agentId)`.
    pub fn review_base(&mut self, agent_id: &str) -> Res<ReviewBase> {
        let selections = self.backend.list_selections(agent_id)?;
        let memories: Vec<ReviewEntry> = self
            .backend
            .list(agent_id)?
            .into_iter()
            .map(|memory| {
                let selection = selections.iter().find(|s| s.memory_id == memory.id);
                ReviewEntry {
                    inclusion: selection.map_or("searchable".to_string(), |s| s.inclusion.clone()),
                    user_controlled: selection.is_some_and(|s| s.user_controlled),
                    memory,
                }
            })
            .collect();
        let limit = self.backend.limit();
        let essential_bytes = essential_memory_bytes(
            memories
                .iter()
                .filter(|entry| entry.inclusion == "essential")
                .map(|entry| ContextMemory::from(&entry.memory)),
        );
        Ok(ReviewBase {
            epoch: self.epoch(agent_id),
            limit,
            essential_bytes,
            memories,
        })
    }

    /// `applyReview(agentId, base, operations, turnId)`: stage every operation as a tool call, then commit them as a
    /// completed turn. Returns the changes of this agent.
    pub fn apply_review(
        &mut self,
        agent_id: &str,
        base: &ReviewBase,
        operations: &[ReviewOperation],
        turn_id: &str,
    ) -> Res<Vec<MemoryChange>> {
        if base.epoch != self.epoch(agent_id) {
            return Ok(Vec::new());
        }
        let kind = |op: &ReviewOperation| match op {
            ReviewOperation::Forget { .. } => 0,
            ReviewOperation::Update { .. } => 1,
            ReviewOperation::Add { .. } => 2,
        };
        let mut ordered: Vec<&ReviewOperation> = operations.iter().collect();
        ordered.sort_by_key(|op| kind(op)); // stable: forget, then update, then add
        let changed: Vec<&str> = operations
            .iter()
            .filter_map(|op| match op {
                ReviewOperation::Add { .. } => None,
                ReviewOperation::Update { memory_id, .. }
                | ReviewOperation::Forget { memory_id } => Some(memory_id.as_str()),
            })
            .collect();
        let saved: Vec<String> = self
            .backend
            .list(agent_id)?
            .into_iter()
            .filter(|memory| !changed.contains(&memory.id.as_str()))
            .map(|memory| memory.text)
            .collect();
        for (index, operation) in ordered.iter().enumerate() {
            if let ReviewOperation::Add { text, .. } = operation
                && saved.iter().any(|s| s == normalize_memory_text(text))
            {
                continue;
            }
            if let ReviewOperation::Update { memory_id, .. }
            | ReviewOperation::Forget { memory_id } = operation
            {
                let entry = base.memories.iter().find(|e| &e.memory.id == memory_id);
                let current = self.backend.get(agent_id, memory_id)?;
                let skip = match entry {
                    None => true,
                    Some(entry) => {
                        entry.user_controlled
                            || entry.memory.origin == "manual"
                            || current.as_ref().map(|c| c.updated_at.as_str())
                                != Some(entry.memory.updated_at.as_str())
                    }
                };
                if skip {
                    continue;
                }
            }
            let review_site = |site: &Option<String>| -> Map<String, Value> {
                let mut m = Map::new();
                if let Some(site) = site
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .and_then(normalize_memory_site)
                {
                    m.insert("site".into(), Value::String(site));
                }
                m
            };
            let (tool, arguments) = match operation {
                ReviewOperation::Forget { memory_id } => {
                    ("forget_memory", json!({ "memoryId": memory_id }))
                }
                ReviewOperation::Update {
                    memory_id,
                    text,
                    site,
                } => {
                    let mut m = Map::new();
                    m.insert("memoryId".into(), json!(memory_id));
                    m.insert("text".into(), json!(text));
                    m.extend(review_site(site));
                    ("remember", Value::Object(m))
                }
                ReviewOperation::Add {
                    text,
                    inclusion,
                    site,
                } => {
                    let mut m = Map::new();
                    m.insert("text".into(), json!(text));
                    m.insert("inclusion".into(), json!(inclusion));
                    m.extend(review_site(site));
                    ("remember", Value::Object(m))
                }
            };
            let call = ToolCall {
                thread_id: String::new(),
                turn_id: turn_id.into(),
                call_id: format!("{turn_id}:{index}"),
                owner_agent_id: None,
                namespace: None,
                tool: tool.into(),
                arguments: Some(arguments),
            };
            self.handle_tool(&call, agent_id, &|v: &str| v.to_string(), true);
        }
        let mut changes = self.finish_turn(turn_id, "completed")?;
        Ok(changes
            .iter_mut()
            .find(|(agent, _)| agent == agent_id)
            .map(|(_, c)| std::mem::take(c))
            .unwrap_or_default())
    }

    /// `handleTool(params, senderAgentId, redact, turnRunning)`: `None` when the tool is not a memory tool.
    pub fn handle_tool(
        &mut self,
        call: &ToolCall,
        sender_agent_id: &str,
        redact: &dyn Fn(&str) -> String,
        turn_running: bool,
    ) -> Option<Value> {
        match self.handle_tool_inner(call, sender_agent_id, redact, turn_running) {
            Ok(answer) => answer,
            Err(error) => {
                let message = if error.selection {
                    error.message
                } else {
                    OPERATION_FAILED.to_string()
                };
                Some(tool_failure(&message))
            }
        }
    }

    fn handle_tool_inner(
        &mut self,
        call: &ToolCall,
        sender: &str,
        redact: &dyn Fn(&str) -> String,
        turn_running: bool,
    ) -> Res<Option<Value>> {
        match call.tool.as_str() {
            "search_memories" => self.search(call, sender, redact).map(Some),
            "list_memories" => self.list_memories(call, sender, redact).map(Some),
            "set_memory_inclusion" => self
                .set_memory_inclusion(call, sender, turn_running)
                .map(Some),
            "remember" => self.remember(call, sender, turn_running).map(Some),
            "forget_memory" => self.forget_memory(call, sender, turn_running).map(Some),
            _ => Ok(None),
        }
    }

    fn search(
        &mut self,
        call: &ToolCall,
        sender: &str,
        redact: &dyn Fn(&str) -> String,
    ) -> Res<Value> {
        let schema = S::strict(vec![
            ("query", S::trimmed(1, 256)),
            ("limit", S::int().opt()), // clamped below, like the `transform` of the TypeScript schema
        ]);
        let parsed = match schema.safe_parse(Some(call.args())) {
            Ok(parsed) => parsed,
            Err(issues) => {
                let only_query = issues
                    .iter()
                    .all(|i| matches!(i.path.first(), Some(zod::Seg::Key(k)) if k == "query"));
                return Ok(tool_failure(&if only_query {
                    SEARCH_QUERY.to_string()
                } else {
                    format!(
                        "{}\nCorrect the arguments and retry.",
                        zod::prettify(&issues)
                    )
                }));
            }
        };
        let query = parsed["query"].as_str().unwrap_or_default().to_string();
        let limit = parsed
            .get("limit")
            .and_then(Value::as_f64)
            .map(|l| l.clamp(1.0, 10.0) as usize);
        let page = self.backend.search(sender, &query, limit)?;
        let (response, count) = recall_result(page, redact);
        self.emit_recall_progress(call, sender, count);
        Ok(response)
    }

    fn list_memories(
        &mut self,
        call: &ToolCall,
        sender: &str,
        redact: &dyn Fn(&str) -> String,
    ) -> Res<Value> {
        let schema = S::strict(vec![(
            "after",
            S::bounded(1, IDENTIFIER_MAX).nullable().opt(),
        )]);
        let Ok(parsed) = schema.safe_parse(Some(call.args())) else {
            return Ok(tool_failure("after must be a memory ID or null."));
        };
        let after = parsed
            .get("after")
            .and_then(Value::as_str)
            .map(str::to_string);
        let page = self.backend.list_page(sender, after.as_deref())?;
        let (response, count) = recall_result(page, redact);
        self.emit_recall_progress(call, sender, count);
        Ok(response)
    }

    fn set_memory_inclusion(
        &mut self,
        call: &ToolCall,
        sender: &str,
        turn_running: bool,
    ) -> Res<Value> {
        let schema = S::strict(vec![(
            "changes",
            S::Arr {
                item: Box::new(S::strict(vec![
                    ("memoryId", S::bounded(1, IDENTIFIER_MAX)),
                    ("inclusion", S::Enum(&["essential", "searchable"])),
                    (
                        "expectedRevision",
                        S::Num {
                            int: true,
                            gt: None,
                            gte: Some(0.0),
                            max: None,
                        },
                    ),
                ])),
                min: Some(1),
                max: Some(25),
            },
        )]);
        let Ok(parsed) = schema.safe_parse(Some(call.args())) else {
            return Ok(tool_failure(
                "Provide 1 to 25 memory selections with their current revisions.",
            ));
        };
        let changes: Vec<SelectionChange> = parsed["changes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|c| SelectionChange {
                        memory_id: c["memoryId"].as_str().unwrap_or_default().to_string(),
                        inclusion: c["inclusion"].as_str().unwrap_or_default().to_string(),
                        expected_revision: c["expectedRevision"].as_f64().unwrap_or(0.0) as i64,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut ids: Vec<&str> = Vec::new();
        let (all, mut essentials) = self.planned_context(sender, &call.turn_id, &call.call_id)?;
        for change in &changes {
            let selection = self.backend.get_selection(sender, &change.memory_id)?;
            let memory = self.backend.get(sender, &change.memory_id)?;
            let (Some(selection), Some(memory)) = (selection, memory) else {
                return Ok(tool_failure(SELECTION_CONFLICT));
            };
            if selection.revision != change.expected_revision
                || ids.contains(&change.memory_id.as_str())
            {
                return Ok(tool_failure(SELECTION_CONFLICT));
            }
            if selection.user_controlled {
                return Ok(tool_failure(USER_CONTROLLED));
            }
            ids.push(&change.memory_id);
            if change.inclusion == "essential" {
                let entry = all
                    .get(&memory.id)
                    .cloned()
                    .unwrap_or_else(|| Lite::of(&memory));
                essentials.set(memory.id.clone(), entry);
            } else {
                essentials.delete(&memory.id);
            }
        }
        if essential_memory_bytes(essentials.iter().map(|(_, m)| m.context()))
            > AGENT_MEMORY_CONTEXT_BUDGET_BYTES
        {
            return Ok(tool_failure(ESSENTIAL_BUDGET));
        }
        let epoch = self.epoch(sender);
        self.stage(
            &call.turn_id,
            Pending {
                call_id: call.call_id.clone(),
                agent_id: sender.into(),
                epoch,
                staged: Staged::Selection { changes },
            },
        );
        self.staged_result(
            &call.turn_id,
            sender,
            turn_running,
            "saved",
            Fields::default(),
        )
    }

    fn remember(&mut self, call: &ToolCall, sender: &str, turn_running: bool) -> Res<Value> {
        let args = call.args();
        let Some(map) = args.as_object() else {
            return Ok(tool_failure(TEXT_REQUIRED));
        };
        let Some(raw) = map.get("text").and_then(Value::as_str) else {
            return Ok(tool_failure(TEXT_REQUIRED));
        };
        let text = js_trim(raw).to_string();
        if text.is_empty() {
            return Ok(tool_failure(TEXT_REQUIRED));
        }
        let text_length = utf16_len(&text);
        if text_length > AGENT_MEMORY_TEXT_MAX {
            return Ok(tool_failure(&format!(
                "{TEXT_TOO_LONG} A memory has at most {AGENT_MEMORY_TEXT_MAX} characters, and this text has {text_length}. Save each fact as its own shorter memory."
            )));
        }
        let inclusion_arg = match map.get("inclusion") {
            None => None,
            Some(Value::String(s)) if s == "essential" || s == "searchable" => Some(s.as_str()),
            Some(_) => return Ok(tool_failure("inclusion must be essential or searchable.")),
        };
        let site_arg = map.get("site");
        let site = site_arg.and_then(Value::as_str).map(normalize_memory_site);
        let site_text = match (site_arg, &site) {
            (Some(v), _) if !v.is_string() => {
                return Ok(tool_failure("site must be a host name or a URL."));
            }
            (_, Some(None)) => return Ok(tool_failure("site must be a host name or a URL.")),
            (_, Some(Some(s))) => Some(s.clone()),
            _ => None,
        };
        let memory_id: Option<String> = match map.get("memoryId") {
            None => None,
            Some(Value::String(s)) if !s.is_empty() && utf16_len(s) <= IDENTIFIER_MAX => {
                Some(s.clone())
            }
            Some(_) => return Ok(tool_failure("memoryId is invalid.")),
        };
        let current = match &memory_id {
            Some(id) => self.backend.get(sender, id)?,
            None => None,
        };
        if memory_id.is_some() && current.is_none() {
            return Ok(tool_failure(&format!(
                "{NOT_FOUND} Call list_memories to read your current memories. To keep the fact, save it without memoryId."
            )));
        }
        let (all, planned_essential) =
            self.planned_context(sender, &call.turn_id, &call.call_id)?;
        let duplicate_entry = all.iter().find(|(key, memory)| {
            Some(key.as_str()) != memory_id.as_deref() && memory.text == text
        });
        let duplicate: Option<Lite> = duplicate_entry.map(|(_, m)| m.clone());
        let duplicate_key: Option<String> = duplicate_entry.map(|(k, _)| k.clone());
        let source_selection = match &current {
            Some(c) => self.backend.get_selection(sender, &c.id)?,
            None => None,
        };
        let duplicate_selection = match &duplicate {
            Some(d) => self.backend.get_selection(sender, &d.id)?,
            None => None,
        };
        let selected_id: Option<String> = duplicate
            .as_ref()
            .map(|d| d.id.clone())
            .or_else(|| current.as_ref().map(|c| c.id.clone()));
        let selected_key: Option<String> = duplicate_key
            .clone()
            .or_else(|| current.as_ref().map(|c| c.id.clone()));
        let selection = duplicate_selection
            .clone()
            .or_else(|| source_selection.clone());
        if duplicate.is_some() && source_selection.as_ref().is_some_and(|s| s.user_controlled) {
            return Ok(tool_failure(USER_CONTROLLED));
        }
        if let Some(sel) = &selection
            && sel.user_controlled
            && inclusion_arg.is_some_and(|i| i != sel.inclusion)
        {
            return Ok(tool_failure(USER_CONTROLLED));
        }
        if current.is_none()
            && let Some(dup) = &duplicate
            && selection.as_ref().is_some_and(|s| s.user_controlled)
        {
            let sel = selection.as_ref().unwrap();
            return Ok(tool_result(
                &json!({ "status": "unchanged", "memoryId": dup.id, "inclusion": sel.inclusion }),
            ));
        }
        let intended: String = match inclusion_arg {
            Some(i) => i.to_string(),
            None => match &selection {
                Some(sel) if sel.user_controlled => sel.inclusion.clone(),
                _ if selected_key
                    .as_deref()
                    .is_some_and(|k| planned_essential.has(k)) =>
                {
                    "essential".into()
                }
                _ => "searchable".into(),
            },
        };
        let mut inclusion = intended.clone();
        if inclusion == "essential" {
            let current_id = current.as_ref().map(|c| c.id.as_str());
            let mut entries: Vec<Lite> = planned_essential
                .iter()
                .filter(|(key, memory)| {
                    Some(key.as_str()) != current_id
                        && Some(key) != duplicate_key.as_ref()
                        && memory.text != text
                })
                .map(|(_, memory)| memory.clone())
                .collect();
            entries.push(Lite {
                id: selected_id.clone().unwrap_or_else(|| NIL_UUID.to_string()),
                text: text.clone(),
                origin: duplicate
                    .as_ref()
                    .map_or("automatic".to_string(), |d| d.origin.clone()),
                site: site_text
                    .clone()
                    .or_else(|| current.as_ref().and_then(|c| c.site.clone())),
            });
            if essential_memory_bytes(entries.iter().map(Lite::context))
                > AGENT_MEMORY_CONTEXT_BUDGET_BYTES
            {
                if current.is_some()
                    && source_selection
                        .as_ref()
                        .is_some_and(|s| s.inclusion == "essential")
                {
                    return Ok(tool_failure(ESSENTIAL_BUDGET));
                }
                inclusion = "searchable".into();
            }
        }
        if memory_id.is_none() {
            let projected = self.projected_memories(sender, &call.turn_id, &call.call_id)?;
            let normalized = normalize_memory_text(&text);
            let limit = self.backend.limit();
            let saved = projected.len();
            if saved >= limit
                && !projected
                    .iter()
                    .any(|(_, m)| m.text.as_deref() == Some(normalized))
            {
                let message = if saved > limit {
                    format!(
                        "You have {saved} memories, and the limit is {limit}. The user set the limit below the number of saved memories. Do not forget memories to make room. Tell the user that this memory was not saved."
                    )
                } else {
                    format!(
                        "You have {saved} of {limit} memories. To make room, update one memory by memoryId with the combined text of two related memories, then forget the other one, or forget a memory that is no longer true. Then try again."
                    )
                };
                return Ok(tool_failure(&message));
            }
        }
        let epoch = self.epoch(sender);
        self.stage(
            &call.turn_id,
            Pending {
                call_id: call.call_id.clone(),
                agent_id: sender.into(),
                epoch,
                staged: Staged::Remember(Remember {
                    memory_id: memory_id.clone(),
                    text: text.clone(),
                    source_turn_id: call.turn_id.clone(),
                    expected_updated_at: memory_id.as_ref().map(|_| {
                        current
                            .as_ref()
                            .map(|c| c.updated_at.clone())
                            .unwrap_or_default()
                    }),
                    expected_selection_revision: source_selection.as_ref().map(|s| s.revision),
                    duplicate: match (&duplicate, &duplicate_selection) {
                        (Some(d), Some(s)) => Some((d.id.clone(), s.revision)),
                        _ => None,
                    },
                    inclusion: inclusion.clone(),
                    site: site_text.clone(),
                }),
            },
        );
        let mut fields = Fields::default()
            .with(
                "memoryId",
                memory_id.clone().map_or(Value::Null, Value::String),
            )
            .with("inclusion", json!(inclusion));
        if let Some(site) = &site_text {
            fields = fields.with("site", json!(site));
        }
        if inclusion != intended {
            fields = fields.with("note", json!(ESSENTIAL_BUDGET));
        }
        self.staged_result(&call.turn_id, sender, turn_running, "saved", fields)
    }

    fn forget_memory(&mut self, call: &ToolCall, sender: &str, turn_running: bool) -> Res<Value> {
        let id = call
            .args()
            .as_object()
            .and_then(|m| m.get("memoryId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && utf16_len(s) <= IDENTIFIER_MAX);
        let Some(id) = id else {
            return Ok(tool_failure("memoryId is required."));
        };
        let Some(current) = self.backend.get(sender, id)? else {
            return Ok(tool_failure(&format!(
                "{NOT_FOUND} There is nothing to delete. Call list_memories if you need your current memory IDs."
            )));
        };
        let selection = self.backend.get_selection(sender, &current.id)?;
        if selection.as_ref().is_some_and(|s| s.user_controlled) {
            return Ok(tool_failure(&format!(
                "{USER_CONTROLLED} You cannot delete it. If the user asked to delete it, tell them in one sentence to delete it in your Memories settings: Settings, Memories, then Delete on this memory. Do not try another memory tool."
            )));
        }
        let epoch = self.epoch(sender);
        self.stage(
            &call.turn_id,
            Pending {
                call_id: call.call_id.clone(),
                agent_id: sender.into(),
                epoch,
                staged: Staged::Forget {
                    memory_id: current.id.clone(),
                    expected_updated_at: current.updated_at.clone(),
                    expected_selection_revision: selection.map_or(-1, |s| s.revision),
                },
            },
        );
        self.staged_result(
            &call.turn_id,
            sender,
            turn_running,
            "forgotten",
            Fields::default().with("memoryId", json!(current.id)),
        )
    }

    fn staged_result(
        &mut self,
        turn_id: &str,
        agent_id: &str,
        turn_running: bool,
        applied: &str,
        fields: Fields,
    ) -> Res<Value> {
        let mut body = Map::new();
        if turn_running {
            body.insert("status".into(), json!("staged"));
        } else {
            let before = self.stored_state(agent_id)?;
            self.finish_turn(turn_id, "completed")?;
            let status = if self.stored_state(agent_id)? == before {
                "unchanged"
            } else {
                applied
            };
            body.insert("status".into(), json!(status));
        }
        for (key, value) in fields.0 {
            body.insert(key.into(), value);
        }
        Ok(tool_result(&Value::Object(body)))
    }

    /// `finishTurn(turnId, status)`: commit the staged changes of a completed turn. Returns the changes per agent.
    pub fn finish_turn(
        &mut self,
        turn_id: &str,
        status: &str,
    ) -> Res<Vec<(String, Vec<MemoryChange>)>> {
        let pending = match self.pending.iter().position(|(t, _)| t == turn_id) {
            Some(i) => self.pending.remove(i).1,
            None => Vec::new(),
        };
        let mut changes: Vec<(String, Vec<MemoryChange>)> = Vec::new();
        if status != "completed" || pending.is_empty() {
            return Ok(changes);
        }
        let mut affected: Vec<String> = Vec::new();
        let mut created: Vec<String> = Vec::new();
        // "agent:memory" -> old revision -> new revision
        let mut own_revisions: HashMap<String, HashMap<i64, i64>> = HashMap::new();
        fn after_own(
            own: &HashMap<String, HashMap<i64, i64>>,
            agent_id: &str,
            memory_id: &str,
            revision: i64,
        ) -> i64 {
            let mut next = revision;
            if let Some(map) = own.get(&format!("{agent_id}:{memory_id}")) {
                while let Some(n) = map.get(&next) {
                    if *n == next {
                        break;
                    }
                    next = *n;
                }
            }
            next
        }
        for mutation in &pending {
            if mutation.epoch != self.epoch(&mutation.agent_id) {
                continue;
            }
            let agent = mutation.agent_id.as_str();
            let before = self.stored_state(agent)?;
            let previous_selections = self.backend.list_selections(agent)?;
            let previous_memory = match mutation.memory_id() {
                Some(id) if !matches!(mutation.staged, Staged::Selection { .. }) => {
                    self.backend.get(agent, id)?
                }
                _ => None,
            };
            let previous_ids: Option<Vec<String>> = match &mutation.staged {
                Staged::Remember(r) if r.memory_id.is_none() => Some(
                    self.backend
                        .list(agent)?
                        .into_iter()
                        .map(|m| m.id)
                        .collect(),
                ),
                _ => None,
            };
            let committed = (|| -> Res<()> {
                match &mutation.staged {
                    Staged::Selection { changes } => {
                        let changes: Vec<SelectionChange> = changes
                            .iter()
                            .map(|c| SelectionChange {
                                expected_revision: after_own(
                                    &own_revisions,
                                    agent,
                                    &c.memory_id,
                                    c.expected_revision,
                                ),
                                ..c.clone()
                            })
                            .collect();
                        self.backend.set_inclusions(agent, &changes, Actor::Agent)?;
                    }
                    Staged::Remember(r) => {
                        let duplicate = r.duplicate.as_ref().map(|(id, revision)| {
                            (id.clone(), after_own(&own_revisions, agent, id, *revision))
                        });
                        let expected_selection_revision =
                            match (&r.memory_id, r.expected_selection_revision) {
                                (Some(id), Some(rev)) => {
                                    Some(after_own(&own_revisions, agent, id, rev))
                                }
                                (_, rev) => rev,
                            };
                        self.backend.commit_remember(&RememberCommit {
                            agent_id: agent.to_string(),
                            memory_id: r.memory_id.clone(),
                            text: r.text.clone(),
                            source_turn_id: r.source_turn_id.clone(),
                            expected_selection_revision,
                            duplicate,
                            inclusion: r.inclusion.clone(),
                            site: r.site.clone(),
                            created_memories: created.clone(),
                        })?;
                    }
                    Staged::Forget {
                        memory_id,
                        expected_updated_at,
                        expected_selection_revision,
                    } => {
                        let first = self.backend.get_selection(agent, memory_id)?;
                        if !first.as_ref().is_some_and(|s| s.user_controlled) {
                            let second = self.backend.get_selection(agent, memory_id)?;
                            if second.map(|s| s.revision)
                                == Some(after_own(
                                    &own_revisions,
                                    agent,
                                    memory_id,
                                    *expected_selection_revision,
                                ))
                            {
                                self.backend.delete(
                                    agent,
                                    memory_id,
                                    Some(Some(expected_updated_at.as_str())),
                                )?;
                            }
                        }
                    }
                }
                Ok(())
            })();
            if let Err(error) = committed {
                self.host
                    .emit_error("memory_commit_failed", &error.message, Some(agent));
                let refused = self.refused_changes(mutation, previous_memory.as_ref())?;
                add_changes(&mut changes, agent, refused);
                continue;
            }
            for selection in self.backend.list_selections(agent)? {
                let Some(previous) = previous_selections
                    .iter()
                    .find(|e| e.memory_id == selection.memory_id)
                else {
                    if !created.contains(&selection.memory_id) {
                        created.push(selection.memory_id.clone());
                    }
                    continue;
                };
                if previous.revision == selection.revision {
                    continue;
                }
                own_revisions
                    .entry(format!("{agent}:{}", selection.memory_id))
                    .or_default()
                    .insert(previous.revision, selection.revision);
            }
            if self.stored_state(agent)? == before {
                let refused = self.refused_changes(mutation, previous_memory.as_ref())?;
                add_changes(&mut changes, agent, refused);
                continue;
            }
            if !affected.iter().any(|a| a == agent) {
                affected.push(agent.to_string());
            }
            let committed_changes = self.committed_changes(
                mutation,
                previous_memory.as_ref(),
                previous_ids.as_deref(),
            )?;
            add_changes(&mut changes, agent, committed_changes);
        }
        for agent in &affected {
            self.state_changed(agent)?;
        }
        Ok(changes)
    }

    fn refused_changes(
        &mut self,
        mutation: &Pending,
        previous: Option<&AgentMemory>,
    ) -> Res<Vec<MemoryChange>> {
        match &mutation.staged {
            Staged::Selection { .. } => Ok(Vec::new()),
            Staged::Forget { memory_id, .. } => {
                let Some(previous) = previous else {
                    return Ok(Vec::new());
                };
                if self.backend.get(&mutation.agent_id, memory_id)?.is_none() {
                    return Ok(Vec::new());
                }
                Ok(vec![MemoryChange {
                    memory_id: previous.id.clone(),
                    action: "notChanged".into(),
                    text: previous.text.clone(),
                    previous_text: None,
                }])
            }
            Staged::Remember(r) => {
                if self
                    .backend
                    .list(&mutation.agent_id)?
                    .iter()
                    .any(|m| m.text == r.text)
                {
                    return Ok(Vec::new());
                }
                let memory_id = r
                    .memory_id
                    .clone()
                    .or_else(|| r.duplicate.as_ref().map(|(id, _)| id.clone()))
                    .unwrap_or_else(|| format!("unsaved-{}", mutation.call_id));
                Ok(vec![MemoryChange {
                    memory_id: crate::js_text::utf16_head(&memory_id, IDENTIFIER_MAX),
                    action: "notChanged".into(),
                    text: r.text.clone(),
                    previous_text: None,
                }])
            }
        }
    }

    fn committed_changes(
        &mut self,
        mutation: &Pending,
        previous: Option<&AgentMemory>,
        previous_ids: Option<&[String]>,
    ) -> Res<Vec<MemoryChange>> {
        match &mutation.staged {
            Staged::Selection { .. } => Ok(Vec::new()),
            Staged::Forget { memory_id, .. } => {
                let Some(previous) = previous else {
                    return Ok(Vec::new());
                };
                if self.backend.get(&mutation.agent_id, memory_id)?.is_some() {
                    return Ok(Vec::new());
                }
                Ok(vec![MemoryChange {
                    memory_id: previous.id.clone(),
                    action: "forgotten".into(),
                    text: previous.text.clone(),
                    previous_text: None,
                }])
            }
            Staged::Remember(_) => {
                if let Some(previous) = previous {
                    let Some(current) = self.backend.get(&mutation.agent_id, &previous.id)? else {
                        return Ok(Vec::new());
                    };
                    if current.text == previous.text {
                        return Ok(Vec::new());
                    }
                    return Ok(vec![MemoryChange {
                        memory_id: current.id.clone(),
                        action: "updated".into(),
                        text: current.text.clone(),
                        previous_text: Some(previous.text.clone()),
                    }]);
                }
                Ok(self
                    .backend
                    .list(&mutation.agent_id)?
                    .into_iter()
                    .filter(|m| !previous_ids.is_some_and(|ids| ids.contains(&m.id)))
                    .map(|m| MemoryChange {
                        memory_id: m.id,
                        action: "saved".into(),
                        text: m.text,
                        previous_text: None,
                    })
                    .collect())
            }
        }
    }

    /// `#plannedContext(agentId, turnId, exceptCallId)`: all memories and the essential ones, with the staged changes of
    /// the turn applied.
    fn planned_context(
        &mut self,
        agent_id: &str,
        turn_id: &str,
        except_call_id: &str,
    ) -> Res<(OMap<Lite>, OMap<Lite>)> {
        let mut all: OMap<Lite> = OMap::new();
        for memory in self.backend.list(agent_id)? {
            all.set(memory.id.clone(), Lite::of(&memory));
        }
        let mut selected: OMap<Lite> = OMap::new();
        for memory in self.essential_for(agent_id)? {
            selected.set(memory.id.clone(), Lite::of(&memory));
        }
        let epoch = self.epoch(agent_id);
        let staged: Vec<Pending> = self
            .pending
            .iter()
            .find(|(t, _)| t == turn_id)
            .map(|(_, p)| p.clone())
            .unwrap_or_default();
        for pending in staged {
            if pending.agent_id != agent_id
                || pending.call_id == except_call_id
                || pending.epoch != epoch
            {
                continue;
            }
            match &pending.staged {
                Staged::Selection { changes } => {
                    for change in changes {
                        let memory = all.get(&change.memory_id).cloned();
                        match (change.inclusion.as_str(), memory) {
                            ("essential", Some(memory)) => selected.set(memory.id.clone(), memory),
                            _ => selected.delete(&change.memory_id),
                        }
                    }
                }
                Staged::Forget { memory_id, .. } => {
                    selected.delete(memory_id);
                    all.delete(memory_id);
                }
                Staged::Remember(r) => {
                    let duplicate = all
                        .iter()
                        .find(|(_, m)| {
                            m.text == r.text && Some(m.id.as_str()) != r.memory_id.as_deref()
                        })
                        .cloned();
                    let key = duplicate
                        .as_ref()
                        .map(|(k, _)| k.clone())
                        .or_else(|| r.memory_id.clone())
                        .unwrap_or_else(|| format!("pending:{}", pending.call_id));
                    if duplicate.is_some()
                        && let Some(id) = &r.memory_id
                    {
                        selected.delete(id);
                        all.delete(id);
                    }
                    let memory = match &duplicate {
                        Some((_, m)) => m.clone(),
                        None => Lite {
                            id: r.memory_id.clone().unwrap_or_else(|| NIL_UUID.to_string()),
                            text: r.text.clone(),
                            origin: "automatic".into(),
                            site: None,
                        },
                    };
                    all.set(key.clone(), memory.clone());
                    if r.inclusion == "essential" {
                        selected.set(key, memory);
                    } else {
                        selected.delete(&key);
                    }
                }
            }
        }
        Ok((all, selected))
    }

    /// `#storedState(agentId)`.
    fn stored_state(&mut self, agent_id: &str) -> Res<(Vec<AgentMemory>, Vec<Selection>)> {
        let memories = self.backend.list(agent_id)?;
        let selections = self.backend.list_selections(agent_id)?;
        Ok((memories, selections))
    }

    pub fn clear_pending(&mut self) {
        self.pending.clear();
    }

    /// `stateChanged(agentId)`: unload the agent's threads (their prompts hold the old memories) and tell the clients.
    pub fn state_changed(&mut self, agent_id: &str) -> Res<()> {
        let id = self.require(agent_id)?;
        self.host.unload_agent_threads(&id);
        self.host
            .emit(json!({ "type": "memories-changed", "agentId": agent_id }));
        Ok(())
    }

    /// `#projectedMemories`: the memories as they will be after the staged changes (to count against the limit).
    fn projected_memories(
        &mut self,
        agent_id: &str,
        turn_id: &str,
        except_call_id: &str,
    ) -> Res<OMap<Projected>> {
        let epoch = self.epoch(agent_id);
        let counts =
            |m: &Pending| m.agent_id == agent_id && m.epoch == epoch && m.call_id != except_call_id;
        let others: Vec<Pending> = self
            .pending
            .iter()
            .filter(|(t, _)| t != turn_id)
            .flat_map(|(_, p)| p.iter().filter(|m| counts(m)).cloned())
            .collect();
        let changed_elsewhere: Vec<String> = others
            .iter()
            .filter_map(|m| m.memory_id().map(str::to_string))
            .collect();
        let mut memories: OMap<Projected> = OMap::new();
        for memory in self.backend.list(agent_id)? {
            let projected = if changed_elsewhere.contains(&memory.id) {
                Projected {
                    text: None,
                    updated_at: None,
                }
            } else {
                Projected {
                    text: Some(normalize_memory_text(&memory.text).to_string()),
                    updated_at: Some(memory.updated_at.clone()),
                }
            };
            memories.set(memory.id, projected);
        }
        let own: Vec<Pending> = self
            .pending
            .iter()
            .find(|(t, _)| t == turn_id)
            .map(|(_, p)| p.iter().filter(|m| counts(m)).cloned().collect())
            .unwrap_or_default();
        for mutation in &own {
            match &mutation.staged {
                Staged::Selection { .. } => continue,
                Staged::Forget {
                    memory_id,
                    expected_updated_at,
                    ..
                } => {
                    if memories
                        .get(memory_id)
                        .and_then(|m| m.updated_at.as_deref())
                        == Some(expected_updated_at.as_str())
                    {
                        memories.delete(memory_id);
                    }
                }
                Staged::Remember(r) => {
                    let text = normalize_memory_text(&r.text).to_string();
                    let same: Option<String> = memories
                        .iter()
                        .find(|(_, m)| m.text.as_deref() == Some(text.as_str()))
                        .map(|(k, _)| k.clone());
                    let Some(memory_id) = &r.memory_id else {
                        if same.is_none() {
                            memories.set(
                                format!("staged:{}", mutation.call_id),
                                Projected {
                                    text: Some(text),
                                    updated_at: None,
                                },
                            );
                        }
                        continue;
                    };
                    let Some(current) = memories.get(memory_id).cloned() else {
                        continue;
                    };
                    if changed_elsewhere.contains(memory_id)
                        || (current.updated_at.is_some()
                            && r.expected_updated_at.is_some()
                            && current.updated_at != r.expected_updated_at)
                    {
                        continue;
                    }
                    if same.as_deref().is_some_and(|s| s != memory_id) {
                        memories.delete(memory_id);
                    } else {
                        memories.set(
                            memory_id.clone(),
                            Projected {
                                text: Some(text),
                                updated_at: None,
                            },
                        );
                    }
                }
            }
        }
        for mutation in &others {
            if let Staged::Remember(r) = &mutation.staged
                && r.memory_id.is_none()
            {
                memories.set(
                    format!("reserved:{}", mutation.call_id),
                    Projected {
                        text: None,
                        updated_at: None,
                    },
                );
            }
        }
        Ok(memories)
    }

    fn emit_recall_progress(&mut self, call: &ToolCall, agent_id: &str, count: usize) {
        let thread_id = self.host.public_thread_id(agent_id, &call.thread_id);
        self.host.emit(json!({
            "type": "turn-progress",
            "agentId": agent_id,
            "threadId": thread_id,
            "turnId": call.turn_id,
            "detail": format!("Searched its memories: {count} found"),
        }));
    }

    fn stage(&mut self, turn_id: &str, mutation: Pending) {
        match self.pending.iter_mut().find(|(t, _)| t == turn_id) {
            Some((_, pending)) => {
                if !pending.iter().any(|c| c.call_id == mutation.call_id) {
                    pending.push(mutation);
                }
            }
            None => self.pending.push((turn_id.to_string(), vec![mutation])),
        }
    }
}

fn add_changes(
    changes: &mut Vec<(String, Vec<MemoryChange>)>,
    agent_id: &str,
    added: Vec<MemoryChange>,
) {
    if added.is_empty() {
        return;
    }
    match changes.iter_mut().find(|(a, _)| a == agent_id) {
        Some((_, list)) => list.extend(added),
        None => changes.push((agent_id.to_string(), added)),
    }
}

/// `memoryRecallResult(result, redact)`: the answer, with entries dropped from the end until it fits the budget, and
/// the number of memories that stay.
fn recall_result(mut page: MemoryPage, redact: &dyn Fn(&str) -> String) -> (Value, usize) {
    let text = |page: &MemoryPage| redact(&serde_json::to_string(page).unwrap_or_default());
    while text(&page).len() > AGENT_MEMORY_CONTEXT_BUDGET_BYTES && !page.memories.is_empty() {
        page.memories.pop();
        page.has_more = true;
        if page.next_cursor.is_some() {
            page.next_cursor = Some(page.memories.last().map(|m| m.memory.id.clone()));
        }
    }
    let count = page.memories.len();
    (crate::tools::tool_text(&text(&page)), count)
}
