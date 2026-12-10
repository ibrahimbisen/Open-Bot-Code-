//! The `workflows` app channels (`workflow-handlers.ts`). Owner: WF-B.
pub mod contract;
pub mod folders;
pub mod runs;
pub mod store;
pub mod text;

/// The renderer channels of this module.
pub const METHODS: &[&str] = &[];
/// The renderer events of this module.
pub const EVENTS: &[&str] = &[];
