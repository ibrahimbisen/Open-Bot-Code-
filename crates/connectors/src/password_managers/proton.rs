use super::pipe::{Answer, OnRead, open_extra_password_pipe};
use crate::effects::Pending;
use crate::error::ConnError;
use crate::record_store::RecordStore;
use crate::text::text;
use codebot_catalog::password::{
    ProtonErrorCode, allowed_sign_in_page, proton_cli_failure, proton_created_access_key, proton_item_active, proton_login_details,
    proton_login_password, proton_pass_access_key, proton_vault_names, proton_vault_share_ids,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
use std::time::Duration;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

pub const SHARED_VAULT: &str = "Shared with CodeBot";
pub const SIGN_IN_HOSTS: &[&str] = &["account.proton.me"];
const TOKEN_VARIABLE: &str = "PROTON_PASS_PERSONAL_ACCESS_TOKEN";
const READ_REASON: &str = "CodeBot fills this login in its browser.";
const AGENT_EXPIRATION: &str = "1y";
const AGENT_LIFETIME_MS: f64 = 365.0 * 24.0 * 60.0 * 60.0 * 1000.0;
const COMMAND: Duration = Duration::from_secs(60);
const SIGN_OUT: Duration = Duration::from_secs(10);
const SIGN_IN: Duration = Duration::from_secs(11 * 60);
const INDEX_MS: f64 = 10.0 * 60_000.0;
const MISSED_ORIGIN_INDEX_MS: f64 = 30_000.0;
const MAX_LOGINS: usize = 500;

static PROTON_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_=-]{1,256}$").expect("id regex"));
static SIGN_IN_LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"https://[^\s"'<>]+"#).expect("link regex"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessMethod {
    Browser,
    Key,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtonRecord {
    pub token: String,
    #[serde(deserialize_with = "crate::serde_js::nullable")]
    pub agent_name: Option<String>,
    pub method: AccessMethod,
    #[serde(deserialize_with = "crate::serde_js::nullable", serialize_with = "js_optional_number")]
    pub expires_at: Option<f64>,
    pub encryption_key: String,
    pub vault_names: Vec<String>,
    #[serde(serialize_with = "crate::serde_js::js_number")]
    pub connected_at: f64,
}

