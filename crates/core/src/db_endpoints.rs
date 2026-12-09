//! `db:*` -> codebot-db (the Rust-owned `codebot.db`). Owned by p4-db; core only registers the names.
//! The database opens on the first `db:*` call (or `db:init`), from `CODEBOT_USER_DATA` unless the call names a
//! folder. Each area (memory, roster, usage, threads, routines, ...; `codebot_db::endpoints::Areas`) registers only
//! when its `CODEBOT_RUST_DB_<AREA>` switch is on.
use codebot_bridge::protocol::{RpcError, code};
use codebot_bridge::server::Registry;
use codebot_db::endpoints::{Areas, MainDb};
use std::sync::Arc;

/// Registers only the methods of areas whose switch is on (`CODEBOT_RUST_DB_<AREA>`, all off by default). The `db:*`
/// endpoints are main-process only (they write the database): the Tauri shell never passes them from the renderer
/// (`domain_endpoints::renderer_may_call`).
///
/// Returns the one `MainDb` of the process. It opens lazily, so it costs nothing while nothing calls it; the routine
/// scheduler (`routine_scheduler.rs`) shares it, so both see the same connection.
pub fn register_db(registry: &mut Registry) -> Arc<MainDb> {
    let areas = Areas::from_env();
    let db = Arc::new(MainDb::from_env());
    if areas.any() {
        register_db_with(registry, Arc::clone(&db), areas);
    }
    db
}

pub fn register_db_with(registry: &mut Registry, db: Arc<MainDb>, areas: Areas) {
    for method in areas.methods() {
        let db = db.clone();
        registry.register(method, move |call| {
            let db = db.clone();
            async move {
                let method = call.method;
                let params = call.params;
                tokio::task::spawn_blocking(move || db.call(&method, &params))
                    .await
                    .map_err(|e| RpcError::internal(format!("The database task failed: {e}")))?
                    .map_err(|e| {
                        let rpc = match e.code {
                            codebot_db::endpoints::INVALID_PARAMS => code::INVALID_PARAMS,
                            codebot_db::endpoints::METHOD_NOT_FOUND => code::METHOD_NOT_FOUND,
                            _ => code::INTERNAL,
                        };
                        let mut error = RpcError::new(rpc, e.message);
                        if let Some(reason) = e.reason {
                            error.data = Some(serde_json::json!({ "reason": reason }));
                        }
                        error
                    })
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codebot_db::endpoints::METHODS;

    #[test]
    fn only_the_areas_that_are_on_register() {
        let mut registry = Registry::new();
        let areas = Areas { memory: true, ..Areas::default() };
        register_db_with(&mut registry, Arc::new(MainDb::new(None)), areas);
        let methods = registry.methods();
        assert!(methods.iter().any(|m| m == "db:init"));
        assert!(methods.iter().any(|m| m == "db:memory.search"));
        assert!(!methods.iter().any(|m| m.starts_with("db:roster.") || m.starts_with("db:usage.")));
        let mut all = Registry::new();
        register_db_with(&mut all, Arc::new(MainDb::new(None)), Areas::ALL);
        for name in METHODS {
            assert!(all.methods().iter().any(|m| m == name), "{name}");
        }
        let mut none = Registry::new();
        register_db_with(&mut none, Arc::new(MainDb::new(None)), Areas::default());
        assert!(!none.methods().iter().any(|m| m.starts_with("db:")));
    }
}
