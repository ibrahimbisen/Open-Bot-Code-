//! Agent-state area (`db:agentstate.*`, switch `CODEBOT_RUST_DB_AGENTSTATE`): per-agent rows the runtime reads on every
//! turn. `waits.*` is `agent-waits/agent-wait-store.ts` (`agent_waits.rs`); `threads.*` is
//! `agent-threads/agent-thread-store.ts` (`agent_threads.rs`); `runtime.*` is the SQL of `agent/conversation-runtime.ts`
//! (`agent_runtime.rs`). Same row-level split as the other areas: TypeScript keeps validation, ids and the clock.

use crate::schema::{DbError, Result};
use crate::store::CodeBotDb;
use serde_json::Value;

pub fn call(db: &CodeBotDb, op: &str, input: &Value) -> Result<Value> {
    match op.split_once('.') {
        Some(("waits", rest)) => crate::agent_waits::call(db, rest, input),
        Some(("threads", rest)) => crate::agent_threads::call(db, rest, input),
        _ => Err(DbError::Message(format!(
            "Unknown method db:agentstate.{op}"
        ))),
    }
}
