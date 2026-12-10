//! The app channels of the CRM, skills, custom agents, the agent marketplace, agent templates, agent import and the
//! leftover limits, answered in Rust with the results, errors, events and stored data of the Electron main process.
//!
//! Each contract group has a module here with its service and a `register` function; the group module of the core
//! (`crates/core/src/channels/<group>.rs`) builds the service from `channels::Context` and calls it. Each channel gets
//! the first argument of the renderer call (for a scoped channel `{ serverId, payload }`), and a failed call carries
//! `data.reference` when Electron main would send a reference. The shared services (agent service, remote servers) are
//! those of `codebot_app_services`, read at each call.
pub mod agent_text;
pub mod bytes;
pub mod crm;
pub mod custom_agents;
pub mod error;
pub mod import;
pub mod js;
pub mod leftover;
pub mod marketplace;
pub mod node_file;
pub mod scope;
pub mod skills;
pub mod sql;
pub mod templates;
pub mod text;

/// `CODEBOT_DEV_STRIPE_API_BASE` when the app is not packaged (a development run), as application-services.ts reads it.
pub fn dev_stripe_api_base(packaged: bool) -> Option<String> {
    if packaged {
        return None;
    }
    std::env::var("CODEBOT_DEV_STRIPE_API_BASE").ok().filter(|base| !base.is_empty())
}
