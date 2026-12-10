//! The `hostAdmin` channels (`src/main/ipc/host-admin-handlers.ts`, 56 scoped requests) for an app without a
//! TypeScript main process (the Tauri shell): the host preference files of this computer and, for another server, the
//! admin routes of its team API.
//!
//! - [`HostAdmin`] keeps the host preference stores of one data folder ([`Stores`]; the same files, versions,
//!   defaults and damaged-file rules as Electron) and answers [`METHODS`] through [`register`].
//! - Every channel is scoped: the payload decoder runs first (`agentRequest`: `Invalid agent request.`,
//!   `serverId is required.`, then the channel's decoder), then `serverId === "local"` takes the local branch and every
//!   other server the remote branch (`routeToServer`).
//! - The remote branches check the server's capability and call its route through the shared remote servers
//!   (`codebot_app_services::RemoteServers`); the local branches call the shared host and agent service.
//! - The parts owned by other streams come in through [`ports`].
pub mod decoders;
pub mod fail;
pub mod files;
pub mod handlers;
pub mod identity;
pub mod ports;
pub mod remote;
pub mod settings;
pub mod store;
pub mod texts;
pub mod values;

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use codebot_app_services::AppServices;
use codebot_bridge::server::{Call, Registry};

use crate::fail::Failure;
use crate::ports::{BrowserControl, HostMemory, NoBrowser, NoHostMemory, NoUserBrowsing, SharedPreference, UserBrowsing};
use crate::store::Store;

/// `LOCAL_SERVER_ID`.
pub const LOCAL_SERVER_ID: &str = "local";

/// The renderer channels of the group (`IPC_ENDPOINTS.hostAdmin`).
pub const METHODS: &[&str] = &[
    "host-admin:update-identity",
    "host-admin:rotate-host-key",
    "host-admin:restart-host",
    "host-admin:get-release-status",
    "host-admin:check-release",
    "host-admin:get-update-status",
    "host-admin:check-for-update",
    "host-admin:start-update",
    "host-admin:cancel-update",
    "host-admin:set-update-settings",
    "host-admin:get-timezone",
    "host-admin:set-timezone",
    "host-admin:get-voice-model",
    "host-admin:change-voice-model",
    "host-admin:get-signal-home",
    "host-admin:set-signal-home",
    "host-admin:get-turn-limits",
    "host-admin:set-turn-limits",
    "host-admin:get-personality",
    "host-admin:set-personality",
    "host-admin:get-agent-memory-limit",
    "host-admin:set-agent-memory-limit",
    "host-admin:get-memory-review",
    "host-admin:set-memory-review",
    "host-admin:get-skill-learning",
    "host-admin:set-skill-learning",
    "host-admin:get-browsing-memory",
    "host-admin:set-browsing-memory",
    "host-admin:get-machine-alerts",
    "host-admin:set-machine-alerts",
    "host-admin:get-prompt-cache-ttl",
    "host-admin:set-prompt-cache-ttl",
    "host-admin:get-claude-user-setup",
    "host-admin:set-claude-user-setup",
    "host-admin:get-claude-chrome",
    "host-admin:set-claude-chrome",
    "host-admin:get-advanced-features",
    "host-admin:set-advanced-feature",
    "host-admin:get-browser-switch",
    "host-admin:set-browser-switch",
    "host-admin:get-browser-tab-limit",
    "host-admin:set-browser-tab-limit",
    "host-admin:get-cache-expiry-compaction",
    "host-admin:set-cache-expiry-compaction",
    "host-admin:get-claude-compact-window",
    "host-admin:set-claude-compact-window",
    "host-admin:get-provider-environment",
    "host-admin:set-provider-environment",
    "host-admin:get-provider-instance",
    "host-admin:set-provider-instance",
    "host-admin:get-model-visibility",
    "host-admin:set-model-visibility",
    "host-admin:set-model-name",
    "host-admin:get-agent-access",
    "host-admin:set-agent-access",
    "host-admin:get-audit-log",
];

/// The host preference stores of one data folder (application-services.ts creates one of each). Other Rust parts
/// that read these settings (the agent service, the team API routes) use these stores.
pub struct Stores {
    pub server_timezone: Arc<Store>,
    pub server_personality: Arc<Store>,
    pub host_turn_limits: Arc<Store>,
    pub memory_review: Arc<Store>,
    pub skill_learning: Arc<Store>,
    pub browsing_memory: Arc<Store>,
    pub prompt_cache_ttl: Arc<Store>,
    pub claude_user_setup: Arc<Store>,
    pub claude_chrome: Arc<Store>,
    pub cache_expiry_compaction: Arc<Store>,
    pub claude_compact_window: Arc<Store>,
    pub advanced_features: Arc<Store>,
    pub browser_switch: Arc<Store>,
    pub browser_tab_limit: Arc<Store>,
    pub machine_alerts: Arc<Store>,
}

