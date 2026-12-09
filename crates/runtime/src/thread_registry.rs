//! The thread binding tables of `ConversationRuntime` (`src/backend/agent/conversation-runtime.ts`): which agent and public
//! thread an external (provider) thread belongs to, which client has it loaded or open, and which external threads are
//! routine sessions. These are the methods that touch no snapshot cache. JS `Map` order is kept: setting an existing
//! key keeps its place, delete then set moves it to the end. Clients are opaque ids (the TS holds the client objects).
//! Replayed against the real TS class (`tests/thread_registry.rs`). State lives here, so there is no `runtime:*` method.

/// A JS `Map` with insertion order.
#[derive(Debug, Clone)]
pub struct OrderedMap<V> {
    entries: Vec<(String, V)>,
}

impl<V> Default for OrderedMap<V> {
    fn default() -> Self {
        OrderedMap { entries: Vec::new() }
    }
}

impl<V> OrderedMap<V> {
    pub fn get(&self, key: &str) -> Option<&V> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        self.entries.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    pub fn set(&mut self, key: &str, value: V) {
        match self.entries.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = value,
            None => self.entries.push((key.to_string(), value)),
        }
    }
    pub fn delete(&mut self, key: &str) {
        self.entries.retain(|(k, _)| k != key);
    }
    pub fn iter(&self) -> impl Iterator<Item = (&str, &V)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[derive(Debug, Default, Clone)]
pub struct ThreadRegistry {
    thread_to_agent: OrderedMap<String>,
    public_threads: OrderedMap<String>,
    loaded: OrderedMap<String>,
    unloaded: OrderedMap<String>,
    routine_sessions: OrderedMap<String>,
}

impl ThreadRegistry {
    pub fn agent_for_thread(&self, external: &str) -> Option<&str> {
        self.thread_to_agent.get(external).map(String::as_str)
    }

    /// `historyScope(externalThreadId, client)`: `(agentId, threadId)` when `client` has the thread open.
    pub fn history_scope(&self, external: &str, client: &str) -> Option<(String, String)> {
        let agent = self.thread_to_agent.get(external).filter(|a| !a.is_empty())?;
        let thread = self.public_threads.get(external).filter(|t| !t.is_empty())?;
        (self.open_client_for(external) == Some(client)).then(|| (agent.clone(), thread.clone()))
    }

    pub fn public_thread_for(&self, external: &str) -> Option<&str> {
        self.public_threads.get(external).map(String::as_str)
    }

    /// `bindThread`; the caller runs the `threadBound` hook afterwards.
    pub fn bind_thread(&mut self, external: &str, agent_id: &str, public_thread_id: Option<&str>) {
        if let Some(public) = public_thread_id.filter(|p| !p.is_empty()) {
            self.public_threads.set(external, public.to_string());
        }
        self.thread_to_agent.set(external, agent_id.to_string());
    }

    pub fn unbind_thread(&mut self, external: &str) {
        self.thread_to_agent.delete(external);
        self.public_threads.delete(external);
    }

    pub fn loaded_client_for(&self, external: &str) -> Option<&str> {
        self.loaded.get(external).map(String::as_str)
    }

    pub fn open_client_for(&self, external: &str) -> Option<&str> {
        self.loaded.get(external).or_else(|| self.unloaded.get(external)).map(String::as_str)
    }

    pub fn mark_thread_loaded(&mut self, external: &str, client: &str) {
        self.loaded.set(external, client.to_string());
        self.unloaded.delete(external);
    }

    pub fn unload_thread(&mut self, external: &str) {
        self.loaded.delete(external);
        self.unloaded.delete(external);
    }

    pub fn client_threads(&self, client: &str) -> Vec<String> {
        self.loaded.iter().chain(self.unloaded.iter()).filter(|(_, owner)| *owner == client).map(|(t, _)| t.to_string()).collect()
    }

    pub fn unload_client_threads(&mut self, client: &str) {
        let doomed: Vec<String> = self.client_threads(client);
        for t in doomed {
            if self.loaded.get(&t).map(String::as_str) == Some(client) {
                self.loaded.delete(&t);
            }
            if self.unloaded.get(&t).map(String::as_str) == Some(client) {
                self.unloaded.delete(&t);
            }
        }
    }

    /// `unloadAgentThreads`: loaded threads of the agent become unloaded (same client).
    pub fn unload_agent_threads(&mut self, agent_id: &str) {
        let threads: Vec<String> = self.thread_to_agent.iter().filter(|(_, owner)| *owner == agent_id).map(|(t, _)| t.to_string()).collect();
        for t in threads {
            let Some(client) = self.loaded.get(&t).cloned() else { continue };
            self.loaded.delete(&t);
            self.unloaded.set(&t, client);
        }
    }

    pub fn open_agent_threads(&self, agent_id: &str) -> Vec<(String, String)> {
        self.thread_to_agent
            .iter()
            .filter(|(_, owner)| *owner == agent_id)
            .filter_map(|(t, _)| self.open_client_for(t).map(|c| (t.to_string(), c.to_string())))
            .collect()
    }

    pub fn register_routine_session(&mut self, agent_id: &str, external: &str) {
        self.routine_sessions.set(external, agent_id.to_string());
    }

    pub fn forget_routine_session(&mut self, external: &str) {
        self.routine_sessions.delete(external);
    }

    /// The newest routine session of the agent bound to the public thread.
    pub fn routine_session(&self, agent_id: &str, public_thread_id: &str) -> Option<String> {
        let mut newest = None;
        for (external, owner) in self.routine_sessions.iter() {
            if owner == agent_id && self.public_threads.get(external).map(String::as_str) == Some(public_thread_id) {
                newest = Some(external.to_string());
            }
        }
        newest
    }

    pub fn has_routine_session(&self, agent_id: &str) -> bool {
        self.routine_sessions.iter().any(|(_, owner)| owner == agent_id)
    }

    pub fn is_routine_session(&self, external: &str) -> bool {
        self.routine_sessions.has(external)
    }

    pub fn clear_loaded_threads(&mut self) {
        self.loaded.clear();
        self.unloaded.clear();
    }

    /// The routine-session part of `forgetAgent`.
    pub fn forget_agent_routine_sessions(&mut self, agent_id: &str) {
        let doomed: Vec<String> = self.routine_sessions.iter().filter(|(_, owner)| *owner == agent_id).map(|(t, _)| t.to_string()).collect();
        for t in doomed {
            self.routine_sessions.delete(&t);
        }
    }
}
