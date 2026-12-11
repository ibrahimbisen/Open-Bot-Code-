//! The life of the servers on this computer (`LocalServers` of `src/main/local-servers/local-servers.ts`) as Electron
//! main runs it (`application-services.ts`): `load()` at the start, `initialize()` and `accountChanged()` after the
//! remote servers, `stop()` at `TEARDOWN_ORDER.localServers` (57). Not in a local server child (Electron:
//! `localServerChild || serverModeEnvironment ? null : new LocalServers(...)`).
//!
//! The service is WS's: it installs itself with [`install_local_servers`] when its group registers (before
//! [`super::start`] runs). Until then [`NoLocalServerLife`]: nothing to load, start or stop.
use crate::channels::Context;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, PoisonError, RwLock};

pub type LifeFuture<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

/// The life of the servers on this computer.
pub trait LocalServerLife: Send + Sync {
    /// `load()`: reads the registry of the servers.
    fn load(&self) -> LifeFuture<'_> {
        Box::pin(async { Ok(()) })
    }
    /// `initialize()`: starts the servers that ran at the last quit.
    fn initialize(&self) -> LifeFuture<'_> {
        Box::pin(async { Ok(()) })
    }
    /// `accountChanged()`: the servers follow the signed-in account.
    fn account_changed(&self) -> LifeFuture<'_> {
        Box::pin(async { Ok(()) })
    }
    /// `stop()`: stops the server processes.
    fn stop(&self) -> LifeFuture<'_> {
        Box::pin(async { Ok(()) })
    }
}

/// No servers on this computer yet (the default until WS installs `LocalServers`).
pub struct NoLocalServerLife;

impl LocalServerLife for NoLocalServerLife {}

struct Slot(RwLock<Arc<dyn LocalServerLife>>);

fn slot(context: &Context) -> Arc<Slot> {
    context.shared(|_| Slot(RwLock::new(Arc::new(NoLocalServerLife))))
}

/// Installs the servers on this computer (WS, from its group's `register`).
pub fn install_local_servers(context: &Context, servers: Arc<dyn LocalServerLife>) {
    #[cfg(test)]
    let servers = preset::take().unwrap_or(servers);
    *slot(context).0.write().unwrap_or_else(PoisonError::into_inner) = servers;
}

/// A handle that always calls the installed servers (read at each call, so a later install counts).
pub fn local_servers(context: &Context) -> Arc<dyn LocalServerLife> {
    Arc::new(Installed(slot(context)))
}

struct Installed(Arc<Slot>);

impl Installed {
    fn current(&self) -> Arc<dyn LocalServerLife> {
        Arc::clone(&self.0.0.read().unwrap_or_else(PoisonError::into_inner))
    }
}

impl LocalServerLife for Installed {
    fn load(&self) -> LifeFuture<'_> {
        let servers = self.current();
        Box::pin(async move { servers.load().await })
    }
    fn initialize(&self) -> LifeFuture<'_> {
        let servers = self.current();
        Box::pin(async move { servers.initialize().await })
    }
    fn account_changed(&self) -> LifeFuture<'_> {
        let servers = self.current();
        Box::pin(async move { servers.account_changed().await })
    }
    fn stop(&self) -> LifeFuture<'_> {
        let servers = self.current();
        Box::pin(async move { servers.stop().await })
    }
}

/// Tests: [`crate::Services::register_with`] starts the app's services as soon as the groups are registered, on other
/// threads, so a fake installed afterwards can come too late. A fake preset on the calling thread is installed in place
/// of the group's own service while it registers.
#[cfg(test)]
pub mod preset {
    use super::LocalServerLife;
    use std::cell::RefCell;
    use std::sync::Arc;

    thread_local! {
        static PRESET: RefCell<Option<Arc<dyn LocalServerLife>>> = const { RefCell::new(None) };
    }

    pub fn set(servers: Arc<dyn LocalServerLife>) {
        PRESET.with(|slot| *slot.borrow_mut() = Some(servers));
    }

    pub(super) fn take() -> Option<Arc<dyn LocalServerLife>> {
        PRESET.with(|slot| slot.borrow_mut().take())
    }
}
