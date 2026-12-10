//! The live conversation snapshots of the host: `ConversationRuntime` (`src/backend/agent/conversation-runtime.ts`,
//! ported as `codebot_runtime::conversation_runtime`) over the app database and the agent store.
//!
//! - [`Conversation::with`] runs one call of the runtime on the agent thread. The events that the call published
//!   (`{type: "conversation", snapshot}`, ...) are sent after the call, in order, through [`AgentHost::emit`]: the
//!   TypeScript runtime calls its `emit` hook during the call; here the call ends first, so a stage of `#emit` may use
//!   the runtime again.
//! - Storage ([`HostConversationStore`]): the conversation reads and writes of `crates/db` on the shared connection,
//!   and the thread identity of the agent store ([`ThreadIdentity`], which the agent store gives at the host setup).
//! - The live snapshots of the engine ports ([`HostLiveSnapshots`]): `liveSnapshot` of the TypeScript turn route.
//! - Never call [`Conversation::with`] inside the work of another call: the runtime is locked during the work.
//!
//! Owner: RT-WIRE3.
use crate::host::AgentHost;
use crate::ports::LiveSnapshots;
use codebot_bridge::server::Registry;
use codebot_db::store::CodeBotDb;
use codebot_db::{conversation_queries, conversation_writer, thread_messages};
use codebot_runtime::conversation_runtime::{AgentThreadInfo, ConversationRuntime, ConversationStore, Res, Target};
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

pub const METHODS: &[&str] = &[];

pub fn register(_registry: &mut Registry, _host: &Arc<AgentHost>) {}

/// What the conversation runtime needs of the agent store: `store.get(agentId)` (thread id and `updatedAt`),
/// `ownsThread`, `ensureThreadIdNow` and `restoreThreadIdentity` (in memory, no write: it undoes an `ensure` in a
/// failed transaction). The agent store implements it and gives it with [`Conversation::set_identity`].
pub trait ThreadIdentity: Send + Sync {
    fn agent_thread(&self, agent_id: &str) -> Option<AgentThreadInfo>;
    fn owns_thread(&self, thread_id: &str) -> bool;
    fn ensure_thread_id_now(&self, agent_id: &str) -> Result<String, String>;
    fn restore_thread_identity(&self, agent_id: &str, thread_id: Option<&str>, updated_at: &str) -> Result<(), String>;
}

/// The storage of the runtime: the app database of the host and the agent store's thread identity.
pub struct HostConversationStore {
    host: Weak<AgentHost>,
    identity: Arc<dyn ThreadIdentity>,
}

impl HostConversationStore {
    fn db<T>(&self, work: impl FnOnce(&CodeBotDb) -> codebot_db::schema::Result<T>) -> Res<T> {
        let host = self.host.upgrade().ok_or_else(|| STOPPED.to_string())?;
        host.with_db(work).map_err(|error| error.message)?.map_err(|error| error.to_string())
    }

    fn exec(&self, statement: &str) -> Res<()> {
        self.db(|db| db.connection().execute_batch(statement).map_err(Into::into))
    }
}

impl ConversationStore for HostConversationStore {
    fn agent(&mut self, agent_id: &str) -> Option<AgentThreadInfo> {
        self.identity.agent_thread(agent_id)
    }

    fn owns_thread(&mut self, thread_id: &str) -> bool {
        self.identity.owns_thread(thread_id)
    }

    fn ensure_thread_id_now(&mut self, agent_id: &str) -> Res<String> {
        self.identity.ensure_thread_id_now(agent_id)
    }

    fn restore_thread_identity(&mut self, agent_id: &str, thread_id: Option<&str>, updated_at: &str) -> Res<()> {
        self.identity.restore_thread_identity(agent_id, thread_id, updated_at)
    }

    fn read_conversation_page_latest(&mut self, agent_id: &str, thread_id: Option<&str>, limit: usize) -> Res<Value> {
        let requested = i64::try_from(limit).unwrap_or(i64::MAX);
        self.db(|db| {
            conversation_queries::read_conversation_page(
                db.connection(),
                agent_id,
                thread_id,
                &json!({ "type": "latest" }),
                requested,
                &json!({}),
            )
        })
    }

    fn deleted_conversation_message_ids(&mut self, thread_id: &str) -> Res<Vec<String>> {
        self.db(|db| thread_messages::deleted_thread_message_ids(db.connection(), thread_id))
    }

    fn changed_conversation_messages(&mut self, thread_id: &str, messages: &[Value]) -> Res<Vec<Value>> {
        self.db(|db| conversation_writer::changed_conversation_messages(db, thread_id, messages))
    }

    fn persist_conversation_changes(&mut self, input: &Value) -> Res<i64> {
        self.db(|db| conversation_writer::persist_conversation_changes(db, input))
    }

    fn persist_streaming_message(&mut self, input: &Value) -> Res<i64> {
        self.db(|db| conversation_writer::persist_streaming_message(db, input))
    }

    fn in_transaction(&mut self) -> bool {
        self.db(|db| Ok(!db.connection().is_autocommit())).unwrap_or(false)
    }

