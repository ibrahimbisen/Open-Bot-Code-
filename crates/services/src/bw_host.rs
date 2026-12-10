//! The Bitwarden connector as a long-lived host (`BitwardenConnectorService` of `bitwarden-connector-service.ts`):
//! the session, one CLI call at a time, the 8-hour idle timer, the API key connect that runs in the background, and
//! the status events. The session key that `bw unlock` prints and the stored API key stay in this process.
//!
//! Each step keeps the order of the TypeScript code. Where the TypeScript code compares objects (`this.#session ===
//! session`), this code compares `Arc` pointers. The state lock is held for the parts that run without a pause in
//! JavaScript, and never while the CLI runs. Every status change is an event with a number (`seq`) that grows, and
//! each result carries the number of its status, so that the app can put events and results in order.
use crate::bitwarden::{self, BwCli, BwError, ITEM_ID, RunError, SHARED_FOLDER, Status, args, decode_item, host_error, item_matches, server_address, text};
use crate::bw_cli::{Abort, CliFinder, CliInstaller, CliRunner};
use crate::connectors::{BitwardenRecord, ConnectorStore};
use crate::secret_cipher::AppCipher;
use crate::{METHOD_NOT_FOUND, ServiceError};
use codebot_catalog::skills::js_trim;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// `IDLE_MS`: a session ends after 8 hours without a CLI call.
pub const IDLE: Duration = Duration::from_secs(8 * 60 * 60);
/// How long `dispose` waits for a connect that runs in the background. After the stop it cannot change anything
/// (each step checks the attempt), so a download that does not end in time is left to end by itself.
const DISPOSE_WAIT: Duration = Duration::from_secs(10);

/// Gets the host's events: `(name, payload)` with the names `changed`, `log` and `keyFileMade`.
pub type Emitter = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// `registerSecretValue(value, { allowShort })`: the app's process-wide redaction (`codebot_runtime::redaction`). The
/// host registers the saved record at load and connect (`registerRecord`), the unlocked session key and each value of
/// `secretFor`, at the same points as `bitwarden-connector-service.ts`. None: nothing is registered (the TypeScript
/// app registers on its side when it runs this host).
pub type SecretSink = Arc<dyn Fn(&str, bool) + Send + Sync>;

/// The parts that reach the system; tests give their own.
#[derive(Clone)]
pub struct HostParts {
    pub runner: Arc<dyn CliRunner>,
    pub finder: Arc<dyn CliFinder>,
    /// None: the installer of the `cliInstall` parameter (`managedBitwardenCli`), if any.
    pub installer: Option<Arc<dyn CliInstaller>>,
    pub idle: Duration,
    /// `Date.now()`.
    pub now_ms: Arc<dyn Fn() -> f64 + Send + Sync>,
}

impl HostParts {
    /// The real CLI, `findCli`, 8 hours.
    pub fn system() -> Self {
        Self {
            runner: Arc::new(crate::bw_cli::SystemRunner),
            finder: Arc::new(crate::bw_cli::SystemFinder),
            installer: None,
            idle: IDLE,
            now_ms: Arc::new(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64)),
        }
    }
}

struct Session {
    executable: String,
    env: Mutex<BTreeMap<String, String>>,
    folder_id: Mutex<String>,
    abort: Abort,
}

struct Connecting {
    abort: Abort,
    server_url: String,
}

#[derive(Default)]
struct State {
    session: Option<Arc<Session>>,
    connecting: Option<Arc<Connecting>>,
    unlock_abort: Option<Abort>,
    error: Option<String>,
    attempt: u64,
    /// The number of the last `changed` event.
    seq: u64,
}

#[derive(Default)]
struct Timer {
    deadline: Option<Instant>,
    stopped: bool,
}

/// A status and the number of the last event before it.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub seq: u64,
    pub status: Status,
}

pub struct BwHost {
    /// Names this host in its events and results: after a restart of the process a new host counts from 0 again.
    instance: String,
    parts: HostParts,
    store_path: PathBuf,
    data_directory: PathBuf,
    store: Mutex<ConnectorStore<BitwardenRecord>>,
    /// The cipher of the latest call (the store has a copy): it tells when Rust made the key file.
    cipher: Mutex<AppCipher>,
    /// The store's own queue (`#queue` of BitwardenConnectorStore).
    store_queue: Mutex<()>,
    state: Mutex<State>,
    /// One CLI call at a time (`#queue`).
    queue: Mutex<()>,
    /// One unlock with the stored connection at a time (`#unlocking`).
    unlocking: Mutex<()>,
    /// The CLI runs that have not ended (`#running`).
    running: (Mutex<usize>, Condvar),
    timer: Arc<(Mutex<Timer>, Condvar)>,
    emitter: Mutex<Option<Emitter>>,
    secrets: Mutex<Option<SecretSink>>,
    background: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

static NEXT_HOST: AtomicU64 = AtomicU64::new(1);

/// A name no other host has, in this process or in an earlier one.
fn instance_id() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{}-{nanos:x}-{}", std::process::id(), NEXT_HOST.fetch_add(1, Ordering::Relaxed))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn is_session(state: &State, session: &Arc<Session>) -> bool {
    state.session.as_ref().is_some_and(|s| Arc::ptr_eq(s, session))
}

fn is_connecting(state: &State, attempt: &Arc<Connecting>) -> bool {
    state.connecting.as_ref().is_some_and(|c| Arc::ptr_eq(c, attempt))
}

fn ready_session(state: &State) -> Option<Arc<Session>> {
    state.session.as_ref().filter(|s| !lock(&s.folder_id).is_empty()).cloned()
}

impl BwHost {
    pub fn new(parts: HostParts, store_path: PathBuf, data_directory: PathBuf, cipher: AppCipher) -> Arc<Self> {
        let host = Arc::new(Self {
            instance: instance_id(),
            store: Mutex::new(ConnectorStore::new(store_path.clone(), Box::new(cipher.clone()))),
            cipher: Mutex::new(cipher),
            store_path,
            data_directory,
            parts,
            store_queue: Mutex::new(()),
            state: Mutex::new(State::default()),
            queue: Mutex::new(()),
            unlocking: Mutex::new(()),
            running: (Mutex::new(0), Condvar::new()),
            timer: Arc::new((Mutex::new(Timer::default()), Condvar::new())),
            emitter: Mutex::new(None),
            secrets: Mutex::new(None),
            background: Mutex::new(Vec::new()),
        });
        let weak = Arc::downgrade(&host);
        let timer = host.timer.clone();
        std::thread::spawn(move || idle_timer(&weak, &timer));
        host
    }

    pub fn set_emitter(&self, emitter: Emitter) {
        *lock(&self.emitter) = Some(emitter);
    }

    pub fn set_secret_sink(&self, sink: SecretSink) {
        *lock(&self.secrets) = Some(sink);
    }

    fn register_secret(&self, value: &str, allow_short: bool) {
        let sink = lock(&self.secrets).clone();
        if let Some(sink) = sink {
            sink(value, allow_short);
        }
    }

