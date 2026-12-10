//! The parts of the Electron app that the hostAdmin handlers call and that other streams own, apart from the shared
//! services of `codebot_app_services` (host, remote servers, agent service). Each has a default that answers as the
//! Electron app does when that part has nothing to do.
use async_trait::async_trait;
use serde_json::Value;

use crate::fail::Outcome;
use crate::store::Store;

/// The browser host (`Pick<BrowserHost, "closeAll" | "applyAgentTabLimit">`, src/main/browser-host.ts). Default: no
/// browser tab is open, so there is nothing to close or to limit.
#[async_trait]
pub trait BrowserControl: Send + Sync {
    /// `closeAll()`: after the browser switch is turned off.
    async fn close_all(&self) -> Outcome<()> {
        Ok(())
    }

    /// `applyAgentTabLimit()`: after the tab limit changed.
    async fn apply_agent_tab_limit(&self) -> Outcome<()> {
        Ok(())
    }
}

pub struct NoBrowser;

impl BrowserControl for NoBrowser {}

/// The browsing steps of the user (`UserBrowsingLog` of src/backend/user-browsing-log.ts): cleared when learning from
/// browsing is turned off. Default: no steps are kept.
#[async_trait]
pub trait UserBrowsing: Send + Sync {
    /// `clear()`.
    async fn clear(&self) {}
}

pub struct NoUserBrowsing;

impl UserBrowsing for NoUserBrowsing {}

/// The memory reading of server mode (`ServerMemory.turnLimit()`, src/main/server-memory.ts): the automatic thread
/// limit. The desktop app has none (`hostMemory` is null): `null`.
pub trait HostMemory: Send + Sync {
    fn turn_limit(&self) -> Option<i64> {
        None
    }
}

pub struct NoHostMemory;

impl HostMemory for NoHostMemory {}

/// A preference store that another part of the app shares (Electron has one store object per file): the agent memory
/// limit (`app:get-agent-memory-limit` reads it too). The calls block.
pub trait SharedPreference: Send + Sync {
    fn get(&self) -> Outcome<Value>;
    fn set(&self, value: Value) -> Outcome<Value>;
}

impl SharedPreference for Store {
    fn get(&self) -> Outcome<Value> {
        Store::get(self)
    }

    fn set(&self, value: Value) -> Outcome<Value> {
        Store::set(self, value)
    }
}
