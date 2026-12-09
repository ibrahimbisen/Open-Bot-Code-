//! Where the connectors get their events and their platform access (`MessagingIngress` of `messaging-types.ts`).
//!
//! In the shipped app the relay (`src/main/signal-ingress.ts`, a websocket to the CodeBot signal service) is the
//! ingress for all three platforms. [`LocalIngress`] is the ingress of the direct mode: no relay, the bot
//! tokens are on this computer and the clients in `telegram::bot_api`, `discord::rest` and `slack::socket_mode`
//! feed the transports. The relay ingress stays in TypeScript until `signal-ingress.ts` is ported.
use crate::discord::api::DiscordApi;
use crate::telegram::gateway::TelegramGateway;
use crate::types::{IngressState, Platform};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// Runs a closure when dropped or cancelled (the TypeScript returned `() => void` unsubscribe functions).
pub struct Release(Option<Box<dyn FnOnce() + Send>>);

impl Release {
    pub fn new(release: impl FnOnce() + Send + 'static) -> Self {
        Self(Some(Box::new(release)))
    }
    pub fn none() -> Self {
        Self(None)
    }
    pub fn cancel(&mut self) {
        if let Some(release) = self.0.take() {
            release();
        }
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub type StateListener = Arc<dyn Fn(IngressState) + Send + Sync>;
/// `None`: every route is allowed (the account has no route list); `Some(ids)`: only these ids are linked.
pub type RoutesListener = Arc<dyn Fn(Option<&HashSet<String>>) + Send + Sync>;
/// Discord: called with the guild ids linked to this host.
pub type GuildListener = Arc<dyn Fn(&HashSet<String>) + Send + Sync>;

pub trait Ingress: Send + Sync {
    /// A connection of this platform wants events. The ingress opens while somebody holds it.
    fn acquire(&self, platform: Platform) -> Release;
    fn state(&self) -> IngressState;
    fn on_state(&self, listener: StateListener) -> Release;
    /// Slack and Telegram: the ids linked to this host. A listener gets the current list at once, when there is one.
    fn on_linked_routes(&self, platform: Platform, listener: RoutesListener) -> Release;
    /// Discord: the guild ids linked to this host.
    fn on_discord_routes(&self, listener: GuildListener) -> Release;
    fn telegram(&self) -> Arc<dyn TelegramGateway>;
    fn discord(&self) -> Arc<dyn DiscordApi>;
    fn reconnect(&self) {}
}

#[derive(Default)]
struct LocalState {
    state: Option<IngressState>,
    next_id: u64,
    state_listeners: HashMap<u64, StateListener>,
    route_listeners: HashMap<u64, (Platform, RoutesListener)>,
    discord_listeners: HashMap<u64, GuildListener>,
    linked: HashMap<Platform, Option<HashSet<String>>>,
    discord_guilds: Option<HashSet<String>>,
    holders: HashMap<Platform, usize>,
}

/// An ingress with no relay: its state is set by the code that owns the direct clients. Also the test double.
pub struct LocalIngress {
    state: Arc<Mutex<LocalState>>,
    telegram: Arc<dyn TelegramGateway>,
    discord: Arc<dyn DiscordApi>,
}

impl LocalIngress {
    pub fn new(telegram: Arc<dyn TelegramGateway>, discord: Arc<dyn DiscordApi>) -> Self {
        Self {
            state: Arc::new(Mutex::new(LocalState {
                state: Some(IngressState::Online),
                ..LocalState::default()
            })),
            telegram,
            discord,
        }
    }

    pub fn set_state(&self, state: IngressState) {
        let listeners: Vec<StateListener> = {
            let mut inner = self.state.lock().unwrap();
            inner.state = Some(state);
            inner.state_listeners.values().cloned().collect()
        };
        for listener in listeners {
            listener(state);
        }
    }

    /// Sets the linked ids of a platform (`None`: no list, everything is linked) and tells the listeners.
    pub fn set_linked(&self, platform: Platform, ids: Option<HashSet<String>>) {
        let listeners: Vec<RoutesListener> = {
            let mut inner = self.state.lock().unwrap();
            inner.linked.insert(platform, ids.clone());
            inner
                .route_listeners
                .values()
                .filter(|(p, _)| *p == platform)
                .map(|(_, l)| l.clone())
                .collect()
        };
        for listener in listeners {
            listener(ids.as_ref());
        }
    }

    pub fn set_discord_guilds(&self, guilds: HashSet<String>) {
        let listeners: Vec<_> = {
            let mut inner = self.state.lock().unwrap();
            inner.discord_guilds = Some(guilds.clone());
            inner.discord_listeners.values().cloned().collect()
        };
        for listener in listeners {
            listener(&guilds);
        }
    }

    /// How many connections hold the ingress for a platform.
    pub fn holders(&self, platform: Platform) -> usize {
        self.state
            .lock()
            .unwrap()
            .holders
            .get(&platform)
            .copied()
            .unwrap_or(0)
    }
}

impl Ingress for LocalIngress {
    fn acquire(&self, platform: Platform) -> Release {
        *self
            .state
            .lock()
            .unwrap()
            .holders
            .entry(platform)
            .or_insert(0) += 1;
        let state = Arc::clone(&self.state);
        Release::new(move || {
            let mut inner = state.lock().unwrap();
            if let Some(count) = inner.holders.get_mut(&platform) {
                *count = count.saturating_sub(1);
            }
        })
    }

    fn state(&self) -> IngressState {
        self.state
            .lock()
            .unwrap()
            .state
            .unwrap_or(IngressState::Unavailable)
    }

    fn on_state(&self, listener: StateListener) -> Release {
        let id = {
            let mut inner = self.state.lock().unwrap();
            inner.next_id += 1;
            let id = inner.next_id;
            inner.state_listeners.insert(id, listener);
            id
        };
        let state = Arc::clone(&self.state);
        Release::new(move || {
            state.lock().unwrap().state_listeners.remove(&id);
        })
    }

    fn on_linked_routes(&self, platform: Platform, listener: RoutesListener) -> Release {
        let (id, current) = {
            let mut inner = self.state.lock().unwrap();
            inner.next_id += 1;
            let id = inner.next_id;
            inner
                .route_listeners
                .insert(id, (platform, listener.clone()));
            (id, inner.linked.get(&platform).cloned().flatten())
        };
        if let Some(ids) = current {
            listener(Some(&ids));
        }
        let state = Arc::clone(&self.state);
        Release::new(move || {
            state.lock().unwrap().route_listeners.remove(&id);
        })
    }

    fn on_discord_routes(&self, listener: GuildListener) -> Release {
        let id = {
            let mut inner = self.state.lock().unwrap();
            inner.next_id += 1;
            let id = inner.next_id;
            inner.discord_listeners.insert(id, listener);
            id
        };
        let state = Arc::clone(&self.state);
        Release::new(move || {
            state.lock().unwrap().discord_listeners.remove(&id);
        })
    }

    fn telegram(&self) -> Arc<dyn TelegramGateway> {
        Arc::clone(&self.telegram)
    }

    fn discord(&self) -> Arc<dyn DiscordApi> {
        Arc::clone(&self.discord)
    }
}
