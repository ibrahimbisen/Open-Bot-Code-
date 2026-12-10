//! The agent memories of the host (owner REV-BD): `AgentMemories` (`src/backend/agent/agent-memories.ts`, ported as
//! `codebot_runtime::memory::agent_memories`) over the app database.
//!
//! - The memory channels of the renderer (`agentMemories`, `channelMemories`: their checks, store writes and events) are
//!   in the core (`codebot_core::agent_groups`), over the same database. What the agent service adds to them is
//!   `#stateChanged`: `conversation.unloadAgentThreads(agentId)`, so the next turn loads the agent's threads again with
//!   the new memories. The core sends `memories-changed` on the agent service's hub before the renderer gets it, so
//!   [`install`] listens there and unloads the agent's threads on the agent thread.
//! - [`Memories`] keeps the one `AgentMemories` of the service: the memory tools stage their writes per turn, the turn
//!   engine commits them at the end of a completed turn (`memories.finishTurn`, [`register_ports`]), and a person's
//!   `clearMemories` drops the staged writes of the agent (its epoch).
use crate::host::{AgentHost, ReportedError};
use codebot_runtime::memory::agent_memories::{AgentMemories, MemoryHost};
use codebot_runtime::memory::backend::{
    Actor, AgentMemory, DbMemoryBackend, MemResult, MemoryBackend, MemoryError, MemoryPage, RememberCommit,
    SaveAutomatic, Selection, SelectionChange, SelectionState,
};
use serde_json::{Map, Value};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

/// The text when the host has stopped.
const STOPPED: &str = "The agent service has stopped.";

/// The number of memories an agent may keep (`agentMemoryLimit` of the app preferences), read at each call.
pub type MemoryLimit = Arc<dyn Fn() -> usize + Send + Sync>;

/// `AgentMemories` with the storage and hooks of the host.
pub type HostAgentMemories = AgentMemories<HostMemoryBackend, HostMemoryHooks>;

/// The memories part of the host: one `AgentMemories` (its staged tool writes and its epochs), made at the first use.
pub struct Memories {
    limit: Arc<RwLock<MemoryLimit>>,
    memories: Mutex<Option<HostAgentMemories>>,
}

impl Default for Memories {
    fn default() -> Self {
        let limit: MemoryLimit = Arc::new(|| codebot_db::memory::DEFAULT_AGENT_MEMORY_LIMIT);
        Self { limit: Arc::new(RwLock::new(limit)), memories: Mutex::new(None) }
    }
}

impl Memories {
    /// Sets where the limit comes from (the app preference `agentMemoryLimit`; the default is the store's, 256).
    pub fn set_limit(&self, limit: MemoryLimit) {
        *self.limit.write().unwrap_or_else(PoisonError::into_inner) = limit;
    }

    /// Runs `work` on the service's `AgentMemories` (on the agent thread, as every change of the service's state).
    /// Never call it inside the work of another call: the memories are locked during the work.
    pub fn with<R>(&self, host: &Arc<AgentHost>, work: impl FnOnce(&mut HostAgentMemories) -> R) -> R {
        let mut slot = self.memories.lock().unwrap_or_else(PoisonError::into_inner);
        let memories = slot.get_or_insert_with(|| {
            let backend = HostMemoryBackend { host: Arc::downgrade(host), limit: Arc::clone(&self.limit) };
            AgentMemories::new(backend, HostMemoryHooks { host: Arc::downgrade(host) })
        });
        work(memories)
    }
}

/// The memory store over the host's database: each call opens the shared connection and runs the store of
/// `codebot_db::memory` (`DbMemoryBackend`), as better-sqlite3 runs each statement of `AgentMemoryBackend`.
pub struct HostMemoryBackend {
    host: Weak<AgentHost>,
    limit: Arc<RwLock<MemoryLimit>>,
}

