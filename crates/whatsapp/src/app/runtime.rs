//! Port of `whatsapp-runtime.ts`: the open WhatsApp connections of the app (a device store, a session and the chat
//! state each, by store id), the files folder, and the policy that says who may talk to a number.
//!
//! Tasks (pattern D7): the runtime owns every task of its connections in one `JoinSet` (the session loops and the
//! archive download queues), each with a child of the runtime's cancellation token. `close` cancels a connection's
//! tasks; [`WhatsAppRuntime::shutdown`] cancels all of them and waits a short grace time before aborting the rest.
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, UNIX_EPOCH};

use async_trait::async_trait;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::archive::{resolve, WhatsAppHistory};
use super::chats::WhatsAppChats;
use super::number::user_part;
use super::senders::{is_read_only_chat, PairingRequested, SenderRules};
use crate::media::MediaHttp;
use crate::noise::WA_CERT_PUBLIC_KEY;
use crate::session::{SessionOptions, Timings, VersionFetcher, WhatsAppSession};
use crate::socket::Dialer;
use crate::store::{system_clock, Clock, DeviceStore, StoreError};

/// `PART_FILE_MAX_AGE_MS`.
const PART_FILE_MAX_AGE_MS: i64 = 60 * 60_000;
/// How long `shutdown` waits for the tasks to end before it aborts them.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// `WhatsAppPolicy`: the sender rules, pairing requests and history of a number (`WhatsAppConnect` implements it in
/// the service; the app bridge asks the TypeScript one).
#[async_trait]
pub trait WhatsAppPolicy: Send + Sync {
    /// `rules(workspaceId)`, read fresh.
    async fn rules(&self, workspace_id: &str) -> SenderRules;
    /// The rules without waiting (the last ones read). Used where the TypeScript reads them in a synchronous call
    /// (`placeId` and the read-only check of a send).
    fn known_rules(&self, workspace_id: &str) -> SenderRules;
    /// `pairing(workspaceId, senderId, name)`.
    async fn pairing(&self, workspace_id: &str, sender_id: &str, name: &str) -> Option<PairingRequested>;
    /// `history(workspaceId)`.
    fn history(&self, workspace_id: &str) -> Option<WhatsAppHistory>;
}

/// `NO_RULES`: only the owner's own chat.
pub fn no_rules() -> SenderRules {
    SenderRules { own_number: true, ..SenderRules::default() }
}

/// The policy before one is set: no senders, no pairing, no history.
pub struct NoPolicy;

#[async_trait]
impl WhatsAppPolicy for NoPolicy {
    async fn rules(&self, _workspace_id: &str) -> SenderRules {
        no_rules()
    }
    fn known_rules(&self, _workspace_id: &str) -> SenderRules {
        no_rules()
    }
    async fn pairing(&self, _workspace_id: &str, _sender_id: &str, _name: &str) -> Option<PairingRequested> {
        None
    }
    fn history(&self, _workspace_id: &str) -> Option<WhatsAppHistory> {
        None
    }
}

/// Told when a connection opens or closes (the app bridge mirrors the session states to TypeScript). Called with the
/// runtime's lock held, so the reports come in the order of the opens and closes: it must not block and must not
/// call the runtime.
pub trait RuntimeObserver: Send + Sync {
    fn opened(&self, handle: &Arc<ConnectionHandle>);
    fn closed(&self, store_id: &str);
}

/// `WhatsAppRuntimeOptions`.
pub struct RuntimeOptions {
    pub root: PathBuf,
    pub dialer: Arc<dyn Dialer + Send + Sync>,
    pub media: MediaHttp,
    pub timings: Timings,
    pub cert_root: [u8; 32],
    pub fetch_version: Option<VersionFetcher>,
    pub clock: Clock,
}

impl RuntimeOptions {
    /// The app's settings: WhatsApp's server, the web version from WhatsApp's site, the system clock.
    pub fn app(root: PathBuf) -> Self {
        RuntimeOptions {
            root,
            dialer: Arc::new(crate::ws::WsDialer::whatsapp()),
            media: MediaHttp::default(),
            timings: Timings::default(),
            cert_root: WA_CERT_PUBLIC_KEY,
            fetch_version: Some(crate::session::web_version_fetcher()),
            clock: system_clock(),
        }
    }
}

/// `WhatsAppConnectionHandle`.
pub struct ConnectionHandle {
    pub store_id: String,
    pub store: Arc<DeviceStore>,
    pub session: Arc<WhatsAppSession>,
    pub chats: Arc<WhatsAppChats>,
    cancel: CancellationToken,
}

impl ConnectionHandle {
    /// A token that ends with this connection (for tasks that belong to it).
    pub fn child_token(&self) -> CancellationToken {
        self.cancel.child_token()
    }
}

type PolicyCell = Arc<RwLock<Arc<dyn WhatsAppPolicy>>>;