impl Stores {
    pub fn new(folder: &Path) -> Self {
        let store = |kind| Arc::new(Store::new(kind, folder));
        Self {
            server_timezone: store(&settings::SERVER_TIMEZONE),
            server_personality: store(&settings::SERVER_PERSONALITY),
            host_turn_limits: store(&settings::HOST_TURN_LIMITS),
            memory_review: store(&settings::MEMORY_REVIEW),
            skill_learning: store(&settings::SKILL_LEARNING),
            browsing_memory: store(&settings::BROWSING_MEMORY),
            prompt_cache_ttl: store(&settings::PROMPT_CACHE_TTL),
            claude_user_setup: store(&settings::CLAUDE_USER_SETUP),
            claude_chrome: store(&settings::CLAUDE_CHROME),
            cache_expiry_compaction: store(&settings::CACHE_EXPIRY_COMPACTION),
            claude_compact_window: store(&settings::CLAUDE_COMPACT_WINDOW),
            advanced_features: store(&settings::ADVANCED_FEATURES),
            browser_switch: store(&settings::BROWSER_SWITCH),
            browser_tab_limit: store(&settings::BROWSER_TAB_LIMIT),
            machine_alerts: store(&settings::MACHINE_ALERTS),
        }
    }
}

pub struct HostAdminConfig {
    /// The app data folder (`app.getPath("userData")`).
    pub user_data: PathBuf,
    pub services: AppServices,
    /// The agent memory limit store that `app:get-agent-memory-limit` reads too (Electron has one). `None`: a store of
    /// this crate on the same file.
    pub agent_memory_limit: Option<Arc<dyn SharedPreference>>,
    /// `systemTimezone` of the timezone store: `localTimezone` in the desktop app (`None`), the zone of the start in
    /// server mode (`applyServerTimezone`).
    pub system_timezone: Option<Arc<dyn Fn() -> String + Send + Sync>>,
}

impl HostAdminConfig {
    pub fn new(user_data: impl Into<PathBuf>, services: AppServices) -> Self {
        Self { user_data: user_data.into(), services, agent_memory_limit: None, system_timezone: None }
    }
}

struct Slots {
    browser: RwLock<Arc<dyn BrowserControl>>,
    user_browsing: RwLock<Arc<dyn UserBrowsing>>,
    host_memory: RwLock<Arc<dyn HostMemory>>,
}

pub struct HostAdmin {
    services: AppServices,
    stores: Stores,
    agent_memory_limit: Arc<dyn SharedPreference>,
    system_timezone: Arc<dyn Fn() -> String + Send + Sync>,
    slots: Slots,
    /// `skillRevision` of application-services.ts: whether skill revision was on at the last change (`None` until the
    /// store is first read).
    skill_revision: std::sync::Mutex<Option<bool>>,
}

fn read<T: ?Sized>(slot: &RwLock<Arc<T>>) -> Arc<T> {
    Arc::clone(&slot.read().unwrap_or_else(PoisonError::into_inner))
}

fn write<T: ?Sized>(slot: &RwLock<Arc<T>>, value: Arc<T>) {
    *slot.write().unwrap_or_else(PoisonError::into_inner) = value;
}

impl HostAdmin {
    pub fn new(config: HostAdminConfig) -> Arc<Self> {
        let folder = config.user_data;
        let agent_memory_limit = config
            .agent_memory_limit
            .unwrap_or_else(|| Arc::new(Store::new(&settings::AGENT_MEMORY_LIMIT, &folder)) as Arc<dyn SharedPreference>);
        let system_timezone = config.system_timezone.unwrap_or_else(|| Arc::new(settings::local_timezone));
        Arc::new(Self {
            services: config.services,
            stores: Stores::new(&folder),
            agent_memory_limit,
            system_timezone,
            slots: Slots {
                browser: RwLock::new(Arc::new(NoBrowser)),
                user_browsing: RwLock::new(Arc::new(NoUserBrowsing)),
                host_memory: RwLock::new(Arc::new(NoHostMemory)),
            },
            skill_revision: std::sync::Mutex::new(None),
        })
    }

    pub fn stores(&self) -> &Stores {
        &self.stores
    }

    pub fn services(&self) -> &AppServices {
        &self.services
    }

    pub fn agent_memory_limit(&self) -> &Arc<dyn SharedPreference> {
        &self.agent_memory_limit
    }

    /// `serverTimezone.effective()`: the chosen zone, else the system zone (blocking: the first call reads the file).
    pub fn effective_timezone(&self) -> fail::Outcome<String> {
        let chosen = self.stores.server_timezone.get()?;
        Ok(chosen.get("timezone").and_then(|zone| zone.as_str()).map_or_else(|| (self.system_timezone)(), str::to_owned))
    }

    pub fn set_browser(&self, browser: Arc<dyn BrowserControl>) {
        write(&self.slots.browser, browser);
    }

    pub fn set_user_browsing(&self, log: Arc<dyn UserBrowsing>) {
        write(&self.slots.user_browsing, log);
    }

    pub fn set_host_memory(&self, memory: Arc<dyn HostMemory>) {
        write(&self.slots.host_memory, memory);
    }

    fn browser(&self) -> Arc<dyn BrowserControl> {
        read(&self.slots.browser)
    }

    fn user_browsing(&self) -> Arc<dyn UserBrowsing> {
        read(&self.slots.user_browsing)
    }

    fn host_memory(&self) -> Arc<dyn HostMemory> {
        read(&self.slots.host_memory)
    }
}

/// Registers the channels of [`METHODS`].
pub fn register(registry: &mut Registry, admin: &Arc<HostAdmin>) {
    for method in METHODS {
        let admin = Arc::clone(admin);
        registry.register(method, move |call: Call| {
            let admin = Arc::clone(&admin);
            async move { admin.call(&call.method, &call.params).await.map_err(Failure::into_rpc) }
        });
    }
}