impl HostMemoryBackend {
    fn run<T>(&self, work: impl FnOnce(&mut DbMemoryBackend<'_>) -> MemResult<T>) -> MemResult<T> {
        let host = self.host.upgrade().ok_or_else(|| MemoryError::other(STOPPED))?;
        let limit = Arc::clone(&*self.limit.read().unwrap_or_else(PoisonError::into_inner));
        host.with_db(|db| work(&mut DbMemoryBackend::with_limit(db, move || limit())))
            .map_err(|error| MemoryError::other(error.message))?
    }
}

impl MemoryBackend for HostMemoryBackend {
    fn limit(&mut self) -> usize {
        let limit = Arc::clone(&*self.limit.read().unwrap_or_else(PoisonError::into_inner));
        limit()
    }

    fn list(&mut self, agent_id: &str) -> MemResult<Vec<AgentMemory>> {
        self.run(|store| store.list(agent_id))
    }

    fn get(&mut self, agent_id: &str, memory_id: &str) -> MemResult<Option<AgentMemory>> {
        self.run(|store| store.get(agent_id, memory_id))
    }

    fn create_manual(&mut self, agent_id: &str, text: &str) -> MemResult<AgentMemory> {
        self.run(|store| store.create_manual(agent_id, text))
    }

    fn update_manual(&mut self, agent_id: &str, memory_id: &str, text: &str) -> MemResult<AgentMemory> {
        self.run(|store| store.update_manual(agent_id, memory_id, text))
    }

    fn save_automatic(&mut self, input: &SaveAutomatic) -> MemResult<Option<AgentMemory>> {
        self.run(|store| store.save_automatic(input))
    }

    fn delete(&mut self, agent_id: &str, memory_id: &str, expected_updated_at: Option<Option<&str>>) -> MemResult<bool> {
        self.run(|store| store.delete(agent_id, memory_id, expected_updated_at))
    }

    fn clear(&mut self, agent_id: &str) -> MemResult<usize> {
        self.run(|store| store.clear(agent_id))
    }

    fn duplicate(&mut self, source_agent_id: &str, target_agent_id: &str) -> MemResult<Vec<AgentMemory>> {
        self.run(|store| store.duplicate(source_agent_id, target_agent_id))
    }

    fn list_selections(&mut self, agent_id: &str) -> MemResult<Vec<Selection>> {
        self.run(|store| store.list_selections(agent_id))
    }

    fn get_selection(&mut self, agent_id: &str, memory_id: &str) -> MemResult<Option<Selection>> {
        self.run(|store| store.get_selection(agent_id, memory_id))
    }

    fn selection_state(&mut self, agent_id: &str) -> MemResult<SelectionState> {
        self.run(|store| store.selection_state(agent_id))
    }

    fn set_inclusions(&mut self, agent_id: &str, changes: &[SelectionChange], actor: Actor) -> MemResult<SelectionState> {
        self.run(|store| store.set_inclusions(agent_id, changes, actor))
    }

    fn initialize_selection(&mut self, agent_id: &str) -> MemResult<()> {
        self.run(|store| store.initialize_selection(agent_id))
    }

    fn search(&mut self, agent_id: &str, query: &str, limit: Option<usize>) -> MemResult<MemoryPage> {
        self.run(|store| store.search(agent_id, query, limit))
    }

    fn list_page(&mut self, agent_id: &str, after: Option<&str>) -> MemResult<MemoryPage> {
        self.run(|store| store.list_page(agent_id, after))
    }

    /// `withMemoryTransaction`: the whole operation on one open connection.
    fn transaction(&mut self, operation: &mut dyn FnMut(&mut dyn MemoryBackend) -> MemResult<()>) -> MemResult<()> {
        self.run(|store| store.transaction(operation))
    }

    fn commit_remember(&mut self, commit: &RememberCommit) -> MemResult<()> {
        self.run(|store| store.commit_remember(commit))
    }
}

/// What `AgentMemories` needs of the service: the agent store, the conversation runtime and `#emit` / `#emitError`.
pub struct HostMemoryHooks {
    host: Weak<AgentHost>,
}

impl MemoryHost for HostMemoryHooks {
    /// `conversation.requireKnownAgent(agentId).id`.
    fn require_known_agent(&mut self, agent_id: &str) -> Result<String, String> {
        let host = self.host.upgrade().ok_or_else(|| STOPPED.to_owned())?;
        let known = host.store().map_err(|error| error.message)?.has(agent_id);
        if known { Ok(agent_id.to_owned()) } else { Err(crate::texts::text_with("error.agent.unknown", &[("id", crate::texts::Param::Text(agent_id))])) }
    }

