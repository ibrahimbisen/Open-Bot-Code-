//! Agent memories (plan S6, group 6c): the store seam over `codebot-db`, the tool-call staging and commit logic of
//! `AgentMemories`, the memory review flow and the host memory hold. Port of `agent-memories.ts`,
//! `agent-memory-backend.ts`, `memory-review.ts`, `memory-review-cursors.ts`, `memory-changes-message.ts` and
//! `memory-hold.ts`.
//!
//! The database is behind the [`backend::MemoryBackend`] trait. `backend::DbMemoryBackend` (feature `memory-db`) runs it on
//! `codebot_db::memory::AgentMemoryStore`.

pub mod agent_memories;
pub mod backend;
pub mod changes;
pub mod cursors;
pub mod hold;
// pub mod review;
pub mod site;
