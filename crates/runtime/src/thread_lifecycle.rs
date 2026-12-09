//! Thread lifecycle (`src/backend/agent/thread-lifecycle.ts`), rotation and handoff part: the provider handoff of a new
//! session (`buildProviderHandoff`), the check whether a session rotates (`rotatesSession`), retiring and rotating a provider
//! session (`retireProviderSession`, `rotateProviderSession`, `dropRefusedProviderSession`) and the pending-handoff table.
//! Not covered (they stay on the TS side): thread start and resume parameters (`startProviderThread`, `threadParams`,
//! MCP and instruction building), runtime refresh, idle release, routine threads (`startRoutineThread`,
//! `addRoutineDigest`) and the work-step files. The first two of those are reached through the ports `threads.startProviderThread`,
//! `threads.readWorkSteps`, `threads.saveWorkSteps` and `threads.capturedWorkSteps`.
//!
//! Like the turn loop, everything outside this state goes through [`TurnPorts::call`], named `dep.method` as the recorder
//! (`tools/record-thread-lifecycle.ts`) logs it. The history packet itself is in [`handoff_history`].
pub mod handoff_history;

use crate::redaction::Redactor;
use crate::turn_lifecycle::util::{ga, gs};
use crate::turn_lifecycle::{PortError, TurnError, TurnPorts};
use handoff_history::{HandoffHistory, HistoryDatabase, Names, Steps, has_earlier_chat, read_handoff_history, render_provider_handoff, unsent_handoff};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub type Res<T> = Result<T, TurnError>;

fn call(ports: &mut dyn TurnPorts, name: &str, args: &[Value]) -> Res<Value> {
    Ok(ports.call(name, args)?)
}

fn call_bool(ports: &mut dyn TurnPorts, name: &str, args: &[Value]) -> Res<bool> {
    Ok(call(ports, name, args)?.as_bool().unwrap_or(false))
}

/// The history database of the handoff code, reached through the `store.database.readAgentHistory` port.
struct PortDatabase<'a> {
    ports: &'a mut dyn TurnPorts,
}

impl HistoryDatabase for PortDatabase<'_> {
    fn read_agent_history(&mut self, agent_id: &str, thread_id: &str, selection: &Value) -> Result<Value, PortError> {
        self.ports.call("store.database.readAgentHistory", &[json!(agent_id), json!(thread_id), selection.clone()])
    }
}

#[derive(Default)]
pub struct ThreadLifecycle {
    pending_handoffs: HashMap<String, String>,
    given_turn_context: HashSet<String>,
    given_rules: HashSet<String>,
}

impl ThreadLifecycle {
    pub fn new() -> Self {
        Self::default()
    }

    // ------------------------------------------------------------------ pending handoffs

    /// `consumePendingHandoff(threadId)`: the handoff of a session that waits for its first turn.
    pub fn consume_pending_handoff(&self, external_thread_id: &str) -> Option<&str> {
        self.pending_handoffs.get(external_thread_id).map(String::as_str)
    }

    /// The writer side of the table (`#pendingHandoffs.set` in `startProviderThread`).
    pub fn set_pending_handoff(&mut self, external_thread_id: &str, handoff: &str) {
        self.pending_handoffs.insert(external_thread_id.to_string(), handoff.to_string());
    }