    fn unload_agent_threads(&mut self, agent_id: &str) {
        if let Some(host) = self.host.upgrade() {
            unload_agent_threads(&host, agent_id);
        }
    }

    fn public_thread_id(&mut self, agent_id: &str, thread_id: &str) -> String {
        let Some(host) = self.host.upgrade() else { return thread_id.to_owned() };
        host.conversation()
            .with(&host, |runtime| runtime.public_thread_id(agent_id, thread_id))
            .unwrap_or_else(|_| thread_id.to_owned())
    }

    fn emit(&mut self, event: Value) {
        if let Some(host) = self.host.upgrade() {
            host.emit(event);
        }
    }

    fn emit_error(&mut self, code: &str, error: &str, agent_id: Option<&str>) {
        if let Some(host) = self.host.upgrade() {
            host.emit_error(code, &ReportedError::error(error, None), agent_id, None, None);
        }
    }
}

/// The `agentId` of a `memories-changed` event in the hub's arguments (`[event, memberId?]`).
fn memories_changed(name: &str, args: &Value) -> Option<String> {
    let event = args.get(0).filter(|_| name == crate::host::SERVICE_EVENT)?;
    (event.get("type").and_then(Value::as_str) == Some("memories-changed"))
        .then(|| event.get("agentId").and_then(Value::as_str).map(str::to_owned))
        .flatten()
}

/// `conversation.unloadAgentThreads(agentId)` on the agent thread.
pub fn unload_agent_threads(host: &Arc<AgentHost>, agent_id: &str) {
    if let Err(error) = host.conversation().with(host, |runtime| runtime.registry.unload_agent_threads(agent_id)) {
        tracing::warn!(%error, "The agent's threads were not unloaded after a memory change.");
    }
}

/// Listens for `memories-changed` (at the host setup, `install_parts`).
pub fn install(host: &Arc<AgentHost>) {
    let weak = Arc::downgrade(host);
    host.services()
        .agent_events()
        .subscribe(move |name, args| {
            let (Some(agent_id), Some(host)) = (memories_changed(name, args), weak.upgrade()) else { return };
            host.spawn(move |host| async move { unload_agent_threads(&host, &agent_id) });
        })
        .keep();
}

/// `finishTurn(turnId, status)` as the turn engine reads it: the changes per agent (`Map<agentId, changes>` as an
/// object).
pub fn finish_turn(memories: &mut HostAgentMemories, turn_id: &str, status: &str) -> Result<Value, String> {
    let changes = memories.finish_turn(turn_id, status).map_err(|error| error.message)?;
    let mut answer = Map::new();
    for (agent_id, list) in changes {
        answer.insert(agent_id, serde_json::to_value(list).map_err(|error| error.to_string())?);
    }
    Ok(Value::Object(answer))
}

/// The turn engine's `memories.*` ports: `memories.finishTurn [turnId, status]` commits (a completed turn) or drops the
/// memory writes that the turn's tools staged, and answers the changes per agent.
pub fn register_ports(host: &Arc<AgentHost>, scope: &'static str) {
    let weak = Arc::downgrade(host);
    host.ports().answer(scope, "memories.finishTurn", move |request| {
        let host = weak.upgrade().ok_or_else(|| STOPPED.to_owned())?;
        let turn_id = request.str_arg(0)?.to_owned();
        let status = request.str_arg(1)?.to_owned();
        host.memories().with(&host, |memories| finish_turn(memories, &turn_id, &status))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_memories_changed_event_names_an_agent() {
        let event = json!([{ "type": "memories-changed", "agentId": "a1" }]);
        assert_eq!(memories_changed("event", &event).as_deref(), Some("a1"));
        assert_eq!(memories_changed("failure", &event), None);
        assert_eq!(memories_changed("event", &json!([{ "type": "channel-memories-changed", "channelId": "c1" }])), None);
        assert_eq!(memories_changed("event", &json!([{ "type": "memories-changed" }])), None);
        assert_eq!(memories_changed("event", &json!([])), None);
    }
}