    /// `registerRecord(record)`.
    fn register_record(&self, client_id: &str, client_secret: &str, master_password: &str) {
        self.register_secret(client_id, false);
        self.register_secret(client_secret, false);
        self.register_secret(master_password, true);
    }

    /// The cipher for the next store reads and writes (the app's storage state can change between calls).
    pub fn set_cipher(&self, cipher: AppCipher) {
        lock(&self.store).set_cipher(Box::new(cipher.clone()));
        *lock(&self.cipher) = cipher;
    }

    fn send(&self, event: &str, mut payload: Value) {
        payload["storePath"] = json!(self.store_path);
        payload["instance"] = json!(self.instance);
        let emitter = lock(&self.emitter).clone();
        if let Some(emit) = emitter {
            emit(event, payload);
        }
    }

    /// A line of the app log: `logger.<level>(message, { cause })` of the TypeScript service.
    fn log(&self, level: &str, message: &str, cause: Option<String>) {
        self.send("log", json!({ "scope": "bitwarden-connector", "level": level, "message": message, "cause": cause, "fields": null }));
    }

    /// `status()` with the state lock held.
    fn status_of(&self, state: &State) -> Status {
        let stored = lock(&self.store).read_record().map(|r| r.server_url.clone());
        Status {
            connected: state.connecting.is_none() && (ready_session(state).is_some() || stored.is_some()),
            connecting: state.connecting.is_some(),
            server_url: state.connecting.as_ref().map(|c| c.server_url.clone()).or(stored),
            error: state.error.clone(),
        }
    }

    fn snapshot_of(&self, state: &State) -> Snapshot {
        Snapshot { seq: state.seq, status: self.status_of(state) }
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot_of(&lock(&self.state))
    }

    /// `connected()`.
    pub fn connected(&self) -> bool {
        self.snapshot().status.connected
    }

    /// `#emit()`: sent with the state lock held, so that the events keep the order of the changes.
    fn emit(&self, state: &mut State) {
        state.seq += 1;
        let status = self.status_of(state);
        self.send("changed", json!({ "seq": state.seq, "status": status }));
    }

    /// `#touch()`: the session ends after the idle time without a call.
    fn touch(&self) {
        let (timer, wake) = &*self.timer;
        lock(timer).deadline = Some(Instant::now() + self.parts.idle);
        wake.notify_all();
    }

    fn clear_timer(&self) {
        let (timer, wake) = &*self.timer;
        lock(timer).deadline = None;
        wake.notify_all();
    }

    /// `#dropSession()`.
    fn drop_session(&self, state: &mut State) {
        state.attempt += 1;
        if let Some(session) = state.session.take() {
            session.abort.abort();
        }
        self.clear_timer();
        self.emit(state);
    }

    /// `#stop()`.
    fn stop(&self, state: &mut State) {
        if let Some(connecting) = state.connecting.take() {
            connecting.abort.abort();
        }
        if let Some(abort) = state.unlock_abort.take() {
            abort.abort();
        }
        self.drop_session(state);
    }