    /// `deletePendingHandoff(threadId, sent)`: drop what the turn sent. The file work goes through the ports
    /// `threads.removeHandoffFile(threadId)` and `threads.writeHandoffFile(threadId, text)`.
    pub fn delete_pending_handoff(&mut self, ports: &mut dyn TurnPorts, thread_id: &str, sent: Option<&str>) -> Res<()> {
        let Some(current) = self.pending_handoffs.get(thread_id).cloned() else { return Ok(()) };
        let rest = unsent_handoff(&current, sent);
        if rest.as_deref() == Some(current.as_str()) {
            return Ok(());
        }
        match rest {
            None => {
                call(ports, "threads.removeHandoffFile", &[json!(thread_id)])?;
                self.pending_handoffs.remove(thread_id);
            }
            Some(rest) => {
                call(ports, "threads.writeHandoffFile", &[json!(thread_id), json!(rest)])?;
                self.pending_handoffs.insert(thread_id.to_string(), rest);
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------ sessions

    fn agent_of(ports: &mut dyn TurnPorts, agent_id: &str) -> Res<Option<Value>> {
        let agents = call(ports, "store.list", &[])?;
        Ok(agents.as_array().and_then(|list| list.iter().find(|a| gs(a, "id") == Some(agent_id)).cloned()))
    }

    /// `#channelThread` or the agent's own thread: only those rotate.
    fn rotating_thread(ports: &mut dyn TurnPorts, agent: &Value, agent_id: &str, external_thread_id: &str) -> Res<Option<String>> {
        let public = call(ports, "conversation.publicThreadId", &[json!(agent_id), json!(external_thread_id)])?;
        let public = public.as_str().unwrap_or("").to_string();
        if Some(public.as_str()) != gs(agent, "threadId") && !call_bool(ports, "options.channelThread", &[json!(public)])? {
            return Ok(None);
        }
        Ok(Some(public))
    }

    /// `rotatesSession(agentId, externalThreadId)`.
    pub fn rotates_session(&self, ports: &mut dyn TurnPorts, agent_id: &str, external_thread_id: &str) -> Res<bool> {
        let Some(agent) = Self::agent_of(ports, agent_id)? else { return Ok(false) };
        let Some(public) = Self::rotating_thread(ports, &agent, agent_id, external_thread_id)? else { return Ok(false) };
        let session = call(ports, "store.database.activeProviderSession", &[json!(public), agent["provider"].clone()])?;
        Ok(gs(&session, "externalSessionId") == Some(external_thread_id))
    }

    /// `retireProviderSession(agent, externalThreadId)`.
    pub fn retire_provider_session(&mut self, ports: &mut dyn TurnPorts, agent: &Value, external_thread_id: &str) -> Res<()> {
        let agent_id = gs(agent, "id").unwrap_or("");
        let public = call(ports, "conversation.publicThreadId", &[json!(agent_id), json!(external_thread_id)])?;
        let session = call(ports, "store.database.activeProviderSession", &[public.clone(), agent["provider"].clone()])?;
        if gs(&session, "externalSessionId") != Some(external_thread_id) {
            return Ok(());
        }
        call(ports, "store.database.deactivateProviderSessions", &[public])?;
        call(ports, "conversation.unbindThread", &[json!(external_thread_id)])?;
        call(ports, "conversation.unloadThread", &[json!(external_thread_id)])?;
        self.given_turn_context.remove(external_thread_id);
        self.given_rules.remove(external_thread_id);
        call(ports, "compaction.forgetThread", &[json!(external_thread_id)])?;
        self.pending_handoffs.remove(external_thread_id);
        Ok(())
    }

    /// `#releaseProviderSession(externalThreadId)` with the open client of the thread.
    fn release_provider_session(&mut self, ports: &mut dyn TurnPorts, external_thread_id: &str) -> Res<()> {
        self.given_turn_context.remove(external_thread_id);
        self.given_rules.remove(external_thread_id);
        let client = call(ports, "conversation.openClientFor", &[json!(external_thread_id)])?;
        if client.is_null() {
            return Ok(());
        }
        if let Err(PortError(_)) = ports.call("client.releaseThread", &[json!(external_thread_id), json!(false)]) {
            call(ports, "hooks.logReleaseFailure", &[client.get("provider").cloned().unwrap_or(Value::Null)])?;
        }
        Ok(())
    }

    /// `rotateProviderSession(agentId, client, externalThreadId)`: the id of the new external session, or `None` when the
    /// session is not the active one of the agent's own thread.
    pub fn rotate_provider_session(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, client_provider: &str, external_thread_id: &str) -> Res<Option<String>> {
        let Some(agent) = Self::agent_of(ports, agent_id)? else { return Ok(None) };
        let Some(public) = Self::rotating_thread(ports, &agent, agent_id, external_thread_id)? else { return Ok(None) };
        let session = call(ports, "store.database.activeProviderSession", &[json!(public), json!(client_provider)])?;
        if gs(&session, "externalSessionId") != Some(external_thread_id) {
            return Ok(None);
        }
        let steps = call(ports, "threads.readWorkSteps", &[session.clone()])?;
        if !steps.is_null() {
            call(ports, "threads.saveWorkSteps", &[session, steps])?;
        }
        self.release_provider_session(ports, external_thread_id)?;
        self.retire_provider_session(ports, &agent, external_thread_id)?;
        let started = call(ports, "threads.startProviderThread", &[agent, json!(public)])?;
        Ok(started.as_str().map(str::to_string))
    }

    /// `dropRefusedProviderSession(agentId, externalThreadId)`.
    pub fn drop_refused_provider_session(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, external_thread_id: &str) -> Res<()> {
        let Some(agent) = Self::agent_of(ports, agent_id)? else { return Ok(()) };
        self.release_provider_session(ports, external_thread_id)?;
        self.retire_provider_session(ports, &agent, external_thread_id)?;
        call(ports, "hooks.logRecovery", &[json!(agent_id), agent["provider"].clone(), json!("replaced")])?;
        Ok(())
    }

    // ------------------------------------------------------------------ handoff

    /// `buildProviderHandoff(agentId, threadId)`: the history packet for the first turn of a new provider session, or `None`.
    pub fn build_provider_handoff(&self, ports: &mut dyn TurnPorts, redactor: &Redactor, agent_id: &str, thread_id: &str) -> Res<Option<String>> {
        if call_bool(ports, "conversation.isExecutionThread", &[json!(thread_id)])? && !call_bool(ports, "conversation.isTaskThread", &[json!(thread_id)])? {
            return Ok(None);
        }
        let sessions = call(ports, "store.database.listProviderSessions", &[json!(thread_id)])?;
        let branch = call_bool(ports, "conversation.isTaskThread", &[json!(thread_id)])? && call_bool(ports, "options.branchThread", &[json!(thread_id)])?;
        if ga(&json!({ "s": sessions }), "s").is_empty() && !branch && !call_bool(ports, "options.importedHistory", &[json!(thread_id)])? {
            return Ok(None);
        }
        let agents = call(ports, "store.list", &[])?;
        let names: Names = ga(&json!({ "a": agents }), "a").iter().filter_map(|a| Some((gs(a, "id")?.to_string(), gs(a, "name")?.to_string()))).collect();
        let history: HandoffHistory = read_handoff_history(redactor, &mut PortDatabase { ports }, agent_id, thread_id, &names)?;
        let mut captures: HashMap<String, Option<HashMap<String, String>>> = HashMap::new();
        let mut steps: Steps = HashMap::new();
        let mut turns: HashSet<String> = HashSet::new();
        for row in &history.recent {
            let provider_session = gs(row, "providerSessionId");
            let session = sessions.as_array().and_then(|list| list.iter().find(|s| gs(s, "id") == provider_session && provider_session.is_some()).cloned());
            let turn_id = gs(&row["message"], "turnId").filter(|t| !t.is_empty());
            let (Some(session), Some(turn_id)) = (session, turn_id) else { continue };
            let session_id = gs(&session, "id").unwrap_or("").to_string();
            if !turns.insert(format!("{session_id}:{turn_id}")) {
                continue;
            }
            if !captures.contains_key(&session_id) {
                let captured = call(ports, "threads.capturedWorkSteps", &[session.clone()])?;
                let map = captured.as_object().map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect());
                captures.insert(session_id.clone(), map);
            }
            if let Some(text) = captures.get(&session_id).and_then(Option::as_ref).and_then(|m| m.get(turn_id)).filter(|t| !t.is_empty()) {
                steps.insert(gs(&row["message"], "id").unwrap_or("").to_string(), text.clone());
            }
        }
        let earlier_chat = has_earlier_chat(&mut PortDatabase { ports }, agent_id, thread_id, history.reset_message_id.as_deref())?;
        render_provider_handoff(redactor, &history, &names, &steps, branch, earlier_chat).map_err(TurnError::Port)
    }
}
