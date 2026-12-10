//! The parts of `@codebot/team-client` (`packages/team-client/src`) that the Electron main process uses, for the
//! Rust app. The renderer and the mobile app keep the TypeScript package. Each module names its TypeScript file and is
//! replayed against `tests/fixtures/client.json` (`tests/ts/record-client.ts`).
//!
//! Not here, because a Rust copy already exists: `focus-use` (`codebot_servers::manager`), `optionalHostKeyHandovers`
//! (`codebot_account::remote_records`), `routine-schedule` and `routines-once` (catalog, core), `workflow-decoding`
//! (workflow-app), `crm-decoding` (app-catalog), and of `team-api-requests` the routine helpers and the memory
//! requests (`codebot_core::agent_groups::remote_routines`, `remote`).

pub mod host_key_handover;
pub mod ice_diagnostics;
pub mod instance_transfer;
pub mod remote_recovery;
pub mod retry_operation_id;
pub mod sync_profile;
