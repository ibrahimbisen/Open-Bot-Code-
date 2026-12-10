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
// RT-WIRE3: not yet compiled; on with the `rt-wire-wip` feature.
#[cfg(feature = "rt-wire-wip")]
pub mod client_ports;
pub mod client_reader;
pub mod compaction;
pub mod contracts;
pub mod conversation;
// RT-WIRE3: not yet compiled; on with the `rt-wire-wip` feature.
#[cfg(feature = "rt-wire-wip")]
pub mod deltas;
pub mod delivery;
pub mod engine_routes;
pub mod engines;
pub mod error;
pub mod file_history;
pub mod files;
pub mod host;
pub mod identity;
pub mod idle_sessions;
// RT-WIRE3: not yet compiled; on with the `rt-wire-wip` feature.
#[cfg(feature = "rt-wire-wip")]
pub mod images;
pub mod instructions;
pub mod lifecycle;
// VOICE-B: `#liveVoiceRelayed` and its port `hooks.liveVoiceRelayed`.
pub mod live_voice;
pub mod memories;
pub mod pins;
pub mod mailbox;
pub mod ports;
pub mod profile;
pub mod providers;
pub mod reads;
pub mod request;
pub mod service;
pub mod service_hooks;
pub mod service_parts;
pub mod status;
pub mod store;
pub mod texts;
pub mod threads;
pub mod tools;
pub mod turns;
pub mod usage_limits;
// RT-WIRE3: not yet compiled; on with the `rt-wire-wip` feature.
#[cfg(feature = "rt-wire-wip")]
pub mod usage_collect;
pub mod waits;
pub mod workspace_files;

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
    waits::METHODS,
    pins::METHODS,
    reads::METHODS,
    admin::METHODS,
    mailbox::channels::METHODS,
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
    // The engines' `conversation.*` ports (the turn loop here; AGENT-ENGINES adds drain, boot and threads).
    conversation::ports::register_ports(host, turns::SCOPE);
    file_history::register_ports(host, turns::SCOPE);
    service_hooks::register_ports(host, turns::SCOPE);
    instructions::register_ports(host, turns::SCOPE);
    host.usage_limits().start(host);
    usage_limits::register_ports(host, turns::SCOPE);
    host.compaction().start(host);
    compaction::register_ports(host, turns::SCOPE);
    #[cfg(feature = "rt-wire-wip")]
    client_ports::register_ports(host, turns::SCOPE);
    #[cfg(feature = "rt-wire-wip")]
    deltas::register_ports(host, turns::SCOPE);
    #[cfg(feature = "rt-wire-wip")]
    images::register_ports(host, turns::SCOPE);
    #[cfg(feature = "rt-wire-wip")]
    usage_collect::register_ports(host, turns::SCOPE);
    // `AgentMemories.#stateChanged`: a memory change unloads the agent's provider threads (REV-BD).
    memories::install(host);
    memories::register_ports(host, turns::SCOPE);
    // `hooks.bindClient`: each new provider client gets its reader.
    host.providers().set_bind_client(Box::new(client_reader::bind));
    // The provider requests of the readers (`CodeBotToolRouter.handle`) and the ports of the Rust tools engine.
    tools::install(host);
    // The attention ports of the turn engine (`attention.clearForTurn`, `hasAttentionFor`, `hasAttentionForTurn`,
    // `browser.endControl`).
    attention::register_ports(host, "turns");
    // The stages of `#emit` (`channels.event`, `messaging.event`, `tasks.event`), the task hook of the turn route and
    // the task, channel, lane and wait ports of the turn engine (AGENT-TASKS).
    threads::install(host);
    threads::register_ports(host, "turns");
    // The agent store's ports (`store.*`) and `hooks.listAgents` of the turn engine (AGENT-STORE).
    lifecycle::register_ports(host, turns::SCOPE);
    // `hooks.liveVoiceRelayed` of the drain scheduler (VOICE-B): the requests that live voice relayed.
    live_voice::install(host);
    // The drain, boot and thread routes (their scopes and their `turns` ports).
    engine_routes::install(host);
    // The mailbox (AGENT-MAILBOX): the app's redactor for its texts, and its `mailbox.*` and `mailboxSync.*` ports.
    mailbox::install(host);
    mailbox::ports::register_ports(host, turns::SCOPE);
    mailbox::sync::register_ports(host, turns::SCOPE);
    // Last: the turn engine starts after every part has set its hooks and its `turns` ports.
    turns::install(host);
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
    waits::register(registry, host);
    pins::register(registry, host);
    reads::register(registry, host);
    admin::register(registry, host);
    mailbox::channels::register(registry, host);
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
