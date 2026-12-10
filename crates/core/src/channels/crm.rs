//! `crm` (`IPC_ENDPOINTS.crm`), owner CATALOG. Electron: `src/main/ipc/crm-handlers.ts`. The CRM and its handlers are
//! in `codebot_app_catalog::crm`.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group, SECRET_STORAGE_UNAVAILABLE};
use codebot_app_catalog::crm::store::{random_ids, system_clock};
use codebot_app_catalog::crm::{Crm, CrmOptions};
use codebot_bridge::server::Registry;
use std::sync::Arc;

pub const GROUP: Group = Group {
    name: "crm",
    requests: &[
        "crm:overview",
        "crm:customers",
        "crm:payments",
        "crm:activity",
        "crm:apply",
        "crm:source-connect",
        "crm:source-disconnect",
        "crm:source-sync",
        "crm:settings",
        "crm:set-settings",
    ],
    // Every CRM channel routes a call for another server itself (`remote(serverId, CRM_ROUTES.x, ...)`).
    remote: &[
        "crm:overview",
        "crm:customers",
        "crm:payments",
        "crm:activity",
        "crm:apply",
        "crm:source-connect",
        "crm:source-disconnect",
        "crm:source-sync",
        "crm:settings",
        "crm:set-settings",
    ],
    // `crm-changed` goes out as an event of the agent service (`notifyCrmChanged`: `agent:event`).
    events: &[],
    register,
};

/// `TEARDOWN_ORDER.crm` of application-services.ts.
const TEARDOWN_ORDER: f64 = 103.75;

fn register(registry: &mut Registry, context: &Context) {
    let services = context.services.clone();
    let crm = Crm::new(CrmOptions {
        user_data: context.user_data.clone(),
        db: Arc::clone(&context.db),
        cipher: Arc::new(context.cipher(SECRET_STORAGE_UNAVAILABLE)),
        // `app.isPackaged`: a release build.
        stripe_api_base: codebot_app_catalog::dev_stripe_api_base(!cfg!(debug_assertions)),
        clock: system_clock(),
        ids: random_ids(),
        changed: Arc::new(move || services.agents().notify_crm_changed()),
    });
    codebot_app_catalog::crm::register(registry, &crm, &context.services);
    context.on_shutdown(TEARDOWN_ORDER, "the CRM", move || async move { crm.stop() });
}
