//! The agent service of an app with no TypeScript main process (the Tauri app).
//!
//! It answers the `agent` IPC group (`IPC_ENDPOINTS.agent` in `packages/contracts/src/ipc-endpoints.ts`, 91 requests
//! and the event `agent:event`) and `background-processes:*` with the results, errors, events, order and stored data of
//! `AgentService` (`src/backend/agent-service.ts`) behind `src/main/ipc/agent-handlers.ts`. The runtime engines of
//! `codebot_runtime` run unchanged; [`ports`] answers their port calls in process.
//!
//! Each channel module exports `METHODS` (the channels it registers) and `register`. The Tauri shell passes a renderer
//! call to the core only when [`renderer_may_call`] names it, so a channel is listed only once its handler exists.
//!
//! Other channel groups reach the host through the shared `AgentService` trait ([`service`]).
//!
//! Owners (the split is in `docs/rust-migration/status/agent-host.md`): RT-WIRE3 (lead: [`host`], [`error`],
//! [`request`], [`texts`], [`service`], [`conversation`], [`delivery`], [`attention`], [`background_processes`],
//! [`ports`]); AGENT-STORE (the agent store, [`lifecycle`], [`profile`]); AGENT-PROV (the provider runtime,
//! [`status`]); REV-THREADS, with AGENT-STORE while it is away ([`threads`], [`channels`], [`reads`], [`admin`],
//! [`identity`], [`files`], `ports::threads`).
pub mod admin;
pub mod agent_thread;
pub mod attention;
pub mod background_processes;
pub mod channels;
pub mod contracts;
pub mod conversation;
pub mod delivery;
pub mod engines;
pub mod error;
pub mod files;
pub mod host;
pub mod identity;
pub mod lifecycle;
pub mod ports;
pub mod profile;
pub mod reads;
pub mod request;
pub mod service;
pub mod service_parts;
pub mod status;
pub mod store;
pub mod texts;
pub mod threads;

pub use host::{AgentHost, AgentHostConfig};

use codebot_bridge::server::Registry;
use std::sync::Arc;

/// The app events that the host sends to the renderer.
pub const RENDERER_EVENTS: &[&str] = &[host::AGENT_EVENT];

const MODULES: &[&[&str]] = &[
    status::METHODS,
    lifecycle::METHODS,
    conversation::METHODS,
    delivery::METHODS,
    attention::METHODS,
    profile::METHODS,
    background_processes::METHODS,
    threads::METHODS,
    channels::METHODS,
    reads::METHODS,
    admin::METHODS,
];

/// Every app channel that the host answers.
pub fn renderer_methods() -> impl Iterator<Item = &'static str> {
    MODULES.iter().flat_map(|methods| methods.iter().copied())
}

/// True when the host answers the app channel `method` (the Tauri shell's allow-list).
pub fn renderer_may_call(method: &str) -> bool {
    renderer_methods().any(|name| name == method)
}

/// True when `event` is an app event of the host.
pub fn renderer_may_receive(event: &str) -> bool {
    RENDERER_EVENTS.contains(&event)
}

/// Registers every channel of [`renderer_methods`].
/// The setup of a new host, in the order of the `AgentService` constructor: each part connects to the others (the agent
/// store gives its thread identity to the conversation runtime, ...), registers its answers to the engines' ports
/// (`host.ports().answer(..)`), and adds its stages of `#emit` in the TypeScript order (`#emit` of agent-service.ts:
/// before: restart activity, usage pools, live voice, the steer after a turn start, the browser's running turns;
/// intercept: channels, messaging, tasks; after: provider status, slash commands). A part adds its line here.
pub(crate) fn install_parts(host: &Arc<AgentHost>) {
    host.conversation().set_identity(Arc::clone(host.unstarted_store()) as Arc<dyn conversation::ThreadIdentity>);
    let ports = host.ports();
    ports.set_serial("turns");
    // The engines that send snapshot copies: the turn loop (as in Electron) and, with no TypeScript side, the drain
    // scheduler, boot recovery and the thread lifecycle, whose TypeScript code changed the live snapshots itself.
    for scope in ["turns", "drain", "boot", "threads"] {
        ports.set_live_snapshots(scope, Arc::new(conversation::HostLiveSnapshots::new(host)));
        ports.take_copies(scope, &["conversation.emitConversation"]);
    }
}

pub fn register(registry: &mut Registry, host: &Arc<AgentHost>) {
    status::register(registry, host);
    lifecycle::register(registry, host);
    conversation::register(registry, host);
    delivery::register(registry, host);
    attention::register(registry, host);
    profile::register(registry, host);
    background_processes::register(registry, host);
    threads::register(registry, host);
    channels::register(registry, host);
    reads::register(registry, host);
    admin::register(registry, host);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    fn contract() -> String {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packages/contracts/src/ipc-endpoints.ts");
        std::fs::read_to_string(path).expect("read ipc-endpoints.ts")
    }

    /// The quoted channel names of one group block (`  <group>: {` up to the next `  },`).
    fn group_channels(contract: &str, group: &str) -> BTreeSet<String> {
        let start = contract.find(&format!("\n  {group}: {{\n")).unwrap_or_else(|| panic!("group {group}"));
        let body = &contract[start..];
        let end = body.find("\n  },\n").expect("group end");
        let mut found = BTreeSet::new();
        for piece in body[..end].split('"').skip(1).step_by(2) {
            if piece.contains(':') && !piece.contains(' ') {
                found.insert(piece.to_string());
            }
        }
        found
    }

    fn scope() -> BTreeSet<String> {
        let contract = contract();
        let mut all = group_channels(&contract, "agent");
        all.extend(group_channels(&contract, "backgroundProcesses"));
        all
    }

    #[test]
    fn the_contract_scope_is_the_agent_group_and_background_processes() {
        let scope = scope();
        assert_eq!(scope.len(), 94, "{scope:?}");
        for name in ["agent:create", "agent:event", "host:get-analytics", "agent:tasks:mark-read", "background-processes:stop"] {
            assert!(scope.contains(name), "{name}");
        }
    }

    #[test]
    fn every_listed_method_is_a_channel_of_the_scope_and_registered_once() {
        let scope = scope();
        let mut seen = BTreeSet::new();
        for method in renderer_methods() {
            assert!(scope.contains(method), "{method} is not an agent or background-processes channel");
            assert!(method != host::AGENT_EVENT, "{method} is an event");
            assert!(seen.insert(method), "{method} is listed twice");
        }
        assert!(renderer_may_receive("agent:event"));
        assert!(!renderer_may_receive("runtime:host.call"));
    }
}