    /// `withTransaction` (`src/backend/database/sqlite-transaction.ts`).
    fn begin_transaction(&mut self, nested: bool) -> Res<()> {
        self.exec(if nested { "SAVEPOINT codebot_savepoint" } else { "BEGIN IMMEDIATE" })
    }

    fn commit_transaction(&mut self, nested: bool) -> Res<()> {
        self.exec(if nested { "RELEASE codebot_savepoint" } else { "COMMIT" })
    }

    /// `rollback(db, nested)`: nothing when no transaction is open.
    fn rollback_transaction(&mut self, nested: bool) {
        let rolled = self.db(|db| {
            let connection = db.connection();
            if connection.is_autocommit() {
                return Ok(());
            }
            connection
                .execute_batch(if nested { "ROLLBACK TO codebot_savepoint; RELEASE codebot_savepoint" } else { "ROLLBACK" })
                .map_err(Into::into)
        });
        if let Err(error) = rolled {
            tracing::error!(%error, "The conversation transaction could not be rolled back.");
        }
    }
}

/// The conversation runtime of a host. Made at its first use, when the agent store has given its thread identity.
#[derive(Default)]
pub struct Conversation {
    identity: OnceLock<Arc<dyn ThreadIdentity>>,
    runtime: Mutex<Option<ConversationRuntime<HostConversationStore>>>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
}

/// The text while the agent store has not given its thread identity (the host setup is not done).
const NOT_READY: &str = "The agent store is not ready.";

impl Conversation {
    /// The thread identity of the agent store (once, at the host setup).
    pub fn set_identity(&self, identity: Arc<dyn ThreadIdentity>) {
        if self.identity.set(identity).is_err() {
            tracing::warn!("The thread identity of the conversation runtime was already set.");
        }
    }

    /// Runs `work` on the runtime (on the agent thread), at the clock of now, then sends the events it published, in
    /// order.
    pub fn with<R>(
        &self,
        host: &Arc<AgentHost>,
        work: impl FnOnce(&mut ConversationRuntime<HostConversationStore>) -> R,
    ) -> Result<R, String> {
        let (result, events) = {
            let mut slot = self.runtime.lock().unwrap_or_else(PoisonError::into_inner);
            let runtime = match slot.as_mut() {
                Some(runtime) => runtime,
                None => {
                    let identity = self.identity.get().cloned().ok_or_else(|| NOT_READY.to_string())?;
                    let store = HostConversationStore { host: Arc::downgrade(host), identity };
                    slot.insert(ConversationRuntime::with_default_limits(store))
                }
            };
            runtime.set_now(now_ms());
            let result = work(runtime);
            (result, runtime.take_events())
        };
        for event in events {
            host.emit(event);
        }
        Ok(result)
    }
}

/// The text when the host has stopped.
const STOPPED: &str = "The agent service has stopped.";

/// The live snapshots of the `turns` engine ports (`liveSnapshot` of `RustTurnRoute`: `conversation.ensureSnapshot`).
pub struct HostLiveSnapshots(Weak<AgentHost>);

impl HostLiveSnapshots {
    pub fn new(host: &Arc<AgentHost>) -> Self {
        Self(Arc::downgrade(host))
    }

    fn runtime<R>(&self, work: impl FnOnce(&mut ConversationRuntime<HostConversationStore>) -> R) -> Result<R, String> {
        let host = self.0.upgrade().ok_or_else(|| STOPPED.to_string())?;
        host.conversation().with(&host, work)
    }
}

/// Where `ensureSnapshot(agentId, threadId)` found its snapshot: the execution snapshot of the public thread, else the
/// agent's own.
fn live_target(runtime: &ConversationRuntime<HostConversationStore>, agent_id: &str, thread_id: Option<&str>) -> Target {
    if let Some(thread) = thread_id {
        let public = runtime.registry.public_thread_for(thread).unwrap_or(thread);
        if runtime.cache().has_execution(public) {
            return Target::Execution(public.to_string());
        }
    }
    Target::Agent(agent_id.to_string())
}

fn cached(runtime: &ConversationRuntime<HostConversationStore>, target: &Target) -> Option<Value> {
    match target {
        Target::Agent(agent_id) => runtime.cache().agent_snapshot(agent_id).cloned(),
        Target::Execution(thread_id) => runtime.cache().execution_snapshot(thread_id).cloned(),
    }
}

impl LiveSnapshots for HostLiveSnapshots {
    fn resolve(&self, agent_id: &str, thread_id: Option<&str>) -> Result<(Target, Value), String> {
        self.runtime(|runtime| {
            let snapshot = runtime.ensure_snapshot(agent_id, thread_id)?;
            Ok((live_target(runtime, agent_id, thread_id), snapshot))
        })?
    }

    fn current(&self, target: &Target) -> Option<Value> {
        self.runtime(|runtime| cached(runtime, target)).ok().flatten()
    }

    fn edit(&self, target: &Target, edit: &mut dyn FnMut(&mut Map<String, Value>)) -> Option<Value> {
        self.runtime(|runtime| {
            runtime.edit_snapshot(target, |snapshot| {
                if let Some(fields) = snapshot.as_object_mut() {
                    edit(fields);
                }
                snapshot.clone()
            })
        })
        .ok()
        .flatten()
    }
}
