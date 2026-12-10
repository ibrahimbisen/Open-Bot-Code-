//! `ProfileClients` of `src/backend/agent/profile-clients.ts` (AGENT-MODEL): the profile clients that run now, at most
//! three at once. A guard stands for one client; it leaves the list when it drops.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// `PROFILE_CLIENT_LIMIT`.
pub const PROFILE_CLIENT_LIMIT: usize = 3;

struct Running {
    id: u64,
    provider: String,
    cancelled: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct ProfileClients {
    next: AtomicU64,
    running: Mutex<Vec<Running>>,
}

/// One running client (`run(client, generate)`): `cancelled()` is the generation's `cancelled` callback.
pub struct ProfileRun<'a> {
    clients: &'a ProfileClients,
    id: u64,
    cancelled: Arc<AtomicBool>,
}

impl ProfileRun<'_> {
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl Drop for ProfileRun<'_> {
    fn drop(&mut self) {
        self.clients.list().retain(|running| running.id != self.id);
    }
}

impl ProfileClients {
    fn list(&self) -> std::sync::MutexGuard<'_, Vec<Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `busy()`.
    pub fn busy(&self) -> bool {
        self.list().len() >= PROFILE_CLIENT_LIMIT
    }

    /// `hasSpare()`.
    pub fn has_spare(&self) -> bool {
        self.list().len() < PROFILE_CLIENT_LIMIT - 1
    }

    /// `usesProvider(provider)`.
    pub fn uses_provider(&self, provider: &str) -> bool {
        self.list().iter().any(|running| running.provider == provider)
    }

    /// The start of `run(client, generate)`.
    pub fn begin(&self, provider: &str) -> ProfileRun<'_> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let cancelled = Arc::new(AtomicBool::new(false));
        self.list().push(Running { id, provider: provider.to_string(), cancelled: Arc::clone(&cancelled) });
        ProfileRun { clients: self, id, cancelled }
    }

    /// `stopEndpointClients()`: marks every client of a custom provider harness as cancelled; the caller stops them.
    pub fn cancel_endpoint_clients(&self) {
        for running in self.list().iter().filter(|running| crate::providers::drivers::is_custom_provider_harness(&running.provider)) {
            running.cancelled.store(true, Ordering::SeqCst);
        }
    }
}