/// `WhatsAppRuntime`.
pub struct WhatsAppRuntime {
    options: RuntimeOptions,
    policy: PolicyCell,
    open: Mutex<HashMap<String, Arc<ConnectionHandle>>>,
    observer: RwLock<Option<Arc<dyn RuntimeObserver>>>,
    tasks: Mutex<JoinSet<()>>,
    cancel: CancellationToken,
}

impl WhatsAppRuntime {
    pub fn new(options: RuntimeOptions) -> Arc<Self> {
        Arc::new(WhatsAppRuntime {
            options,
            policy: Arc::new(RwLock::new(Arc::new(NoPolicy))),
            open: Mutex::default(),
            observer: RwLock::new(None),
            tasks: Mutex::default(),
            cancel: CancellationToken::new(),
        })
    }

    /// Sets the observer of opened and closed connections.
    pub fn set_observer(&self, observer: Arc<dyn RuntimeObserver>) {
        *self.observer.write().unwrap_or_else(|e| e.into_inner()) = Some(observer);
    }

    fn observer(&self) -> Option<Arc<dyn RuntimeObserver>> {
        self.observer.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn open_handles(&self) -> MutexGuard<'_, HashMap<String, Arc<ConnectionHandle>>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn policy(&self) -> Arc<dyn WhatsAppPolicy> {
        Arc::clone(&self.policy.read().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn set_policy(&self, policy: Arc<dyn WhatsAppPolicy>) {
        *self.policy.write().unwrap_or_else(|e| e.into_inner()) = policy;
    }

    pub fn root(&self) -> &Path {
        &self.options.root
    }

    pub fn store_path(&self, store_id: &str) -> PathBuf {
        self.options.root.join(format!("{store_id}.db"))
    }

    pub fn files_path(&self, connection_id: &str) -> PathBuf {
        self.options.root.join("files").join(connection_id)
    }

    /// `deleteFiles`.
    pub fn delete_files(&self, connection_id: &str) -> std::io::Result<()> {
        match std::fs::remove_dir_all(self.files_path(connection_id)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// `deleteSavedFiles`: only paths inside the files folder.
    pub fn delete_saved_files(&self, paths: &[String]) {
        let files = resolve(&self.options.root.join("files"));
        let prefix = format!("{}{MAIN_SEPARATOR}", files.to_string_lossy());
        for path in paths {
            if resolve(Path::new(path)).to_string_lossy().starts_with(&prefix) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// `pruneFiles`: saved files older than `saved_before_ms`, and `.part` files older than an hour.
    pub fn prune_files(&self, saved_before_ms: i64) {
        let root = self.options.root.join("files");
        let Ok(folders) = std::fs::read_dir(&root) else { return };
        let parts_before = (self.options.clock)() - PART_FILE_MAX_AGE_MS;
        for folder in folders.flatten() {
            if !folder.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let Ok(files) = std::fs::read_dir(folder.path()) else { continue };
            for file in files.flatten() {
                if !file.file_type().is_ok_and(|kind| kind.is_file()) {
                    continue;
                }
                let before = if file.file_name().to_string_lossy().ends_with(".part") {
                    parts_before
                } else {
                    saved_before_ms
                };
                let modified = file
                    .metadata()
                    .ok()
                    .and_then(|meta| meta.modified().ok())
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map(|since| since.as_millis() as i64);
                if modified.is_some_and(|modified| modified < before) {
                    let _ = std::fs::remove_file(file.path());
                }
            }
        }
    }

    /// `open`: the connection of a store, opened once (`pairing` for a new link).
    pub fn open(&self, store_id: &str, key: &[u8], pairing: bool) -> Result<Arc<ConnectionHandle>, StoreError> {
        let handle = {
            let mut open = self.open_handles();
            if let Some(current) = open.get(store_id) {
                return Ok(Arc::clone(current));
            }
            let store =
                Arc::new(DeviceStore::open(&self.store_path(store_id), key, Arc::clone(&self.options.clock))?);
            let session = self.session(&store, pairing);
            let handle = Arc::new(ConnectionHandle {
                store_id: store_id.to_string(),
                store,
                session: Arc::clone(&session),
                chats: Arc::new(WhatsAppChats::new()),
                cancel: self.cancel.child_token(),
            });
            self.spawn(session.run(handle.child_token()));
            open.insert(store_id.to_string(), Arc::clone(&handle));
            if let Some(observer) = self.observer() {
                observer.opened(&handle);
            }
            handle
        };
        Ok(handle)
    }

    fn session(&self, store: &Arc<DeviceStore>, pairing: bool) -> Arc<WhatsAppSession> {
        let policy = Arc::clone(&self.policy);
        let creds_store = Arc::clone(store);
        let read_only = move |jid: &str| {
            let number = creds_store.creds().me.map(|me| user_part(&me.id)).unwrap_or_default();
            if number.is_empty() {
                return false;
            }
            let policy = Arc::clone(&policy.read().unwrap_or_else(|e| e.into_inner()));
            is_read_only_chat(&policy.known_rules(&number), jid)
        };
        WhatsAppSession::new(SessionOptions {
            store: Arc::clone(store),
            dialer: Arc::clone(&self.options.dialer),
            pairing,
            fetch_version: self.options.fetch_version.clone(),
            read_only: Arc::new(read_only),
            timings: self.options.timings.clone(),
            cert_root: self.options.cert_root,
            media: self.options.media.clone(),
        })
    }

    /// Runs a task of the runtime (a connection's loop); finished tasks are collected here too.
    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        while tasks.try_join_next().is_some() {}
        tasks.spawn(task);
    }

    /// `promote`: a linked pairing session becomes a normal one.
    pub fn promote(&self, store_id: &str) {
        if let Some(handle) = self.get(store_id) {
            handle.session.finish_pairing();
        }
    }

    pub fn get(&self, store_id: &str) -> Option<Arc<ConnectionHandle>> {
        self.open_handles().get(store_id).cloned()
    }

    /// The open store ids.
    pub fn store_ids(&self) -> Vec<String> {
        self.open_handles().keys().cloned().collect()
    }

    /// `close`: the connection's tasks stop, the archive detaches and the store closes.
    pub fn close(&self, store_id: &str) {
        let handle = {
            let mut open = self.open_handles();
            let handle = open.remove(store_id);
            if handle.is_some()
                && let Some(observer) = self.observer()
            {
                observer.closed(store_id);
            }
            handle
        };
        if let Some(handle) = handle {
            handle.chats.detach();
            handle.cancel.cancel();
            handle.session.stop();
            handle.store.close();
        }
    }

    /// `closeAll`.
    pub fn close_all(&self) {
        for store_id in self.store_ids() {
            self.close(&store_id);
        }
    }

    /// `delete`: closes the store and deletes its files.
    pub fn delete(&self, store_id: &str) {
        self.close(store_id);
        let path = self.store_path(store_id).to_string_lossy().to_string();
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let _ = std::fs::remove_file(format!("{path}{suffix}"));
        }
    }

    /// Closes every connection and waits for its tasks (aborting what still runs after a short grace).
    pub async fn shutdown(&self) {
        self.close_all();
        self.cancel.cancel();
        let mut tasks = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(|e| e.into_inner()));
        let joined = tokio::time::timeout(SHUTDOWN_GRACE, async { while tasks.join_next().await.is_some() {} }).await;
        if joined.is_err() {
            tasks.abort_all();
            while tasks.join_next().await.is_some() {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ws::WsDialer;

    fn runtime(root: &Path) -> Arc<WhatsAppRuntime> {
        WhatsAppRuntime::new(RuntimeOptions {
            root: root.to_path_buf(),
            dialer: Arc::new(WsDialer::local("127.0.0.1:9")),
            media: MediaHttp::default(),
            timings: Timings::default(),
            cert_root: [0; 32],
            fetch_version: None,
            clock: system_clock(),
        })
    }

    #[tokio::test]
    async fn opens_once_closes_and_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = runtime(dir.path());
        let key = crate::store::new_store_key();
        let first = runtime.open("s1", &key, true).unwrap();
        let again = runtime.open("s1", &key, false).unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        assert!(dir.path().join("s1.db").exists());
        runtime.close("s1");
        assert!(runtime.get("s1").is_none());
        let reopened = runtime.open("s1", &key, false).unwrap();
        assert!(!Arc::ptr_eq(&first, &reopened));
        assert!(matches!(runtime.open("s2", &[1u8; 32], false).map(|_| ()), Ok(())));
        runtime.delete("s1");
        assert!(!dir.path().join("s1.db").exists());
        // The other key cannot read the store of s2.
        runtime.close("s2");
        assert!(matches!(runtime.open("s2", &[2u8; 32], false).map(|_| ()), Err(StoreError::Unreadable)));
        runtime.shutdown().await;
    }

    #[test]
    fn deletes_only_files_inside_the_files_folder() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = runtime(dir.path());
        let folder = runtime.files_path("C1");
        std::fs::create_dir_all(&folder).unwrap();
        let inside = folder.join("a.jpg");
        let outside = dir.path().join("b.jpg");
        std::fs::write(&inside, b"a").unwrap();
        std::fs::write(&outside, b"b").unwrap();
        runtime.delete_saved_files(&[
            inside.to_string_lossy().to_string(),
            outside.to_string_lossy().to_string(),
            format!("{}/../b.jpg", folder.to_string_lossy()),
        ]);
        assert!(!inside.exists());
        assert!(outside.exists());
        std::fs::write(folder.join("old.part"), b"p").unwrap();
        std::fs::write(folder.join("new.jpg"), b"n").unwrap();
        runtime.prune_files(0);
        assert!(folder.join("new.jpg").exists(), "newer than the cutoff");
        runtime.prune_files(i64::MAX);
        assert!(!folder.join("new.jpg").exists());
        assert!(folder.join("old.part").exists(), "a part file is kept for an hour");
        runtime.delete_files("C1").unwrap();
        assert!(!folder.exists());
        runtime.delete_files("C1").unwrap();
    }
}
