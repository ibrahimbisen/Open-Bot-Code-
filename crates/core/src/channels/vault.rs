//! `vault` (`IPC_ENDPOINTS.vault`), owner CONN. Electron: `src/main/ipc/vault-handlers.ts`.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group, SECRET_STORAGE_UNAVAILABLE};
use codebot_bridge::server::Registry;
use codebot_connectors::effects::ShellAdapter;
use codebot_connectors::{Connectors, ConnectorsConfig};
use std::sync::Arc;

pub const GROUP: Group = Group {
    name: "vault",
    requests: &[
        "vault:list",
        "vault:save",
        "vault:delete",
        "vault:reveal",
        "vault:copy",
        "vault:import-csv",
        "vault:reset",
        "vault:codes",
        "vault:host-list",
        "vault:host-save",
        "vault:host-delete",
        "vault:host-reveal",
        "vault:host-copy",
        "vault:host-reset",
        "vault:host-codes",
        "vault:host-import-csv",
    ],
    remote: &[],
    events: &["vault:changed"],
    register,
};

pub(super) fn connectors(context: &Context) -> Arc<Connectors> {
    let connectors = context.shared(|context| {
        let mut config = ConnectorsConfig::new(context.user_data.clone());
        config.cipher = Some(context.cipher(SECRET_STORAGE_UNAVAILABLE));
        let connectors = Connectors::build(config);
        connectors.set_effects(Arc::new(ShellAdapter::new(context.services.clone())));
        let app = context.clone();
        connectors.events().set_emitter(Arc::new(move |event, payload| app.emit(event, payload)));
        connectors
    });
    let started = Arc::clone(&connectors);
    tokio::spawn(async move { started.start().await });
    connectors
}

fn register(registry: &mut Registry, context: &Context) {
    codebot_connectors::vault::ipc::register(registry, &connectors(context));
}