    /// `Promise.allSettled([...this.#running])`.
    fn wait_running(&self) {
        let (count, idle) = &self.running;
        let mut count = lock(count);
        while *count > 0 {
            count = idle.wait(count).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// `#call(session, args, secrets)`.
    fn call(&self, session: &Arc<Session>, arguments: &[String], secrets: &BTreeMap<String, String>) -> Result<String, BwError> {
        let _queue = lock(&self.queue);
        if !is_session(&lock(&self.state), session) {
            return Err(BwError::failed());
        }
        let mut env = lock(&session.env).clone();
        env.extend(secrets.iter().map(|(k, v)| (k.clone(), v.clone())));
        *lock(&self.running.0) += 1;
        let warn = |message: &str, fields: Value| {
            self.send("log", json!({ "scope": "windows-process-tree", "level": "warn", "message": message, "cause": null, "fields": fields }));
        };
        let result = self.parts.runner.run(&session.executable, arguments, &env, &session.abort, &warn);
        *lock(&self.running.0) -= 1;
        self.running.1.notify_all();
        let value = result.map_err(|error| match error {
            RunError::KeyIdBackfill => BwError::KeyIdBackfill,
            RunError::Failed => BwError::failed(),
        })?;
        // The check and the new idle time are one step, as in JavaScript: a session that ended meanwhile gets none.
        let state = lock(&self.state);
        if !is_session(&state, session) {
            return Err(BwError::failed());
        }
        self.touch();
        Ok(value)
    }

    fn call_plain(&self, session: &Arc<Session>, arguments: &[String]) -> Result<String, BwError> {
        self.call(session, arguments, &BTreeMap::new())
    }

    /// `#openFolder(session)`.
    fn open_folder(&self, session: &Arc<Session>) -> Result<(), BwError> {
        self.call_plain(session, &args::sync())?;
        let output = self.call_plain(session, &args::list_folders())?;
        let folders = parse_folders(&output).ok_or_else(BwError::failed)?;
        let shared: Vec<&Option<String>> = folders.iter().filter(|(_, name)| name == SHARED_FOLDER).map(|(id, _)| id).collect();
        let [Some(id)] = shared.as_slice() else { return Err(BwError::Message(text::FOLDER_MISSING.to_owned())) };
        if id.is_empty() {
            return Err(BwError::Message(text::FOLDER_MISSING.to_owned()));
        }
        *lock(&session.folder_id) = id.clone();
        let mut state = lock(&self.state);
        state.error = None;
        self.touch();
        self.emit(&mut state);
        Ok(())
    }

    /// `load()`: reads the record file. A cipher that did not run (`NOT_RUN`) fails the call; the app then runs its
    /// TypeScript service. A file that cannot be read is logged, like the TypeScript service does.
    pub fn load(&self) -> Result<(), ServiceError> {
        let error = {
            let _queue = lock(&self.store_queue);
            lock(&self.store).load_checked()?
        };
        if let Some(cause) = error {
            self.log("warn", "The Bitwarden connection file could not be read.", Some(cause));
        }
        let record = lock(&self.store).read_record().cloned();
        if let Some(record) = record {
            self.register_record(&record.client_id, &record.client_secret, &record.master_password);
        }
        Ok(())
    }

    /// `connect(key)`: a session key from `bw unlock` in the user's terminal.
    pub fn connect(&self, key: &str) -> Result<Snapshot, BwError> {
        self.disconnect()?;
        self.register_secret(key, false);
        let attempt = lock(&self.state).attempt;
        let cli: BwCli = self.parts.finder.find(true)?;
        let mut env = BTreeMap::new();
        if let Some(path) = cli.launch_path {
            env.insert("PATH".to_owned(), path);
        }
        env.insert("BW_SESSION".to_owned(), key.to_owned());
        let session = Arc::new(Session { executable: cli.executable, env: Mutex::new(env), folder_id: Mutex::new(String::new()), abort: Abort::new() });
        {
            let mut state = lock(&self.state);
            if attempt != state.attempt {
                return Ok(self.snapshot_of(&state));
            }
            state.session = Some(session.clone());
        }
        match self.open_folder(&session) {
            Ok(()) => Ok(self.snapshot()),
            Err(error) => {
                let mut state = lock(&self.state);
                if is_session(&state, &session) {
                    self.drop_session(&mut state);
                }
                Err(error)
            }
        }
    }

    /// `connectWithApiKey(input)`: checks the input, then signs in, unlocks and keeps the record in the background.
    /// Gives the status at once (connecting).
    pub fn connect_with_api_key(self: &Arc<Self>, server_url: &str, client_id: &str, client_secret: &str, master_password: &str) -> Result<Snapshot, BwError> {
        let connected_at = (self.parts.now_ms)();
        let (client_id, client_secret) = (js_trim(client_id).to_owned(), js_trim(client_secret).to_owned());
        self.register_record(&client_id, &client_secret, master_password);
        let address = server_address(server_url).filter(|_| !client_id.is_empty() && !client_secret.is_empty() && !master_password.is_empty());
        let Some(address) = address else {
            let mut state = lock(&self.state);
            state.error = Some(text::HOST_INPUT.to_owned());
            self.emit(&mut state);
            return Ok(self.snapshot_of(&state));
        };
        let record = BitwardenRecord { server_url: address.clone(), client_id, client_secret, master_password: master_password.to_owned(), connected_at };
        self.disconnect()?;
        let attempt = Arc::new(Connecting { abort: Abort::new(), server_url: address });
        let snapshot = {
            let mut state = lock(&self.state);
            state.connecting = Some(attempt.clone());
            self.emit(&mut state);
            self.snapshot_of(&state)
        };
        let host = self.clone();
        let worker = std::thread::spawn(move || host.connect_in_background(&attempt, &record));
        let mut background = lock(&self.background);
        background.retain(|w| !w.is_finished());
        background.push(worker);
        Ok(snapshot)
    }

    /// The forked part of `connectWithApiKey`.
    fn connect_in_background(&self, attempt: &Arc<Connecting>, record: &BitwardenRecord) {
        let result = self.unlock(record, &attempt.abort).and_then(|session| {
            let current = || {
                let state = lock(&self.state);
                is_connecting(&state, attempt) && is_session(&state, &session)
            };
            match self.store_write(record.clone(), current) {
                Ok(true) => Ok(()),
                Ok(false) => Err(BwError::failed()),
                Err(error) => Err(error.into()),
            }
        });
        if let Err(cause) = result {
            let mut state = lock(&self.state);
            if is_connecting(&state, attempt) {
                self.log("warn", "Unable to connect Bitwarden with an API key", Some(cause.text()));
                state.error = Some(host_error(cause.message()));
                self.drop_session(&mut state);
                drop(state);
                self.wait_running();
                if is_connecting(&lock(&self.state), attempt) {
                    let _ = crate::bw_cli::remove_path(&self.data_directory);
                }
            }
        }
        let mut state = lock(&self.state);
        if is_connecting(&state, attempt) {
            state.connecting = None;
            self.emit(&mut state);
        }
    }

    /// `store.write(record, current)` of BitwardenConnectorStore; `current()` is read without the store lock.
    fn store_write(&self, record: BitwardenRecord, current: impl Fn() -> bool) -> Result<bool, ServiceError> {
        let _queue = lock(&self.store_queue);
        if !current() {
            return Ok(false);
        }
        let written = lock(&self.store).write_file(&record);
        self.report_key_file();
        written?;
        if !current() {
            lock(&self.store).remove_file()?;
            lock(&self.store).set_record(None);
            return Ok(false);
        }
        lock(&self.store).set_record(Some(record));
        Ok(true)
    }

    /// Rust made the key file in the background: the app's warning (`keyFileMade` of its cipher).
    fn report_key_file(&self) {
        let made = lock(&self.cipher).key_file_made();
        if !made.is_null() {
            self.send("keyFileMade", json!({ "reason": made }));
        }
    }

    /// `disconnect()`: ends the session and any connect, then removes the record and the CLI data.
    pub fn disconnect(&self) -> Result<Snapshot, BwError> {
        {
            let mut state = lock(&self.state);
            self.stop(&mut state);
            state.error = None;
        }
        self.wait_running();
        {
            // `store.clear()`: the record goes at once, the file in the store's queue.
            lock(&self.store).set_record(None);
            let _queue = lock(&self.store_queue);
            lock(&self.store).clear()?;
        }
        crate::bw_cli::remove_path(&self.data_directory).map_err(|e| BwError::Message(e.to_string()))?;
        let mut state = lock(&self.state);
        self.emit(&mut state);
        Ok(self.snapshot_of(&state))
    }

    /// `dispose()`: stops everything and waits for the CLI and for the connect in the background.
    pub fn dispose(&self) {
        {
            let mut state = lock(&self.state);
            self.stop(&mut state);
        }
        let workers: Vec<_> = lock(&self.background).drain(..).collect();
        let deadline = Instant::now() + DISPOSE_WAIT;
        for worker in workers {
            while !worker.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
        self.wait_running();
    }

    /// `#ready()`: the open session, or an unlock with the stored record. None when there is nothing to use.
    fn ready(&self) -> Result<Option<Arc<Session>>, BwError> {
        {
            let state = lock(&self.state);
            if let Some(session) = ready_session(&state) {
                return Ok(Some(session));
            }
            if state.connecting.is_some() || lock(&self.store).read_record().is_none() {
                return Ok(None);
            }
        }
        let _unlocking = lock(&self.unlocking);
        let (record, abort) = {
            let mut state = lock(&self.state);
            if let Some(session) = ready_session(&state) {
                return Ok(Some(session));
            }
            let record = lock(&self.store).read_record().cloned();
            let Some(record) = record.filter(|_| state.connecting.is_none()) else { return Ok(None) };
            let abort = Abort::new();
            state.unlock_abort = Some(abort.clone());
            (record, abort)
        };
        let result = self.unlock(&record, &abort);
        if let Err(cause) = &result
            && !abort.aborted()
        {
            self.log("warn", "Unable to unlock Bitwarden with the stored connection", Some(cause.text()));
            let mut state = lock(&self.state);
            state.error = Some(host_error(cause.message()));
            self.emit(&mut state);
        }
        let mut state = lock(&self.state);
        if state.unlock_abort.as_ref().is_some_and(|a| a.same(&abort)) {
            state.unlock_abort = None;
        }
        result.map(Some)
    }

    /// `#unlock(record, signal)`: finds (or installs) the CLI, signs in when needed, unlocks and opens the folder.
    fn unlock(&self, record: &BitwardenRecord, signal: &Abort) -> Result<Arc<Session>, BwError> {
        let attempt = lock(&self.state).attempt;
        let executable = match self.parts.finder.find(false) {
            Ok(cli) => cli.executable,
            Err(_) => match &self.parts.installer {
                Some(installer) => installer.install(signal)?,
                None => return Err(BwError::failed()),
            },
        };
        if attempt != lock(&self.state).attempt || signal.aborted() {
            return Err(BwError::failed());
        }
        let base = BTreeMap::from([("BITWARDENCLI_APPDATA_DIR".to_owned(), self.data_directory.to_string_lossy().into_owned())]);
        let session = Arc::new(Session { executable, env: Mutex::new(base.clone()), folder_id: Mutex::new(String::new()), abort: Abort::child_of(signal) });
        lock(&self.state).session = Some(session.clone());
        let result = (|| -> Result<(), BwError> {
            let output = self.call_plain(&session, &args::status())?;
            let (status, server) = parse_cli_status(&output).ok_or_else(BwError::failed)?;
            if status == "unauthenticated" || server.as_deref() != Some(record.server_url.as_str()) {
                if status != "unauthenticated" {
                    self.call_plain(&session, &args::logout())?;
                }
                self.call_plain(&session, &args::config_server(&record.server_url))?;
                let secrets = BTreeMap::from([("BW_CLIENTID".to_owned(), record.client_id.clone()), ("BW_CLIENTSECRET".to_owned(), record.client_secret.clone())]);
                self.call(&session, &args::login_api_key(), &secrets).map_err(|_| BwError::Message(text::HOST_SIGN_IN_FAILED.to_owned()))?;
            }
            let secrets = BTreeMap::from([("BW_PASSWORD".to_owned(), record.master_password.clone())]);
            let unlock_failed = || BwError::Message(text::HOST_UNLOCK_FAILED.to_owned());
            let key = match self.call(&session, &args::unlock(), &secrets) {
                Err(BwError::KeyIdBackfill) => {
                    self.log("info", "The Bitwarden CLI failed its user key id backfill. Unlocking again.", None);
                    self.call(&session, &args::unlock(), &secrets)
                }
                other => other,
            }
            .map_err(|_| unlock_failed())?;
            let key = js_trim(&key).to_owned();
            if key.is_empty() {
                return Err(unlock_failed());
            }
            self.register_secret(&key, false);
            let mut env = base.clone();
            env.insert("BW_SESSION".to_owned(), key);
            *lock(&session.env) = env;
            self.open_folder(&session)
        })();
        match result {
            Ok(()) => Ok(session),
            Err(error) => {
                let mut state = lock(&self.state);
                if is_session(&state, &session) {
                    self.drop_session(&mut state);
                }
                Err(error)
            }
        }
    }

    /// `#reported(session, read)`: a failed read becomes the status error (and ends a session of the stored record).
    fn reported<T>(&self, session: &Arc<Session>, read: Result<T, BwError>) -> Result<T, BwError> {
        let mut state = lock(&self.state);
        match &read {
            Err(cause) if is_session(&state, session) => {
                let host = lock(&self.store).read_record().is_some();
                state.error = Some(if host { host_error(cause.message()) } else { text::FAILED.to_owned() });
                if host {
                    self.drop_session(&mut state);
                } else {
                    self.emit(&mut state);
                }
            }
            Ok(_) if state.error.is_some() && is_session(&state, session) => {
                state.error = None;
                self.emit(&mut state);
            }
            _ => {}
        }
        read
    }

    /// `loginsFor(origin)`: None when there is no connection.
    pub fn logins_for(&self, origin: &str) -> Result<Option<Vec<bitwarden::Login>>, BwError> {
        let Some(session) = self.ready()? else { return Ok(None) };
        let read = (|| -> Result<Vec<bitwarden::Item>, BwError> {
            self.call_plain(&session, &args::sync())?;
            let folder = lock(&session.folder_id).clone();
            let output = self.call_plain(&session, &args::list_items(&folder))?;
            let parsed: Value = serde_json::from_str(&output).map_err(|_| BwError::failed())?;
            parsed.as_array().ok_or_else(BwError::failed)?.iter().map(|v| decode_item(v).ok_or_else(BwError::failed)).collect()
        })();
        let items = self.reported(&session, read)?;
        let folder = lock(&session.folder_id).clone();
        Ok(Some(
            items
                .into_iter()
                .filter(|item| item_matches(item, &folder, origin))
                .map(|item| bitwarden::Login {
                    id: item.id,
                    title: item.name,
                    username: item.username,
                    has_one_time_password: item.totp.is_some_and(|t| !t.is_empty()),
                })
                .collect(),
        ))
    }

    /// `secretFor(id, origin, kind)`: "password", or the one-time code for any other kind. The value is for the
    /// caller only; never log it.
    pub fn secret_for(&self, id: &str, origin: &str, kind: &str) -> Result<Option<String>, BwError> {
        if !ITEM_ID.is_match(id) {
            return Ok(None);
        }
        let Some(session) = self.ready()? else { return Ok(None) };
        let read = (|| -> Result<Option<String>, BwError> {
            self.call_plain(&session, &args::sync())?;
            let output = self.call_plain(&session, &args::get_item(id))?;
            let parsed: Value = serde_json::from_str(&output).map_err(|_| BwError::failed())?;
            let item = decode_item(&parsed).ok_or_else(BwError::failed)?;
            let folder = lock(&session.folder_id).clone();
            if item.id != id || !item_matches(&item, &folder, origin) {
                return Ok(None);
            }
            if kind == "password" {
                return Ok(item.password);
            }
            if item.totp.is_some_and(|t| !t.is_empty()) {
                return Ok(Some(js_trim(&self.call_plain(&session, &args::get_totp(id))?).to_owned()));
            }
            Ok(None)
        })();
        let value = self.reported(&session, read)?.filter(|v| !v.is_empty());
        if let Some(value) = &value {
            self.register_secret(value, true);
        }
        Ok(value)
    }
}

/// The idle timer of one host: when the deadline passes, the session ends (the timeout of `#touch`).
fn idle_timer(host: &Weak<BwHost>, timer: &(Mutex<Timer>, Condvar)) {
    let (state, wake) = timer;
    loop {
        let mut guard = lock(state);
        loop {
            if guard.stopped {
                return;
            }
            match guard.deadline {
                None => guard = wake.wait(guard).unwrap_or_else(std::sync::PoisonError::into_inner),
                Some(deadline) => {
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    guard = wake.wait_timeout(guard, deadline - now).unwrap_or_else(std::sync::PoisonError::into_inner).0;
                }
            }
        }
        guard.deadline = None;
        drop(guard);
        let Some(host) = host.upgrade() else { return };
        let mut state = lock(&host.state);
        state.attempt += 1;
        if let Some(session) = state.session.take() {
            session.abort.abort();
        }
        host.emit(&mut state);
    }
}

impl Drop for BwHost {
    fn drop(&mut self) {
        let (timer, wake) = &*self.timer;
        lock(timer).stopped = true;
        wake.notify_all();
    }
}

/// `foldersSchema`: an array of `{ id: string | null, name: string }` (other keys do not count).
fn parse_folders(output: &str) -> Option<Vec<(Option<String>, String)>> {
    let parsed: Value = serde_json::from_str(output).ok()?;
    parsed
        .as_array()?
        .iter()
        .map(|folder| {
            let o = folder.as_object()?;
            let id = match o.get("id")? {
                Value::Null => None,
                Value::String(s) => Some(s.clone()),
                _ => return None,
            };
            Some((id, o.get("name")?.as_str()?.to_owned()))
        })
        .collect()
}

/// `cliStatusSchema`: `{ status: string, serverUrl?: string | null }`.
fn parse_cli_status(output: &str) -> Option<(String, Option<String>)> {
    let parsed: Value = serde_json::from_str(output).ok()?;
    let status = parsed.get("status")?.as_str()?.to_owned();
    let server = match parsed.get("serverUrl") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return None,
    };
    Some((status, server))
}

// ---- the app's methods ------------------------------------------------------------------------------------------

/// The `services:bw.host.*` methods. Each takes `host` (`{ storePath, dataDirectory, cliInstall: { directory, target }
/// | null }`) and `storage` (the cipher, see `secret_cipher`), and gives `{ instance, seq, status, value, keyFileMade }`.
/// They send events, so they are not in `dispatch::METHODS`: the core registers them with an event sink (`call`).
pub const METHODS: &[&str] = &[
    "services:bw.host.load",
    "services:bw.host.status",
    "services:bw.host.connect",
    "services:bw.host.connectWithApiKey",
    "services:bw.host.disconnect",
    "services:bw.host.dispose",
    "services:bw.host.loginsFor",
    "services:bw.host.secretFor",
];

/// The events: `services:bw.changed` (`{ seq, status }`), `services:bw.log` (`{ scope, level, message, cause, fields }`)
/// and `services:bw.keyFileMade` (`{ reason }`), each also with `storePath` and `instance`.
pub const EVENT_PREFIX: &str = "services:bw.";

static HOSTS: LazyLock<Mutex<HashMap<PathBuf, Arc<BwHost>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static PARTS: Mutex<Option<HostParts>> = Mutex::new(None);

/// The system parts of hosts made later in this process (tests: a script CLI, a short idle time).
pub fn set_parts(parts: HostParts) {
    *lock(&PARTS) = Some(parts);
}

fn invalid(text: &str) -> ServiceError {
    ServiceError::invalid(text)
}

fn absolute(value: Option<&Value>, name: &str) -> Result<PathBuf, ServiceError> {
    let path = PathBuf::from(value.and_then(Value::as_str).ok_or_else(|| invalid(&format!("Parameter host.{name} must be text.")))?);
    if path.is_absolute() { Ok(path) } else { Err(invalid(&format!("Parameter host.{name} must be an absolute path."))) }
}

/// The `cliInstall` parameter: null, or `{ directory, target }` of a known target.
fn installer_of(value: Option<&Value>) -> Result<Option<Arc<dyn CliInstaller>>, ServiceError> {
    let Some(install) = value.filter(|v| !v.is_null()) else { return Ok(None) };
    let directory = absolute(install.get("directory"), "cliInstall.directory")?;
    let target = install.get("target").and_then(Value::as_str).ok_or_else(|| invalid("Parameter host.cliInstall.target must be text."))?;
    let cli = crate::bw_cli::ManagedCli::for_target(directory, target).ok_or_else(|| invalid("Parameter host.cliInstall.target is not a known target."))?;
    Ok(Some(Arc::new(cli)))
}

/// The host of `params.host.storePath`. A new host loads its file first (after a restart of this process the app
/// does not call `load` again); it is kept only when that load ran. Gives the host and whether it is new.
fn host_for(params: &Value, emit: &Emitter) -> Result<(Arc<BwHost>, bool), ServiceError> {
    let host = params.get("host").ok_or_else(|| invalid("Missing parameter host."))?;
    let store_path = absolute(host.get("storePath"), "storePath")?;
    let data_directory = absolute(host.get("dataDirectory"), "dataDirectory")?;
    let installer = installer_of(host.get("cliInstall"))?;
    let cipher = AppCipher::from_value(params.get("storage"))?;
    let mut hosts = lock(&HOSTS);
    if let Some(found) = hosts.get(&store_path) {
        found.set_cipher(cipher);
        found.set_emitter(emit.clone());
        return Ok((found.clone(), false));
    }
    let mut parts = lock(&PARTS).clone().unwrap_or_else(HostParts::system);
    if parts.installer.is_none() {
        parts.installer = installer;
    }
    let made = BwHost::new(parts, store_path.clone(), data_directory, cipher);
    made.set_emitter(emit.clone());
    made.load()?;
    hosts.insert(store_path, made.clone());
    Ok((made, true))
}

fn bw_failure(error: BwError) -> ServiceError {
    ServiceError::failed(error.text())
}

/// Runs one `services:bw.host.*` method. `emit` gets the host's events with their full names (the sink of the
/// newest call is kept).
pub fn call(method: &str, params: &Value, emit: &Emitter) -> Result<Value, ServiceError> {
    if !METHODS.contains(&method) {
        return Err(ServiceError::new(METHOD_NOT_FOUND, format!("Unknown method {method}.")));
    }
    let forward = emit.clone();
    let named: Emitter = Arc::new(move |event: &str, payload: Value| forward(&format!("{EVENT_PREFIX}{event}"), payload));
    let (host, new) = host_for(params, &named)?;
    let text_of = |value: &Value, name: &str| value.get(name).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| invalid(&format!("Parameter {name} must be text.")));
    let (snapshot, value) = match method {
        "services:bw.host.load" => {
            if !new {
                host.load()?;
            }
            (host.snapshot(), Value::Null)
        }
        "services:bw.host.status" => (host.snapshot(), Value::Null),
        "services:bw.host.connect" => (host.connect(&text_of(params, "key")?).map_err(bw_failure)?, Value::Null),
        "services:bw.host.connectWithApiKey" => {
            let input = params.get("input").ok_or_else(|| invalid("Missing parameter input."))?;
            let (server_url, client_id) = (text_of(input, "serverUrl")?, text_of(input, "clientId")?);
            let (client_secret, master_password) = (text_of(input, "clientSecret")?, text_of(input, "masterPassword")?);
            (host.connect_with_api_key(&server_url, &client_id, &client_secret, &master_password).map_err(bw_failure)?, Value::Null)
        }
        "services:bw.host.disconnect" => (host.disconnect().map_err(bw_failure)?, Value::Null),
        "services:bw.host.dispose" => {
            host.dispose();
            // The app made a new service after this one: it starts from the file again.
            let mut hosts = lock(&HOSTS);
            if hosts.get(&host.store_path).is_some_and(|kept| Arc::ptr_eq(kept, &host)) {
                hosts.remove(&host.store_path);
            }
            (host.snapshot(), Value::Null)
        }
        "services:bw.host.loginsFor" => {
            let logins = host.logins_for(&text_of(params, "origin")?).map_err(bw_failure)?;
            (host.snapshot(), logins.map_or(Value::Null, |l| bitwarden::logins_json(&l)))
        }
        _ => {
            let kind = text_of(params, "kind")?;
            if kind != "password" && kind != "totp" {
                return Err(invalid("Parameter kind must be password or totp."));
            }
            let secret = host.secret_for(&text_of(params, "id")?, &text_of(params, "origin")?, &kind).map_err(bw_failure)?;
            (host.snapshot(), secret.map_or(Value::Null, Value::String))
        }
    };
    let key_file = lock(&host.cipher).key_file_made();
    Ok(json!({ "instance": host.instance, "seq": snapshot.seq, "status": snapshot.status, "value": value, "keyFileMade": key_file }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const SESSION: &str = "session-key";
    const FOLDER: &str = "f0000000-0000-0000-0000-000000000001";
    const ITEM: &str = "a0000000-0000-0000-0000-000000000001";

    /// A scripted CLI: answers by the first arguments, records each call, can wait for a stop.
    #[derive(Default)]
    struct Script {
        calls: Mutex<Vec<String>>,
        answers: Mutex<HashMap<String, Vec<Result<String, RunError>>>>,
        /// The commands that wait until they are stopped.
        hang: Mutex<Vec<String>>,
        running: AtomicUsize,
    }

    impl Script {
        /// Adds an answer: answers are given in order, and the last one again and again.
        fn answer(&self, command: &str, result: Result<&str, RunError>) {
            lock(&self.answers).entry(command.to_owned()).or_default().push(result.map(str::to_owned));
        }
        /// Replaces the answers of `command`.
        fn set(&self, command: &str, results: &[Result<&str, RunError>]) {
            lock(&self.answers).insert(command.to_owned(), results.iter().map(|r| r.clone().map(str::to_owned)).collect());
        }
        fn calls(&self) -> Vec<String> {
            lock(&self.calls).clone()
        }
    }

    impl CliRunner for Script {
        fn run(&self, executable: &str, args: &[String], extra: &BTreeMap<String, String>, abort: &Abort, _warn: crate::bw_cli::Warn<'_>) -> Result<String, RunError> {
            let command = args.iter().take(2).filter(|a| !a.starts_with('-')).cloned().collect::<Vec<_>>().join(" ");
            let secrets: Vec<String> = extra.iter().filter(|(k, _)| k.starts_with("BW_")).map(|(k, v)| format!("{k}={v}")).collect();
            lock(&self.calls).push(format!("{executable} {} [{}]", args.join(" "), secrets.join(",")));
            if lock(&self.hang).contains(&command) {
                self.running.fetch_add(1, Ordering::SeqCst);
                while !abort.aborted() {
                    std::thread::sleep(Duration::from_millis(2));
                }
                self.running.fetch_sub(1, Ordering::SeqCst);
                return Err(RunError::Failed);
            }
            let mut answers = lock(&self.answers);
            match answers.get_mut(&command) {
                Some(list) if list.len() > 1 => list.remove(0),
                Some(list) if !list.is_empty() => list[0].clone(),
                _ => Err(RunError::Failed),
            }
        }
    }

    struct Found(Option<&'static str>);
    impl CliFinder for Found {
        fn find(&self, _search_login_shell: bool) -> Result<BwCli, ServiceError> {
            self.0.map(|e| BwCli { executable: e.to_owned(), launch_path: None }).ok_or_else(|| ServiceError::failed(text::CLI_MISSING))
        }
    }

    struct Install(Result<&'static str, &'static str>);
    impl CliInstaller for Install {
        fn install(&self, _abort: &Abort) -> Result<String, ServiceError> {
            self.0.map(str::to_owned).map_err(ServiceError::failed)
        }
    }

    struct Fixture {
        host: Arc<BwHost>,
        script: Arc<Script>,
        events: Arc<Mutex<Vec<(String, Value)>>>,
        _folder: tempfile::TempDir,
        data: PathBuf,
        store: PathBuf,
    }

    /// Electron has no key here, so the app's own key file seals the record: no key store is read.
    fn storage(folder: &std::path::Path) -> Value {
        json!({
            "platform": "darwin", "appName": "CodeBot Bw Host Test", "userData": folder, "keyPath": folder.join("secret-storage.key"),
            "ready": true, "available": false, "linuxBackend": null, "unavailableMessage": "No secure storage.",
        })
    }

    fn cipher(folder: &std::path::Path) -> AppCipher {
        AppCipher::from_value(Some(&storage(folder))).unwrap()
    }

    fn fixture(found: Option<&'static str>, installer: Option<Arc<dyn CliInstaller>>, idle: Duration) -> Fixture {
        let folder = tempfile::tempdir().unwrap();
        let script = Arc::new(Script::default());
        let parts = HostParts { runner: script.clone(), finder: Arc::new(Found(found)), installer, idle, now_ms: Arc::new(|| 1_700_000_000_000.0) };
        let (store, data) = (folder.path().join("bitwarden-connector.json"), folder.path().join("bitwarden-host"));
        let host = BwHost::new(parts, store.clone(), data.clone(), cipher(folder.path()));
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        host.set_emitter(Arc::new(move |name: &str, payload: Value| lock(&sink).push((name.to_owned(), payload))));
        Fixture { host, script, events, _folder: folder, data, store }
    }

    fn statuses(f: &Fixture) -> Vec<(bool, bool, Option<String>)> {
        lock(&f.events)
            .iter()
            .filter(|(name, _)| name == "changed")
            .map(|(_, p)| (p["status"]["connected"].as_bool().unwrap(), p["status"]["connecting"].as_bool().unwrap(), p["status"]["error"].as_str().map(str::to_owned)))
            .collect()
    }

    fn vault(script: &Script) {
        script.answer("sync", Ok(""));
        script.answer("list folders", Ok(&format!(r#"[{{"id":null,"name":"No Folder"}},{{"id":"{FOLDER}","name":"Shared with CodeBot","extra":1}}]"#)));
        let item = format!(
            r#"{{"id":"{ITEM}","name":"Example","type":1,"folderId":"{FOLDER}","login":{{"username":"ada","password":"pw-1","totp":"otpauth://x","uris":[{{"uri":"https://example.com/login","match":null}}]}}}}"#
        );
        script.answer("list items", Ok(&format!("[{item}]")));
        script.answer("get item", Ok(&item));
        script.answer("get totp", Ok(" 123456\n"));
    }

    /// A secret sink that keeps what the host registers (`registerSecretValue` calls).
    fn recorded_secrets(host: &BwHost) -> Arc<Mutex<Vec<(String, bool)>>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        host.set_secret_sink(Arc::new(move |value: &str, allow_short: bool| lock(&sink).push((value.to_owned(), allow_short))));
        seen
    }

    fn wait_until(what: &str, done: impl Fn() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_session_key_reads_logins_and_secrets() {
        let f = fixture(Some("/bin/bw"), None, IDLE);
        vault(&f.script);
        let secrets = recorded_secrets(&f.host);
        let connected = f.host.connect(SESSION).unwrap();
        assert!(connected.status.connected);
        assert_eq!(connected.seq, 3, "disconnect emits twice, the folder once");
        let logins = f.host.logins_for("https://example.com").unwrap().unwrap();
        assert_eq!(bitwarden::logins_json(&logins), json!([{ "id": ITEM, "title": "Example", "username": "ada", "hasOneTimePassword": true }]));
        assert_eq!(f.host.logins_for("https://other.example").unwrap().unwrap().len(), 0);
        assert_eq!(f.host.secret_for(ITEM, "https://example.com", "password").unwrap().as_deref(), Some("pw-1"));
        assert_eq!(f.host.secret_for(ITEM, "https://example.com", "totp").unwrap().as_deref(), Some("123456"));
        assert_eq!(f.host.secret_for("not-an-id", "https://example.com", "password").unwrap(), None);
        assert_eq!(f.host.secret_for(ITEM, "https://other.example", "password").unwrap(), None);
        // `connect` registers the key, `secretFor` each value it gives (short allowed), as the TypeScript service.
        assert_eq!(*lock(&secrets), [(SESSION.to_owned(), false), ("pw-1".to_owned(), true), ("123456".to_owned(), true)]);
        let calls = f.script.calls();
        assert_eq!(calls[0], format!("/bin/bw sync [BW_SESSION={SESSION}]"));
        assert_eq!(calls[2], format!("/bin/bw sync [BW_SESSION={SESSION}]"));
        assert_eq!(calls[3], format!("/bin/bw list items --folderid {FOLDER} [BW_SESSION={SESSION}]"));
        // A failed read of a session key keeps the session and reports the general failure.
        f.script.set("list items", &[Err(RunError::Failed)]);
        assert_eq!(f.host.logins_for("https://example.com").unwrap_err(), BwError::failed());
        assert_eq!(f.host.snapshot().status.error.as_deref(), Some(text::FAILED));
        assert!(f.host.snapshot().status.connected);
        let disconnected = f.host.disconnect().unwrap();
        assert!(!disconnected.status.connected && disconnected.status.error.is_none());
        assert_eq!(f.host.logins_for("https://example.com").unwrap(), None, "nothing to use");
    }

    #[test]
    fn connect_failures_keep_their_texts() {
        let missing = fixture(None, None, IDLE);
        assert_eq!(missing.host.connect(SESSION).unwrap_err().text(), text::CLI_MISSING);
        let f = fixture(Some("/bin/bw"), None, IDLE);
        f.script.answer("sync", Ok(""));
        f.script.answer("list folders", Ok(r#"[{"id":"a","name":"Shared with CodeBot"},{"id":"b","name":"Shared with CodeBot"}]"#));
        assert_eq!(f.host.connect(SESSION).unwrap_err().text(), text::FOLDER_MISSING);
        assert!(!f.host.snapshot().status.connected);
        *lock(&f.script.answers) = HashMap::new();
        f.script.answer("sync", Ok(""));
        f.script.answer("list folders", Ok(r#"[{"name":"Shared with CodeBot"}]"#));
        assert_eq!(f.host.connect(SESSION).unwrap_err().text(), text::FAILED, "a folder without an id key is not a folder list");
    }

    fn unlock_script(script: &Script, status: &str) {
        script.answer("status", Ok(status));
        script.answer("logout", Ok(""));
        script.answer("config server", Ok(""));
        script.answer("login", Ok(""));
        script.answer("unlock", Ok("host-session\n"));
        vault(script);
    }

    #[test]
    fn an_api_key_connects_in_the_background_and_is_kept() {
        let f = fixture(Some("/bin/bw"), None, IDLE);
        unlock_script(&f.script, r#"{"status":"unauthenticated"}"#);
        let secrets = recorded_secrets(&f.host);
        let bad = f.host.connect_with_api_key("http://vault.example.com", "id", "secret", "pw").unwrap();
        assert_eq!(bad.status.error.as_deref(), Some(text::HOST_INPUT));
        let started = f.host.connect_with_api_key(" https://vault.example.com/x/ ", " id ", " secret ", "pw").unwrap();
        assert!(started.status.connecting && !started.status.connected);
        assert_eq!(started.status.server_url.as_deref(), Some("https://vault.example.com/x"));
        wait_until("the connect ends", || !f.host.snapshot().status.connecting);
        let status = f.host.snapshot().status;
        assert!(status.connected, "{status:?}");
        assert_eq!(status.error, None);
        // `registerRecord` (trimmed, before the input check) on each connect, then the unlocked session key.
        let record = [("id".to_owned(), false), ("secret".to_owned(), false), ("pw".to_owned(), true)];
        let mut expected = [record.clone(), record.clone()].concat();
        expected.push(("host-session".to_owned(), false));
        assert_eq!(*lock(&secrets), expected);
        let data = f.data.to_string_lossy().into_owned();
        let calls = f.script.calls();
        assert_eq!(
            calls[..5],
            [
                "/bin/bw status []".to_owned(),
                "/bin/bw config server https://vault.example.com/x []".to_owned(),
                "/bin/bw login --apikey [BW_CLIENTID=id,BW_CLIENTSECRET=secret]".to_owned(),
                "/bin/bw unlock --passwordenv BW_PASSWORD --raw [BW_PASSWORD=pw]".to_owned(),
                "/bin/bw sync [BW_SESSION=host-session]".to_owned(),
            ]
        );
        let keys: Vec<Value> = lock(&f.events).iter().filter(|(n, _)| n == "keyFileMade").map(|(_, p)| p["reason"].clone()).collect();
        assert_eq!(keys, vec![json!("unavailable")], "Rust made the key file in the background");
        assert!(data.ends_with("bitwarden-host"));
        // The record file reads back with the same cipher, in a new host (a restart).
        let again = BwHost::new(f.host.parts.clone(), f.store.clone(), f.data.clone(), lock(&f.host.cipher).clone());
        let loaded = recorded_secrets(&again);
        again.load().unwrap();
        assert_eq!(*lock(&loaded), record, "`load` registers the saved record");
        let record = lock(&again.store).read_record().cloned().unwrap();
        assert_eq!((record.client_id.as_str(), record.client_secret.as_str(), record.connected_at), ("id", "secret", 1_700_000_000_000.0));
        assert!(again.snapshot().status.connected, "a stored record counts as connected");
        assert_eq!(statuses(&f).last(), Some(&(true, false, None)));
    }

    #[test]
    fn a_failed_api_key_connect_reports_the_step_and_removes_the_cli_data() {
        let f = fixture(Some("/bin/bw"), None, IDLE);
        f.script.answer("status", Ok(r#"{"status":"locked","serverUrl":"https://vault.example.com"}"#));
        f.script.answer("unlock", Err(RunError::KeyIdBackfill));
        f.script.answer("unlock", Err(RunError::Failed));
        std::fs::create_dir_all(&f.data).unwrap();
        f.host.connect_with_api_key("https://vault.example.com", "id", "secret", "wrong").unwrap();
        wait_until("the connect ends", || !f.host.snapshot().status.connecting);
        let status = f.host.snapshot().status;
        assert_eq!(status.error.as_deref(), Some(text::HOST_UNLOCK_FAILED));
        assert!(!status.connected);
        assert!(!f.data.exists());
        assert!(!f.store.exists());
        let calls = f.script.calls();
        assert_eq!(calls.iter().filter(|c| c.contains(" unlock ")).count(), 2, "one more unlock after the backfill failure");
        let logs: Vec<Value> = lock(&f.events).iter().filter(|(n, _)| n == "log").map(|(_, p)| p.clone()).collect();
        assert_eq!(logs[0]["level"], "info");
        assert_eq!(logs[1]["message"], "Unable to connect Bitwarden with an API key");
        assert_eq!(logs[1]["cause"], text::HOST_UNLOCK_FAILED);
        // A missing CLI without an installer, and an installer that fails.
        let f = fixture(None, Some(Arc::new(Install(Err(text::CLI_INSTALL_FAILED)))), IDLE);
        f.host.connect_with_api_key("https://vault.example.com", "id", "secret", "pw").unwrap();
        wait_until("the connect ends", || !f.host.snapshot().status.connecting);
        assert_eq!(f.host.snapshot().status.error.as_deref(), Some(text::CLI_INSTALL_FAILED));
        let f = fixture(None, Some(Arc::new(Install(Ok("/managed/bw")))), IDLE);
        unlock_script(&f.script, r#"{"status":"unauthenticated","serverUrl":null}"#);
        f.host.connect_with_api_key("https://vault.example.com", "id", "secret", "pw").unwrap();
        wait_until("the connect ends", || !f.host.snapshot().status.connecting);
        assert!(f.host.snapshot().status.connected);
        assert!(f.script.calls()[0].starts_with("/managed/bw status"));
    }

    #[test]
    fn disconnect_stops_a_running_call_and_a_connect() {
        let f = fixture(Some("/bin/bw"), None, IDLE);
        unlock_script(&f.script, r#"{"status":"unauthenticated"}"#);
        lock(&f.script.hang).push("login".to_owned());
        f.host.connect_with_api_key("https://vault.example.com", "id", "secret", "pw").unwrap();
        wait_until("the login runs", || f.script.running.load(Ordering::SeqCst) == 1);
        let status = f.host.disconnect().unwrap().status;
        assert_eq!(f.script.running.load(Ordering::SeqCst), 0, "disconnect waits for the run");
        assert!(!status.connecting && !status.connected && status.error.is_none());
        f.host.dispose();
        assert!(!f.store.exists(), "the stopped connect keeps nothing");
        assert_eq!(f.host.snapshot().status.error, None, "a stopped connect does not report");
    }

    #[test]
    fn the_stored_record_unlocks_once_and_the_idle_timer_ends_the_session() {
        let f = fixture(Some("/bin/bw"), None, Duration::from_millis(1000));
        unlock_script(&f.script, r#"{"status":"unauthenticated"}"#);
        f.host.connect_with_api_key("https://vault.example.com", "id", "secret", "pw").unwrap();
        wait_until("the connect ends", || !f.host.snapshot().status.connecting);
        let host = BwHost::new(f.host.parts.clone(), f.store.clone(), f.data.clone(), lock(&f.host.cipher).clone());
        host.load().unwrap();
        f.script.set("status", &[Ok(r#"{"status":"locked","serverUrl":"https://vault.example.com"}"#)]);
        let first = f.script.calls().len();
        let (a, b) = std::thread::scope(|s| {
            let a = s.spawn(|| host.logins_for("https://example.com"));
            let b = s.spawn(|| host.logins_for("https://example.com"));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_eq!((a.unwrap().unwrap().len(), b.unwrap().unwrap().len()), (1, 1));
        let unlocks = f.script.calls()[first..].iter().filter(|c| c.contains(" unlock ")).count();
        assert_eq!(unlocks, 1, "the second read waits for the first unlock");
        assert!(f.script.calls()[first..].iter().all(|c| !c.contains(" login ")), "same server: no new sign-in");
        assert!(ready_session(&lock(&host.state)).is_some());
        wait_until("the idle timer", || ready_session(&lock(&host.state)).is_none());
        assert!(host.snapshot().status.connected, "the stored record still counts");
    }

    #[test]
    fn a_failed_read_of_the_stored_record_ends_its_session() {
        let f = fixture(Some("/bin/bw"), None, IDLE);
        unlock_script(&f.script, r#"{"status":"unauthenticated"}"#);
        f.host.connect_with_api_key("https://vault.example.com", "id", "secret", "pw").unwrap();
        wait_until("the connect ends", || !f.host.snapshot().status.connecting);
        f.script.set("list items", &[Err(RunError::Failed)]);
        assert!(f.host.logins_for("https://example.com").is_err());
        let status = f.host.snapshot().status;
        assert_eq!(status.error.as_deref(), Some(text::HOST_FAILED));
        assert!(ready_session(&lock(&f.host.state)).is_none());
        assert!(status.connected, "the record is kept");
    }

    #[test]
    fn methods_check_their_parameters() {
        let folder = tempfile::tempdir().unwrap();
        let emit: Emitter = Arc::new(|_: &str, _: Value| {});
        let storage = storage(folder.path());
        let host = json!({ "storePath": folder.path().join("bw.json"), "dataDirectory": folder.path().join("data"), "cliInstall": null });
        let code = |method: &str, params: Value| call(method, &params, &emit).unwrap_err().code;
        assert_eq!(code("services:bw.host.nope", json!({})), METHOD_NOT_FOUND);
        assert_eq!(code("services:bw.host.status", json!({ "storage": storage })), crate::INVALID_PARAMS);
        assert_eq!(code("services:bw.host.status", json!({ "host": { "storePath": "rel", "dataDirectory": "/d" }, "storage": storage })), crate::INVALID_PARAMS);
        let bad_target = json!({ "storePath": "/a/bw.json", "dataDirectory": "/d", "cliInstall": { "directory": "/c", "target": "plan9-x" } });
        assert_eq!(code("services:bw.host.status", json!({ "host": bad_target, "storage": storage })), crate::INVALID_PARAMS);
        let mut reply = call("services:bw.host.load", &json!({ "host": host, "storage": storage }), &emit).unwrap();
        let instance = reply.as_object_mut().unwrap().remove("instance").unwrap();
        assert!(instance.as_str().is_some_and(|i| i.starts_with(&format!("{}-", std::process::id()))));
        assert_eq!(reply, json!({ "seq": 0, "status": { "connected": false, "connecting": false, "serverUrl": null, "error": null }, "value": null, "keyFileMade": null }));
        assert_eq!(code("services:bw.host.secretFor", json!({ "host": host, "storage": storage, "id": ITEM, "origin": "https://x", "kind": "pin" })), crate::INVALID_PARAMS);
        let none = call("services:bw.host.loginsFor", &json!({ "host": host, "storage": storage, "origin": "https://x" }), &emit).unwrap();
        assert_eq!(none["value"], Value::Null);
        call("services:bw.host.dispose", &json!({ "host": host, "storage": storage }), &emit).unwrap();
        assert!(!lock(&HOSTS).contains_key(&folder.path().join("bw.json")));
        // A host made after the dispose has a new name: the app knows that its numbers start again.
        let again = call("services:bw.host.status", &json!({ "host": host, "storage": storage }), &emit).unwrap();
        assert_ne!(again["instance"], instance);
        assert_eq!(again["seq"], 0);
        call("services:bw.host.dispose", &json!({ "host": host, "storage": storage }), &emit).unwrap();
    }
}
