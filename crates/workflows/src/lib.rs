//! codebot-workflows: Rust port of the pure parts of plan row S7 (workflows, routines, webhooks, projects).
//!
//! - `schedule`: routine schedule validation, cron parsing, next-run computation (time zones and DST like the TS code).
//! - `nodes`: the workflow node field registry (`ipc-workflow-nodes.ts`) and its checks.
//! - `webhook`: webhook signature and delivery checks (`webhook-security.ts`).
//! - `project`: project folder rules and the agent prompt text (`ipc-projects.ts`, `project-prompt.ts`), plus the
//!   never-overwrite copy plan for a new project.
//! - `dispatch`: the `workflows:*` request methods, used by `workflows-probe` and the conformance fixtures.
pub mod dispatch;
pub mod events;
pub mod github;
pub mod graph;
pub mod nodes;
pub mod project;
pub mod projects;
pub mod receipts;
pub mod routes;
pub mod routines;
pub mod runstore;
pub mod schedule;
pub mod webhook;

/// An error with a stable code (JSON-RPC style) and the English text the TypeScript code shows.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowError {
    pub code: i64,
    pub message: String,
}

pub const INVALID_PARAMS: i64 = -32602;
pub const METHOD_NOT_FOUND: i64 = -32601;
/// A domain failure (bad schedule, bad signature). The message is the TS text.
pub const FAILED: i64 = -32000;

impl WorkflowError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(FAILED, message)
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }
}

impl std::fmt::Display for WorkflowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for WorkflowError {}

/// JavaScript `String.length`: UTF-16 code units. The TS limits are in these units.
pub fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}