fn js_optional_number<S: serde::Serializer>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(number) => crate::serde_js::js_number(number, serializer),
        None => serializer.serialize_none(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CliResult {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

pub struct CliRun {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cancel: CancellationToken,
    pub timeout: Duration,
    pub output: Option<tokio::sync::mpsc::UnboundedSender<String>>,
}

pub trait ProtonRunner: Send + Sync {
    fn run(&self, run: CliRun) -> Pending<Result<CliResult, ConnError>>;
}

pub struct SystemRunner;

impl ProtonRunner for SystemRunner {
    fn run(&self, run: CliRun) -> Pending<Result<CliResult, ConnError>> {
        Box::pin(async move {
            let (forward, mut chunks) = tokio::sync::mpsc::unbounded_channel::<(codebot_catalog::password::StreamKind, String)>();
            let relay = run.output.clone().map(|output| {
                tokio::spawn(async move {
                    while let Some((_, chunk)) = chunks.recv().await {
                        let _ = output.send(chunk);
                    }
                })
            });
            let parent = codebot_catalog::password::process_env();
            let result = codebot_catalog::password::run_proton_pass_cli_streaming(
                &run.executable,
                &run.args,
                &parent,
                &run.env,
                run.timeout,
                &run.cancel,
                relay.as_ref().map(|_| forward),
            )
            .await;
            if let Some(relay) = relay {
                let _ = relay.await;
            }
            match result {
                Ok(output) => Ok(CliResult { code: output.code, stdout: output.stdout, stderr: output.stderr }),
                Err(_) => Err(ConnError::text("error.connector.protonPassFailed")),
            }
        })
    }
}

pub type Installer = Arc<dyn Fn(CancellationToken) -> Pending<Result<PathBuf, ConnError>> + Send + Sync>;

pub fn system_installer(directory: PathBuf, target: &str) -> Option<Installer> {
    let release = Arc::new(crate::installer::proton_release(target)?);
    Some(Arc::new(move |cancel: CancellationToken| {
        let (directory, release) = (directory.clone(), Arc::clone(&release));
        Box::pin(async move {
            let stop = cancel.clone();
            let install = tokio::task::spawn_blocking(move || crate::installer::install_proton_pass_cli(&directory, &release, &cancel));
            tokio::select! {
                installed = install => installed.map_err(|error| ConnError::new(error.to_string()))?,
                () = stop.cancelled() => Err(crate::installer::aborted()),
            }
        })
    }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    pub code: Option<&'static str>,
}

impl Failure {
    fn new(message: String, code: Option<&'static str>) -> Self {
        Self { message, code }
    }

    fn text(key: &str) -> Self {
        Self::new(text(key), None)
    }

    fn of(error: ConnError) -> Self {
        let message = if crate::text::is_fixed_error_text(&error.message) { error.message } else { text("error.connector.protonPassFailed") };
        Self::new(message, None)
    }

    pub fn error(&self) -> ConnError {
        ConnError::new(self.message.clone())
    }
}

fn code_name(code: ProtonErrorCode) -> &'static str {
    match code {
        ProtonErrorCode::Plan => "plan",
        ProtonErrorCode::Expired => "expired",
        ProtonErrorCode::ExtraPassword => "extra-password",
    }
}

pub fn cli_failure(result: &CliResult) -> Failure {
    let found = proton_cli_failure(&result.stdout, &result.stderr);
    match found.code {
        Some(ProtonErrorCode::Plan) => Failure::new(text("error.connector.protonPassPlanMissing"), Some("plan")),
        Some(ProtonErrorCode::Expired) => Failure::new(text("error.connector.protonPassExpired"), Some("expired")),
        Some(code @ ProtonErrorCode::ExtraPassword) => Failure::new(text("error.connector.protonPassExtraPassword"), Some(code_name(code))),
        None => Failure::text("error.connector.protonPassFailed"),
    }
}

fn shared_vault_first(names: &[String]) -> Vec<String> {
    let mut sorted = names.to_vec();
    sorted.sort_by_key(|name| name != SHARED_VAULT);
    sorted
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedLogin {
    pub share_id: String,
    pub item_id: String,
    pub modified: String,
    pub title: String,
    pub username: Option<String>,
    pub urls: Vec<String>,
    pub has_totp: bool,
}

struct Index {
    read_at: f64,
    logins: Vec<(String, IndexedLogin)>,
}

struct AttemptState {
    step: &'static str,
    sign_in_url: Option<String>,
    answer: Option<Answer>,
    reads: u32,
}

struct Attempt {
    abort: CancellationToken,
    state: Mutex<AttemptState>,
}

struct State {
    attempt: Option<Arc<Attempt>>,
    connection: CancellationToken,
    executable: Option<PathBuf>,
    signed_in: bool,
    index: Option<Arc<Index>>,
    missed_origin_read_at: f64,
    error: Option<String>,
    error_code: Option<&'static str>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct ProtonOptions {
    pub store: RecordStore<ProtonRecord>,
    pub data_directory: PathBuf,
    pub host_name: String,
    pub installer: Option<Installer>,
    pub runner: Arc<dyn ProtonRunner>,
    pub now: Arc<dyn Fn() -> f64 + Send + Sync>,
}

pub type Emitter = Arc<dyn Fn(Value) + Send + Sync>;

pub struct ProtonPass {
    store: RecordStore<ProtonRecord>,
    data_directory: PathBuf,
    host_name: String,
    installer: Option<Installer>,
    runner: Arc<dyn ProtonRunner>,
    now: Arc<dyn Fn() -> f64 + Send + Sync>,
    state: Mutex<State>,
    session: tokio::sync::Mutex<()>,
    indexing: tokio::sync::Mutex<()>,
    running: Mutex<usize>,
    idle: Notify,
    scope: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    emitter: Mutex<Option<Emitter>>,
    me: Weak<ProtonPass>,
}

pub fn disconnected_status(manager: &str, methods: &[&str]) -> Map<String, Value> {
    let mut status = Map::new();
    status.insert("manager".into(), json!(manager));
    status.insert("state".into(), json!("disconnected"));
    status.insert("step".into(), Value::Null);
    status.insert("methods".into(), json!(methods));
    status.insert("signInUrl".into(), Value::Null);
    status.insert("vaultNames".into(), json!([]));
    status.insert("loginCount".into(), Value::Null);
    status.insert("expiresAt".into(), Value::Null);
    status.insert("error".into(), Value::Null);
    status.insert("errorCode".into(), Value::Null);
    status
}

/// `registerRecord(record)` of proton-pass-driver.ts: the access token and the session key go to the redaction.
fn register_record(record: &ProtonRecord) {
    crate::redact::register_secret(&record.token);
    crate::redact::register_secret(&record.encryption_key);
}

fn session_env(directory: &Path, record: &ProtonRecord, with_token: bool) -> BTreeMap<String, String> {
    let mut env = BTreeMap::from([
        ("PROTON_PASS_SESSION_DIR".to_owned(), directory.join("session").to_string_lossy().into_owned()),
        ("PROTON_PASS_KEY_PROVIDER".to_owned(), "env".to_owned()),
        ("PROTON_PASS_ENCRYPTION_KEY".to_owned(), record.encryption_key.clone()),
        ("PROTON_PASS_AGENT_REASON".to_owned(), READ_REASON.to_owned()),
    ]);
    if with_token {
        env.insert(TOKEN_VARIABLE.to_owned(), record.token.clone());
    }
    env
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|arg| (*arg).to_owned()).collect()
}

fn js_prefix(text: &str, units: usize) -> String {
    let mut count = 0;
    for (index, c) in text.char_indices() {
        let next = count + c.len_utf16();
        if next > units {
            let mut kept = text[..index].to_owned();
            if count < units {
                kept.push('\u{FFFD}');
            }
            return kept;
        }
        count = next;
    }
    text.to_owned()
}

fn decode_item_list(output: &str) -> Option<Vec<Map<String, Value>>> {
    let value: Value = serde_json::from_str(output).ok()?;
    let items = value.as_object()?.get("items")?.as_array()?;
    items
        .iter()
        .map(|item| {
            let item = item.as_object()?;
            item.get("id")?.as_str()?;
            item.get("share_id")?.as_str()?;
            if let Some(title) = item.get("title") {
                title.as_str()?;
            }
            Some(item.clone())
        })
        .collect()
}

impl ProtonPass {
    pub fn new(options: ProtonOptions) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            store: options.store,
            data_directory: options.data_directory,
            host_name: options.host_name,
            installer: options.installer,
            runner: options.runner,
            now: options.now,
            state: Mutex::new(State {
                attempt: None,
                connection: CancellationToken::new(),
                executable: None,
                signed_in: false,
                index: None,
                missed_origin_read_at: f64::NEG_INFINITY,
                error: None,
                error_code: None,
            }),
            session: tokio::sync::Mutex::new(()),
            indexing: tokio::sync::Mutex::new(()),
            running: Mutex::new(0),
            idle: Notify::new(),
            scope: Mutex::new(Vec::new()),
            emitter: Mutex::new(None),
            me: me.clone(),
        })
    }

    pub fn set_emitter(&self, emitter: Emitter) {
        *lock(&self.emitter) = Some(emitter);
    }

    fn me(&self) -> Arc<Self> {
        self.me.upgrade().expect("the driver lives while it runs")
    }

    fn now(&self) -> f64 {
        (self.now)()
    }

    fn emit(&self) {
        let status = self.status();
        let emitter = lock(&self.emitter).clone();
        if let Some(emit) = emitter {
            emit(status);
        }
    }

    fn set_error(&self, failure: &Failure) {
        {
            let mut state = lock(&self.state);
            state.error = Some(failure.message.clone());
            state.error_code = failure.code;
        }
        self.emit();
    }

    pub fn connected(&self) -> bool {
        let state = lock(&self.state);
        Self::connected_in(&state, self.store.read().is_some())
    }

    fn connected_in(state: &State, stored: bool) -> bool {
        state.attempt.is_none() && stored && state.error_code != Some("expired") && state.error_code != Some("plan")
    }

    pub fn status(&self) -> Value {
        let mut base = disconnected_status("protonpass", &["browser", "key"]);
        let record = self.store.read();
        let state = lock(&self.state);
        if let Some(attempt) = &state.attempt {
            let attempt = lock(&attempt.state);
            base.insert("error".into(), json!(state.error));
            base.insert("errorCode".into(), json!(state.error_code));
            base.insert("state".into(), json!("signing-in"));
            base.insert("step".into(), json!(attempt.step));
            base.insert("signInUrl".into(), if attempt.step == "browser" { json!(attempt.sign_in_url) } else { Value::Null });
            return Value::Object(base);
        }
        if let Some(record) = record.as_ref().filter(|_| Self::connected_in(&state, true)) {
            base.insert("state".into(), json!("connected"));
            base.insert("vaultNames".into(), json!(shared_vault_first(&record.vault_names)));
            base.insert("loginCount".into(), state.index.as_ref().map_or(Value::Null, |index| json!(index.logins.len())));
            base.insert("expiresAt".into(), record.expires_at.map_or(Value::Null, codebot_services::js::number_value));
            return Value::Object(base);
        }
        if state.error.is_some() {
            base.insert("error".into(), json!(state.error));
            base.insert("errorCode".into(), json!(state.error_code));
            base.insert("state".into(), json!("failed"));
        }
        Value::Object(base)
    }

    pub fn sign_in_url(&self) -> Option<String> {
        self.status().get("signInUrl").and_then(Value::as_str).map(str::to_owned)
    }

    pub async fn load(&self) {
        let me = self.me();
        if let Some(error) = tokio::task::spawn_blocking(move || me.store.load()).await.unwrap_or(None) {
            tracing::warn!(target: "proton-pass", cause = %error.message, "The Proton Pass connection file could not be read.");
        }
        let Some(record) = self.store.read() else {
            return;
        };
        register_record(&record);
        if record.expires_at.is_some_and(|at| at <= self.now()) {
            self.set_error(&Failure::new(text("error.connector.protonPassExpired"), Some("expired")));
            return;
        }
        self.refresh_in_background();
    }

    pub async fn connect_extra_password(&self, password: String) -> Result<Value, ConnError> {
        crate::redact::register_short_secret(&password);
        let answer = {
            let state = lock(&self.state);
            let attempt = state.attempt.clone();
            let answer = attempt.as_ref().and_then(|attempt| lock(&attempt.state).answer.clone());
            match (attempt, answer) {
                (Some(attempt), Some(answer)) => {
                    let mut current = lock(&attempt.state);
                    current.answer = None;
                    current.step = "setup";
                    answer
                }
                _ => return Err(ConnError::text("error.connector.protonPassExtraPasswordNotAsked")),
            }
        };
        self.emit();
        answer(password).await?;
        Ok(self.status())
    }

    pub async fn connect_key(&self, key: &str) -> Result<Value, ConnError> {
        crate::redact::register_secret(key);
        let Some(key) = proton_pass_access_key(key) else {
            self.stop();
            self.set_error(&Failure::text("error.connector.protonPassKeyInvalid"));
            return Ok(self.status());
        };
        crate::redact::register_secret(&key);
        let me = self.me();
        self.start("setup", move |attempt| {
            Box::pin(async move { me.store_access(&attempt, key, None, AccessMethod::Key, None).await })
        });
        Ok(self.status())
    }

    pub async fn connect_browser(&self) -> Result<Value, ConnError> {
        let me = self.me();
        self.start("browser", move |attempt| Box::pin(async move { me.sign_in(&attempt).await }));
        Ok(self.status())
    }

    pub async fn cancel(&self) -> Value {
        let cancelled = {
            let mut state = lock(&self.state);
            match state.attempt.take() {
                Some(attempt) => {
                    attempt.abort.cancel();
                    state.error = None;
                    state.error_code = None;
                    true
                }
                None => false,
            }
        };
        if cancelled {
            self.emit();
        }
        self.status()
    }

    pub async fn disconnect(&self) -> Result<Value, ConnError> {
        self.stop();
        let me = self.me();
        tokio::task::spawn_blocking(move || me.store.clear()).await.map_err(|error| ConnError::new(error.to_string()))??;
        self.wait_running().await;
        let directory = self.data_directory.clone();
        tokio::task::spawn_blocking(move || crate::files::remove_forced(&directory)).await.map_err(|error| ConnError::new(error.to_string()))??;
        {
            let mut state = lock(&self.state);
            state.error = None;
            state.error_code = None;
        }
        self.emit();
        Ok(self.status())
    }

    pub async fn dispose(&self) {
        {
            let mut state = lock(&self.state);
            if let Some(attempt) = state.attempt.take() {
                attempt.abort.cancel();
            }
            state.connection.cancel();
        }
        loop {
            let tasks: Vec<_> = lock(&self.scope).drain(..).collect();
            if tasks.is_empty() {
                break;
            }
            for task in tasks {
                let _ = task.await;
            }
        }
        self.wait_running().await;
    }

    fn stop(&self) {
        let mut state = lock(&self.state);
        if let Some(attempt) = state.attempt.take() {
            attempt.abort.cancel();
        }
        state.connection.cancel();
        state.connection = CancellationToken::new();
        state.signed_in = false;
        state.index = None;
    }

    fn fork(&self, work: Pending<()>) {
        let handle = tokio::spawn(work);
        let mut scope = lock(&self.scope);
        scope.retain(|task| !task.is_finished());
        scope.push(handle);
    }

    fn start<F>(&self, step: &'static str, work: F)
    where
        F: FnOnce(Arc<Attempt>) -> Pending<Result<(), Failure>> + Send + 'static,
    {
        self.stop();
        let attempt = Arc::new(Attempt { abort: CancellationToken::new(), state: Mutex::new(AttemptState { step, sign_in_url: None, answer: None, reads: 0 }) });
        {
            let mut state = lock(&self.state);
            state.attempt = Some(Arc::clone(&attempt));
            state.error = None;
            state.error_code = None;
        }
        self.emit();
        let me = self.me();
        self.fork(Box::pin(async move {
            let outcome = work(Arc::clone(&attempt)).await;
            let current = |state: &State| state.attempt.as_ref().is_some_and(|known| Arc::ptr_eq(known, &attempt));
            if let Err(failure) = outcome {
                let failed = {
                    let mut state = lock(&me.state);
                    let failed = current(&state);
                    if failed {
                        state.attempt = None;
                    }
                    failed
                };
                if failed {
                    tracing::warn!(target: "proton-pass", cause = %failure.message, "Unable to connect Proton Pass");
                    me.set_error(&failure);
                }
            }
            let ended = {
                let mut state = lock(&me.state);
                let ended = current(&state);
                if ended {
                    state.attempt = None;
                }
                ended
            };
            if ended {
                me.emit();
            }
        }));
    }

    fn is_current(&self, attempt: &Arc<Attempt>) -> bool {
        lock(&self.state).attempt.as_ref().is_some_and(|known| Arc::ptr_eq(known, attempt))
    }

    async fn cli(&self, cancel: &CancellationToken) -> Result<PathBuf, Failure> {
        if let Some(path) = lock(&self.state).executable.clone() {
            return Ok(path);
        }
        let Some(install) = self.installer.clone() else {
            return Err(Failure::text("error.connector.protonPassCliInstallFailed"));
        };
        let path = install(cancel.clone()).await.map_err(Failure::of)?;
        lock(&self.state).executable = Some(path.clone());
        Ok(path)
    }

    async fn wait_running(&self) {
        loop {
            let waiting = self.idle.notified();
            if *lock(&self.running) == 0 {
                return;
            }
            waiting.await;
        }
    }

    async fn call(
        &self,
        executable: &Path,
        arguments: Vec<String>,
        env: BTreeMap<String, String>,
        cancel: &CancellationToken,
        timeout: Duration,
        output: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    ) -> Result<CliResult, Failure> {
        *lock(&self.running) += 1;
        let run = CliRun { executable: executable.to_path_buf(), args: arguments, env, cancel: cancel.clone(), timeout, output };
        let result = self.runner.run(run).await;
        *lock(&self.running) -= 1;
        self.idle.notify_waiters();
        result.map_err(Failure::of)
    }

    async fn sign_in(self: &Arc<Self>, attempt: &Arc<Attempt>) -> Result<(), Failure> {
        let directory = self.data_directory.join(format!("sign-in-{}", crate::installer::random_hex(6)));
        let outcome = self.sign_in_in(attempt, &directory).await;
        let cleanup = directory.clone();
        let _ = tokio::task::spawn_blocking(move || crate::files::remove_forced(&cleanup)).await;
        outcome
    }

    async fn sign_in_in(self: &Arc<Self>, attempt: &Arc<Attempt>, directory: &Path) -> Result<(), Failure> {
        let signal = attempt.abort.clone();
        let executable = self.cli(&signal).await?;
        codebot_services::fsutil::create_dir_private(directory).map_err(|error| Failure::of(ConnError::io(&error, "mkdir", Some(directory))))?;
        let me = Arc::downgrade(self);
        let reader = Arc::clone(attempt);
        let on_read: OnRead = Arc::new(move |answer: Answer| {
            let Some(me) = me.upgrade() else {
                return;
            };
            if !me.is_current(&reader) {
                return;
            }
            let reads = {
                let mut current = lock(&reader.state);
                current.reads += 1;
                current.answer = Some(answer);
                current.step = "extra-password";
                current.reads
            };
            if reads > 1 {
                let mut state = lock(&me.state);
                state.error = Some(text("error.connector.protonPassExtraPassword"));
                state.error_code = Some("extra-password");
            }
            me.emit();
        });
        let pipe = open_extra_password_pipe(directory, on_read).await.map_err(Failure::of)?;
        let env = BTreeMap::from([
            ("PROTON_PASS_SESSION_DIR".to_owned(), directory.join("session").to_string_lossy().into_owned()),
            ("PROTON_PASS_KEY_PROVIDER".to_owned(), "env".to_owned()),
            ("PROTON_PASS_ENCRYPTION_KEY".to_owned(), crate::installer::random_hex(32)),
            ("PROTON_PASS_EXTRA_PASSWORD_FILE".to_owned(), pipe.path.to_string_lossy().into_owned()),
        ]);
        crate::redact::register_secret(&env["PROTON_PASS_ENCRYPTION_KEY"]);
        let signed_in = self.sign_in_steps(attempt, &executable, &env, &signal).await;
        let quiet = CancellationToken::new();
        let logout = self.call(&executable, args(&["logout"]), env.clone(), &quiet, SIGN_OUT, None).await.ok();
        if logout.is_none_or(|result| result.code != Some(0)) {
            let _ = self.call(&executable, args(&["logout", "--force"]), env.clone(), &quiet, SIGN_OUT, None).await;
        }
        pipe.close().await;
        let (token, agent_name) = signed_in?;
        let expires_at = self.now() + AGENT_LIFETIME_MS;
        self.store_access(attempt, token, Some(agent_name), AccessMethod::Browser, Some(expires_at)).await
    }

    async fn sign_in_steps(
        self: &Arc<Self>,
        attempt: &Arc<Attempt>,
        executable: &Path,
        env: &BTreeMap<String, String>,
        signal: &CancellationToken,
    ) -> Result<(String, String), Failure> {
        let (output, mut chunks) = tokio::sync::mpsc::unbounded_channel::<String>();
        let me = Arc::clone(self);
        let watched = Arc::clone(attempt);
        let watcher = tokio::spawn(async move {
            let mut seen = String::new();
            while let Some(chunk) = chunks.recv().await {
                seen.push_str(&chunk);
                if lock(&watched.state).sign_in_url.is_some() || !me.is_current(&watched) {
                    continue;
                }
                let page = SIGN_IN_LINK.find_iter(&seen).find_map(|found| allowed_sign_in_page(Some(found.as_str()), SIGN_IN_HOSTS));
                if let Some(page) = page {
                    lock(&watched.state).sign_in_url = Some(page);
                    me.emit();
                }
            }
        });
        let login = self.call(executable, args(&["login"]), env.clone(), signal, SIGN_IN, Some(output)).await;
        let _ = watcher.await;
        let login = login?;
        if login.code.is_none() && !signal.is_cancelled() {
            return Err(Failure::text("error.connector.protonPassSignInTimeout"));
        }
        if login.code != Some(0) {
            return Err(cli_failure(&login));
        }
        {
            let mut current = lock(&attempt.state);
            current.answer = None;
            current.step = "setup";
        }
        {
            let mut state = lock(&self.state);
            state.error = None;
            state.error_code = None;
        }
        self.emit();
        let call = |list: Vec<String>| self.call(executable, list, env.clone(), signal, COMMAND, None);
        let vaults = call(args(&["vault", "list", "--output", "json"])).await?;
        if vaults.code != Some(0) {
            return Err(cli_failure(&vaults));
        }
        let names = proton_vault_names(&vaults.stdout).map_err(|_| Failure::text("error.connector.protonPassSetupFailed"))?;
        if !names.iter().any(|name| name == SHARED_VAULT) {
            let created = call(args(&["vault", "create", "--name", SHARED_VAULT])).await?;
            if created.code != Some(0) {
                return Err(Failure::text("error.connector.protonPassSetupFailed"));
            }
        }
        let host_part = js_prefix(&format!("CodeBot {}", self.host_name), 57);
        let agent_name = format!("{host_part} {}", crate::installer::random_hex(3));
        let agent = call(args(&["agent", "create", &agent_name, "--expiration", AGENT_EXPIRATION, "--vault", SHARED_VAULT])).await?;
        let token = if agent.code == Some(0) { proton_created_access_key(&agent.stdout) } else { None };
        let token = token.ok_or_else(|| Failure::text("error.connector.protonPassSetupFailed"))?;
        crate::redact::register_secret(&token);
        Ok((token, agent_name))
    }

    async fn store_access(
        self: &Arc<Self>,
        attempt: &Arc<Attempt>,
        token: String,
        agent_name: Option<String>,
        method: AccessMethod,
        expires_at: Option<f64>,
    ) -> Result<(), Failure> {
        lock(&attempt.state).step = "setup";
        self.emit();
        let signal = attempt.abort.clone();
        let record = ProtonRecord {
            token,
            agent_name,
            method,
            expires_at,
            encryption_key: crate::installer::random_hex(32),
            vault_names: Vec::new(),
            connected_at: self.now(),
        };
        register_record(&record);
        let executable = self.cli(&signal).await?;
        let session = self.data_directory.join("session");
        tokio::task::spawn_blocking(move || crate::files::remove_forced(&session))
            .await
            .map_err(|error| Failure::of(ConnError::new(error.to_string())))?
            .map_err(Failure::of)?;
        lock(&self.state).signed_in = false;
        let login = self.call(&executable, args(&["login"]), session_env(&self.data_directory, &record, true), &signal, COMMAND, None).await?;
        if login.code != Some(0) {
            return Err(cli_failure(&login));
        }
        let vaults = self.call(&executable, args(&["vault", "list", "--output", "json"]), session_env(&self.data_directory, &record, false), &signal, COMMAND, None).await?;
        if vaults.code != Some(0) {
            return Err(cli_failure(&vaults));
        }
        let mut names = proton_vault_names(&vaults.stdout).map_err(|_| Failure::text("error.connector.protonPassFailed"))?;
        names.truncate(500);
        let stored = ProtonRecord { vault_names: names, ..record };
        let me = Arc::clone(self);
        let still = Arc::clone(attempt);
        let kept = tokio::task::spawn_blocking(move || {
            let current = || me.is_current(&still) && !still.abort.is_cancelled();
            me.store.write(&stored, &current)
        })
        .await
        .map_err(|error| Failure::of(ConnError::new(error.to_string())))?
        .map_err(Failure::of)?;
        if !kept {
            return Err(Failure::text("error.connector.protonPassFailed"));
        }
        {
            let mut state = lock(&self.state);
            state.signed_in = true;
            state.index = None;
            state.attempt = None;
            state.error = None;
            state.error_code = None;
        }
        self.emit();
        self.refresh_in_background();
        Ok(())
    }

    async fn agent_call(&self, arguments: Vec<String>) -> Result<String, Failure> {
        let _permit = self.session.lock().await;
        let record = self.store.read();
        let Some(record) = record.filter(|_| self.connected()) else {
            return Err(Failure::text("error.connector.protonPassFailed"));
        };
        let signal = lock(&self.state).connection.clone();
        let executable = self.cli(&signal).await?;
        let sign_in = || async {
            let login = self.call(&executable, args(&["login"]), session_env(&self.data_directory, &record, true), &signal, COMMAND, None).await?;
            if login.code != Some(0) && !login.stderr.contains("Already authenticated") {
                let failure = cli_failure(&login);
                if failure.code.is_some() {
                    self.set_error(&failure);
                }
                return Err(failure);
            }
            lock(&self.state).signed_in = true;
            Ok(())
        };
        if !lock(&self.state).signed_in {
            sign_in().await?;
        }
        let mut result = self.call(&executable, arguments.clone(), session_env(&self.data_directory, &record, false), &signal, COMMAND, None).await?;
        if result.code != Some(0) && !signal.is_cancelled() {
            lock(&self.state).signed_in = false;
            sign_in().await?;
            result = self.call(&executable, arguments, session_env(&self.data_directory, &record, false), &signal, COMMAND, None).await?;
        }
        if result.code != Some(0) {
            return Err(cli_failure(&result));
        }
        Ok(result.stdout)
    }

    pub async fn logins(&self, max_age: f64) -> Result<Vec<(String, IndexedLogin)>, Failure> {
        let _permit = self.indexing.lock().await;
        let current = lock(&self.state).index.clone();
        if let Some(index) = current.as_ref().filter(|index| self.now() - index.read_at < max_age) {
            return Ok(index.logins.clone());
        }
        let failed = || Failure::text("error.connector.protonPassFailed");
        let vault_output = self.agent_call(args(&["vault", "list", "--output", "json"])).await?;
        let share_ids = proton_vault_share_ids(&vault_output).map_err(|_| failed())?;
        let mut items = Vec::new();
        for share_id in share_ids {
            let output = self.agent_call(args(&["item", "list", "--share-id", &share_id, "--filter-type", "login", "--output", "json"])).await?;
            items.extend(decode_item_list(&output).ok_or_else(failed)?);
        }
        let mut logins: Vec<(String, IndexedLogin)> = Vec::new();
        for item in items {
            if logins.len() >= MAX_LOGINS {
                break;
            }
            let item_id = item.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
            let share_id = item.get("share_id").and_then(Value::as_str).unwrap_or_default().to_owned();
            if !proton_item_active(item.get("state")) || !PROTON_ID.is_match(&item_id) || !PROTON_ID.is_match(&share_id) {
                continue;
            }
            let id = format!("{share_id}:{item_id}");
            let modified = codebot_services::js::stringify(item.get("modify_time").unwrap_or(&Value::Null));
            let known = current.as_ref().and_then(|index| index.logins.iter().find(|(key, _)| *key == id).map(|(_, login)| login.clone()));
            let entry = match known.filter(|login| login.modified == modified) {
                Some(login) => login,
                None => {
                    let view = self.agent_call(args(&["item", "view", &format!("pass://{share_id}/{item_id}"), "--output", "json"])).await?;
                    let parsed: Value = serde_json::from_str(&view).map_err(|_| failed())?;
                    let details = proton_login_details(&parsed);
                    IndexedLogin {
                        share_id,
                        item_id,
                        modified,
                        title: item.get("title").and_then(Value::as_str).unwrap_or_default().to_owned(),
                        username: details.username,
                        urls: details.urls,
                        has_totp: details.has_totp,
                    }
                }
            };
            match logins.iter_mut().find(|(key, _)| *key == id) {
                Some(slot) => slot.1 = entry,
                None => logins.push((id, entry)),
            }
        }
        let changed = current.as_ref().is_none_or(|index| index.logins.len() != logins.len());
        lock(&self.state).index = Some(Arc::new(Index { read_at: self.now(), logins: logins.clone() }));
        if changed {
            self.emit();
        }
        Ok(logins)
    }

    fn refresh_in_background(&self) {
        let me = self.me();
        self.fork(Box::pin(async move {
            if let Err(failure) = me.logins(INDEX_MS).await {
                tracing::warn!(target: "proton-pass", cause = %failure.message, "The Proton Pass logins could not be read.");
            }
        }));
    }

    pub async fn logins_for(&self, origin: &str) -> Result<Option<Vec<Value>>, ConnError> {
        if !self.connected() {
            return Ok(None);
        }
        let matching = |logins: Vec<(String, IndexedLogin)>| -> Vec<Value> {
            logins
                .into_iter()
                .filter(|(_, login)| matches_origin(login, origin))
                .map(|(id, login)| json!({ "id": id, "title": login.title, "username": login.username, "hasOneTimePassword": login.has_totp }))
                .collect()
        };
        let found = matching(self.logins(INDEX_MS).await.map_err(|failure| failure.error())?);
        let missed_at = lock(&self.state).missed_origin_read_at;
        if !found.is_empty() || self.now() - missed_at < MISSED_ORIGIN_INDEX_MS {
            return Ok(Some(found));
        }
        lock(&self.state).missed_origin_read_at = self.now();
        match self.logins(MISSED_ORIGIN_INDEX_MS).await {
            Ok(logins) => Ok(Some(matching(logins))),
            Err(failure) => {
                tracing::warn!(target: "proton-pass", cause = %failure.message, "The Proton Pass logins could not be read again.");
                Ok(Some(found))
            }
        }
    }

    pub async fn secret_for(&self, id: &str, origin: &str, kind: &str) -> Result<Option<String>, ConnError> {
        if !self.connected() {
            return Ok(None);
        }
        let logins = self.logins(INDEX_MS).await.map_err(|failure| failure.error())?;
        let Some((_, login)) = logins.into_iter().find(|(key, _)| key == id) else {
            return Ok(None);
        };
        if !matches_origin(&login, origin) || (kind == "totp" && !login.has_totp) {
            return Ok(None);
        }
        let item = format!("pass://{}/{}", login.share_id, login.item_id);
        let read = if kind == "password" {
            match self.agent_call(args(&["item", "view", &item, "--output", "json"])).await {
                Ok(output) => serde_json::from_str::<Value>(&output)
                    .map(|value| proton_login_password(&value))
                    .map_err(|_| Failure::text("error.connector.protonPassFailed")),
                Err(failure) => Err(failure),
            }
        } else {
            self.agent_call(vec!["item".into(), "view".into(), format!("{item}/totp?totp=code")]).await.map(|output| Some(codebot_catalog::skills::js_trim(&output).to_owned()))
        };
        match read {
            Ok(value) => {
                let value = value.filter(|value| !value.is_empty());
                if let Some(secret) = &value {
                    crate::redact::register_short_secret(secret);
                }
                Ok(value)
            }
            Err(failure) => {
                if self.logins(0.0).await.map_err(|failure| failure.error())?.iter().any(|(key, _)| key == id) {
                    Err(failure.error())
                } else {
                    Ok(None)
                }
            }
        }
    }
}

fn matches_origin(login: &IndexedLogin, origin: &str) -> bool {
    login.urls.iter().any(|url| {
        codebot_catalog::password::website_matches_origin(&codebot_catalog::password::VaultWebsite { url: url.clone(), autofill: codebot_catalog::password::VaultAutofill::Anywhere }, origin)
    })
}
