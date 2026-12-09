//! The drivers the Rust messaging service runs its connections with.
//!
//! A connection runs on the driver of its platform and mode:
//! - `direct` drivers run the user's own bot (the tokens are in the OS secret store). The host registers the Slack,
//!   Discord and Telegram direct drivers when it starts.
//! - the other drivers run the platform's normal connections: the relay drivers of Slack, Discord and Telegram, and
//!   the WhatsApp driver of the `codebot-whatsapp` crate, which registers itself with [`DriverRegistry::register`]
//!   (or `MessagingHost::register_driver`) together with its [`ConnectionHooks`].
//!
//! A registration replaces only the driver of its own platform and mode, so the other connectors keep working.
use super::ports::{ConnectionHooks, NoConnectionHooks};
use crate::types::{MessagingDriver, Platform};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

/// A driver and the per-connection settings that change what the service posts on its platform.
#[derive(Clone)]
pub struct RegisteredDriver {
    pub driver: Arc<dyn MessagingDriver>,
    pub hooks: Arc<dyn ConnectionHooks>,
}

#[derive(Default)]
pub struct DriverRegistry {
    normal: RwLock<HashMap<Platform, RegisteredDriver>>,
    direct: RwLock<HashMap<Platform, RegisteredDriver>>,
}

impl DriverRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers the driver of a platform's normal connections (a relay driver, or the WhatsApp driver).
    /// Returns the driver it replaced.
    pub fn register(
        &self,
        driver: Arc<dyn MessagingDriver>,
        hooks: Option<Arc<dyn ConnectionHooks>>,
    ) -> Option<RegisteredDriver> {
        Self::insert(&self.normal, driver, hooks)
    }

    /// Registers the direct-mode driver of a platform (the user's own bot).
    pub fn register_direct(&self, driver: Arc<dyn MessagingDriver>) -> Option<RegisteredDriver> {
        Self::insert(&self.direct, driver, None)
    }

    fn insert(
        map: &RwLock<HashMap<Platform, RegisteredDriver>>,
        driver: Arc<dyn MessagingDriver>,
        hooks: Option<Arc<dyn ConnectionHooks>>,
    ) -> Option<RegisteredDriver> {
        let platform = driver.platform();
        let hooks = hooks.unwrap_or_else(|| Arc::new(NoConnectionHooks));
        map.write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(platform, RegisteredDriver { driver, hooks })
    }

    /// Removes the driver of a platform's normal connections.
    pub fn unregister(&self, platform: Platform) -> Option<RegisteredDriver> {
        self.normal
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&platform)
    }

    /// The driver for a connection of `platform`; `direct` when its credentials say `mode: "direct"`.
    pub fn driver(&self, platform: Platform, direct: bool) -> Option<RegisteredDriver> {
        let map = if direct { &self.direct } else { &self.normal };
        map.read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&platform)
            .cloned()
    }

    /// The settings hooks of a platform (from its normal driver; none for a platform without one).
    pub fn hooks(&self, platform: Platform) -> Arc<dyn ConnectionHooks> {
        self.driver(platform, false)
            .map(|registered| registered.hooks)
            .unwrap_or_else(|| Arc::new(NoConnectionHooks))
    }

    /// The platforms with a driver, as `(normal, direct)` lists in a fixed order.
    pub fn platforms(&self) -> (Vec<Platform>, Vec<Platform>) {
        let list = |map: &RwLock<HashMap<Platform, RegisteredDriver>>| {
            let map = map
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            [
                Platform::Slack,
                Platform::Discord,
                Platform::Telegram,
                Platform::Whatsapp,
            ]
            .into_iter()
            .filter(|platform| map.contains_key(platform))
            .collect::<Vec<_>>()
        };
        (list(&self.normal), list(&self.direct))
    }
}
