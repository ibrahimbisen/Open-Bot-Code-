//! `db:*` -> codebot-db (the Rust-owned `codebot.db`). Owned by p4-db; core only registers the names.
//! The database opens on the first `db:*` call (or `db:init`), from `CODEBOT_USER_DATA` unless the call names a
//! folder. Nothing opens while no one calls these endpoints, so the TypeScript side stays the owner until
//! `CODEBOT_RUST_MAIN_DB` is on.
use codebot_bridge::protocol::{RpcError, code};
use codebot_bridge::server::Registry;
use codebot_db::endpoints::{METHODS, MainDb};
use std::sync::Arc;

/// Registers nothing unless `CODEBOT_RUST_MAIN_DB` is on: the Tauri shell exposes every registered method to the
/// renderer, and the `db:*` endpoints are main-process only (they write the whole database).
pub fn register_db(registry: &mut Registry) {
    if main_db_enabled(std::env::var("CODEBOT_RUST_MAIN_DB").ok().as_deref()) {
        register_db_with(registry, Arc::new(MainDb::from_env()));
    }
}

pub fn main_db_enabled(value: Option<&str>) -> bool {
    matches!(value.map(|v| v.trim().to_lowercase()).as_deref(), Some("1" | "true" | "on"))
}

pub fn register_db_with(registry: &mut Registry, db: Arc<MainDb>) {
    for method in METHODS {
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

    #[test]
    fn the_flag_is_off_unless_set() {
        assert!(!main_db_enabled(None));
        assert!(!main_db_enabled(Some("0")));
        assert!(!main_db_enabled(Some("")));
        assert!(main_db_enabled(Some(" On ")));
        assert!(main_db_enabled(Some("1")));
    }

    #[test]
    fn every_db_method_is_registered_when_asked() {
        let mut registry = Registry::new();
        register_db_with(&mut registry, Arc::new(MainDb::new(None)));
        let methods = registry.methods();
        for name in METHODS {
            assert!(methods.iter().any(|m| m == name), "{name}");
        }
    }
}
