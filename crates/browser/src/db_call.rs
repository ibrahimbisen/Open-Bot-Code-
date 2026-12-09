//! `DbCall` over the main database (`codebot_db::endpoints::MainDb::call`), so `stores::DbStores` can read and write the
//! `browser_profiles`, `browser_proxies` and `browser_profile_proxies` tables of the app database (feature `db`).
//!
//! The db serves `db:browser.*` only while its `CODEBOT_RUST_DB_BROWSER` switch is on (`Areas`); with the switch off
//! the call fails with the db's own text ("... is off: its CODEBOT_RUST_DB_* switch is not set.").
use crate::stores::{DbCall, DbStores};
use codebot_db::endpoints::MainDb;
use serde_json::Value;
use std::sync::Arc;

/// A `MainDb` as the call the stores talk to. Cloning shares the database.
#[derive(Clone)]
pub struct MainDbCall(pub Arc<MainDb>);

impl DbCall for MainDbCall {
    fn call(&self, method: &str, params: &Value) -> Result<Value, String> {
        self.0.call(method, params).map_err(|e| e.message)
    }
}

/// Profile and proxy stores over a `MainDb` (`ProfileStore` + `ProxyStore`).
pub fn stores_over(db: Arc<MainDb>) -> DbStores<MainDbCall> {
    DbStores::new(Arc::new(MainDbCall(db)))
}
