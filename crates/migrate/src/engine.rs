//! The migration run: preflight, the steps, the journal, the report, and the rollback restore.
//!
//! Journal: `migration/state.json`, written atomically after each step and during the copy (every 200 files or
//! second). A run that stops (crash, power loss, kill, a full disk) is resumed by the next start: finished steps are
//! not run again and the copy goes on from its last verified file. When the last run finished, the next start only
//! compares the fingerprint of the Electron renderer stores (a few file names, sizes and times): when the Electron
//! app was used again after the migration (a rollback), a follow-up run reads its renderer data again.
use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use codebot_os::safe_storage::{OsCryptKeys, Platform, SystemKeys};

use crate::copy::{self, CopyObserver, CopyState, PlannedFile};
use crate::electron_lock::{self, ElectronLock};
use crate::fsutil::{RelPath, create_private_dir, sha256_bytes, sha256_file, write_atomic};
use crate::inventory::{self, Category, MIGRATION_DIR};
use crate::report::{CopySummary, DatabaseEntry, Inventory, Report, Totals};
use crate::{browser_profiles, paths, renderer, secrets, sqlite_check};

pub const JOURNAL_FILE: &str = "state.json";
pub const REPORT_JSON: &str = "report.json";
pub const REPORT_TEXT: &str = "report.txt";
pub const LOCK_FILE: &str = "migration.lock";
pub const SNAPSHOT_DIR: &str = "electron-snapshot";
pub const SCRATCH_DIR: &str = "scratch";
/// `app.getName()` of the Electron app (its Keychain item, keyring entry and KWallet folder).
pub const ELECTRON_APP_NAME: &str = "OpenBot Code";
/// Folders and files only Chromium makes in a used Electron data folder. The app's own files (`codebot.db`) and
/// `Local State` (the Rust `safeStorage` makes it on Windows) are no markers: the new app makes them too.
const ELECTRON_MARKERS: &[&str] = &["Preferences", "Local Storage", "Session Storage", "IndexedDB", "Partitions"];
const JOURNAL_FORMAT: u32 = 1;

pub enum Mode {
    /// The Electron data folder stays the app's data folder; `snapshot` takes a verified rollback copy of the app
    /// state into `migration/electron-snapshot`.
    InPlace { snapshot: bool },
    /// A verified copy of the app data goes to this folder, which becomes the app's data folder.
    CopyTo(PathBuf),
}

pub enum KeySource {
    /// The OS key store of the Electron app (Keychain, DPAPI `Local State`, keyring), read only.
    System { app_name: String },
    /// Keys given by the caller (tests, fixtures).
    Given(OsCryptKeys),
    /// No keys: sealed values are counted, not opened.
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    Inventory,
    Copy,
    Databases,
    Secrets,
    Renderer,
    Browser,
    Finish,
}

const STEPS: [Step; 7] = [Step::Inventory, Step::Copy, Step::Databases, Step::Secrets, Step::Renderer, Step::Browser, Step::Finish];

/// Hooks for tests: stop a run at a chosen point (as a crash would), or pretend the disk is full.
#[derive(Debug, Clone, Default)]
pub struct TestHooks {
    pub stop_after_files: Option<usize>,
    pub stop_after_step: Option<Step>,
    pub free_bytes: Option<u64>,
}

pub struct Options {
    /// The Electron data folder (`paths::electron_user_data`).
    pub source: PathBuf,
    pub mode: Mode,
    pub keys: KeySource,
    /// The renderer's origin in the Electron app (`codebot-app://app`).
    pub renderer_origin: String,
    /// Run although the Electron lock is held (tests; a lock of another computer the user confirmed).
    pub ignore_electron_lock: bool,
    /// Free space to leave after the snapshot or copy.
    pub free_space_margin: u64,
    pub test_hooks: TestHooks,
}

impl Options {
    /// The default: in place with a snapshot, the system keys of the Electron app, the packaged renderer origin.
    pub fn in_place(source: PathBuf) -> Self {
        Self {
            source,
            mode: Mode::InPlace { snapshot: true },
            keys: KeySource::System { app_name: ELECTRON_APP_NAME.to_owned() },
            renderer_origin: paths::ELECTRON_RENDERER_ORIGIN.to_owned(),
            ignore_electron_lock: false,
            free_space_margin: 512 * 1024 * 1024,
            test_hooks: TestHooks::default(),
        }
    }

    /// The folder the app uses after the migration.
    pub fn data_folder(&self) -> &Path {
        match &self.mode {
            Mode::InPlace { .. } => &self.source,
            Mode::CopyTo(target) => target,
        }
    }

    pub fn migration_dir(&self) -> PathBuf {
        self.data_folder().join(MIGRATION_DIR)
    }
}

#[derive(Debug)]
pub enum Outcome {
    /// The run finished now (maybe after resuming an earlier one). Read `Report::ok`.
    Migrated(Box<Report>),
    /// An earlier run finished and the Electron data has not changed since.
    AlreadyDone { id: String },
    /// No Electron data (a new install). Recorded, so the next start is quick.
    NothingToMigrate,
    /// Not started or not finished, and nothing is lost: the Electron app runs on the folder, another migration
    /// runs, or (copy mode) the disk has no room. The app must not open the data folder yet.
    Blocked(String),
    /// Stopped part way (a test hook, or the migration's own folder cannot be written). The next start resumes.
    Interrupted(String),
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Journal {
    format: u32,
    runs: Vec<Run>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Run {
    report: Report,
    steps_done: Vec<Step>,
    #[serde(default)]
    follow_up: bool,
    /// No Electron data was found.
    #[serde(default)]
    nothing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copy: Option<CopyState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    database_secrets: Vec<(RelPath, secrets::FileSecrets)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    renderer_fingerprint: Option<String>,
}

impl Run {
    fn finished(&self) -> bool {
        self.report.finished_at_ms.is_some()
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Reads the journal. A damaged journal is moved aside (never deleted) and a new one starts.
fn read_journal(path: &Path) -> (Journal, Option<String>) {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(_) => return (Journal { format: JOURNAL_FORMAT, runs: Vec::new() }, None),
    };
    match serde_json::from_slice::<Journal>(&bytes) {
        Ok(journal) if journal.format == JOURNAL_FORMAT => (journal, None),
        _ => {
            let aside = path.with_file_name(format!("{JOURNAL_FILE}.damaged-{}", now_ms()));
            let _ = std::fs::rename(path, &aside);
            let note = format!("the journal was damaged and was moved to {}", aside.display());
            (Journal { format: JOURNAL_FORMAT, runs: Vec::new() }, Some(note))
        }
    }
}

fn save_journal(path: &Path, journal: &Journal) -> Result<(), String> {
    let bytes = serde_json::to_vec(journal).map_err(|e| e.to_string())?;
    write_atomic(path, &bytes).map_err(|e| format!("cannot write the journal {}: {e}", path.display()))
}

/// The id of the last finished run of a data folder (for the seed script), or None.
pub fn finished_run(data_folder: &Path) -> Option<String> {
    let journal = read_journal_quiet(&data_folder.join(MIGRATION_DIR).join(JOURNAL_FILE));
    journal.runs.iter().rev().find(|r| r.finished() && !r.nothing).map(|r| r.report.id.clone())
}

/// Reads the journal without changing anything (a damaged one reads as empty).
fn read_journal_quiet(path: &Path) -> Journal {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Journal>(&b).ok()).unwrap_or_default()
}

/// True when the folder holds data of the Electron app.
pub fn has_electron_data(source: &Path) -> bool {
    ELECTRON_MARKERS.iter().any(|name| source.join(name).exists())
}

/// Names, sizes and times of the renderer's Chromium stores: it changes when the Electron app ran.
pub fn renderer_fingerprint(source: &Path, origin: &str) -> String {
    let mut lines = Vec::new();
    let mut roots = vec![source.join("Local Storage").join("leveldb")];
    if let Some(folder) = paths::indexeddb_folder(origin) {
        roots.push(source.join("IndexedDB").join(&folder));
        roots.push(source.join("IndexedDB").join(folder.replace(".indexeddb.leveldb", ".indexeddb.blob")));
    }
    for root in roots {
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let Ok(meta) = entry.metadata() else { continue };
                if meta.is_dir() {
                    stack.push(entry.path());
                } else if entry.file_name() != "LOCK" {
                    lines.push(format!("{}\t{}\t{:?}", entry.path().display(), meta.len(), copy::modified_ns(&meta)));
                }
            }
        }
    }
    lines.sort();
    sha256_bytes(lines.join("\n").as_bytes())
}

struct FileEntry {
    rel: RelPath,
    size: u64,
    category: Category,
    /// A symbolic link (not followed: its target is checked where it is).
    link: bool,
}

/// Every regular file below the folder (not inside the migration folder), with its category.
fn walk(root: &Path) -> (Vec<FileEntry>, Vec<String>) {
    let mut files = Vec::new();
    let mut unreadable = Vec::new();
    let mut stack: Vec<(PathBuf, Vec<std::ffi::OsString>)> = vec![(root.to_path_buf(), Vec::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) => {
                unreadable.push(format!("{}: {error}", RelPath::from_components(prefix.iter().map(|p| p.as_os_str())).as_str()));
                continue;
            }
        };
        for entry in entries.flatten() {
            let mut parts = prefix.clone();
            parts.push(entry.file_name());
            let rel = RelPath::from_components(parts.iter().map(std::ffi::OsString::as_os_str));
            let category = inventory::classify(&rel);
            if category == Category::Migration {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push((entry.path(), parts)),
                Ok(kind) if kind.is_file() => {
                    let size = entry.metadata().map_or(0, |m| m.len());
                    files.push(FileEntry { rel, size, category, link: false });
                }
                Ok(kind) if kind.is_symlink() => files.push(FileEntry { rel, size: 0, category, link: true }),
                Ok(_) => {}
                Err(error) => unreadable.push(format!("{}: {error}", rel.as_str())),
            }
        }
    }
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    (files, unreadable)
}

fn summarize(files: &[FileEntry], unreadable: Vec<String>) -> Inventory {
    let mut out = Inventory { unreadable, ..Inventory::default() };
    for file in files {
        out.categories.entry(file.category).or_default().add(file.size);
        let top = file.rel.first().to_owned();
        let entry = out.entries.entry(top).or_insert((inventory::classify(&RelPath(file.rel.first().to_owned())), Totals::default()));
        entry.1.add(file.size);
    }
    out
}

fn load_keys(source: &KeySource, user_data: &Path) -> Option<Result<OsCryptKeys, String>> {
    match source {
        KeySource::Skip => None,
        KeySource::Given(keys) => Some(Ok(keys.clone())),
        KeySource::System { app_name } => Some(
            SystemKeys {
                platform: Platform::current(),
                app_name: app_name.clone(),
                user_data: user_data.to_path_buf(),
                linux_backend: None,
                create: false,
            }
            .loader()(),
        ),
    }
}

/// Saves the journal while the copy runs, and stops it for a test hook.
struct Saver<'a> {
    journal: &'a mut Journal,
    path: &'a Path,
    since_save: usize,
    last_save: Instant,
    verified: usize,
    stop_after: Option<usize>,
}

impl CopyObserver for Saver<'_> {
    fn verified(&mut self, state: &CopyState, _rel: &RelPath) -> Result<(), String> {
        self.verified += 1;
        self.since_save += 1;
        let stop = self.stop_after.is_some_and(|n| self.verified >= n);
        if stop || self.since_save >= 200 || self.last_save.elapsed().as_secs() >= 1 {
            if let Some(run) = self.journal.runs.last_mut() {
                run.copy = Some(state.clone());
            }
            save_journal(self.path, self.journal)?;
            self.since_save = 0;
            self.last_save = Instant::now();
        }
        if stop { Err("stopped by the test hook".to_owned()) } else { Ok(()) }
    }
}

struct Context<'a> {
    options: &'a Options,
    migration_dir: PathBuf,
    journal_path: PathBuf,
    keys: OnceCell<Option<Result<OsCryptKeys, String>>>,
}

impl Context<'_> {
    fn keys(&self) -> Option<&Result<OsCryptKeys, String>> {
        self.keys.get_or_init(|| load_keys(&self.options.keys, &self.options.source)).as_ref()
    }
    fn usable_keys(&self) -> Option<&OsCryptKeys> {
        self.keys().and_then(|k| k.as_ref().ok())
    }
    fn scratch(&self) -> PathBuf {
        self.migration_dir.join(SCRATCH_DIR)
    }
}

/// Runs the migration (or its quick check when it is done). Safe to call at every start.
pub fn run(options: &Options) -> Outcome {
    let migration_dir = options.migration_dir();
    let journal_path = migration_dir.join(JOURNAL_FILE);
    let journal = read_journal_quiet(&journal_path);
    if let Some(last) = journal.runs.last().filter(|r| r.finished()) {
        let electron_now = has_electron_data(&options.source);
        if last.nothing && !electron_now {
            return Outcome::AlreadyDone { id: last.report.id.clone() };
        }
        if !last.nothing && last.renderer_fingerprint.as_deref() == Some(renderer_fingerprint(&options.source, &options.renderer_origin).as_str()) {
            return Outcome::AlreadyDone { id: last.report.id.clone() };
        }
    }
    if !options.ignore_electron_lock {
        match electron_lock::check(&options.source) {
            ElectronLock::Free => {}
            ElectronLock::Held(why) => return Outcome::Blocked(format!("the Electron app is running ({why})")),
            ElectronLock::OtherHost(why) => return Outcome::Blocked(format!("the data folder is in use on another computer ({why})")),
        }
    }
    if let Err(error) = create_private_dir(&migration_dir) {
        return Outcome::Interrupted(format!("cannot make {}: {error}", migration_dir.display()));
    }
    let lock = match std::fs::File::options().create(true).truncate(false).write(true).open(migration_dir.join(LOCK_FILE)) {
        Ok(file) => file,
        Err(error) => return Outcome::Interrupted(format!("cannot open the migration lock: {error}")),
    };
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Outcome::Blocked("another migration is running".to_owned()),
        Err(std::fs::TryLockError::Error(error)) => return Outcome::Interrupted(format!("cannot take the migration lock: {error}")),
    }
    let context = Context { options, migration_dir, journal_path, keys: OnceCell::new() };
    let outcome = run_locked(&context);
    drop(lock);
    outcome
}

fn run_locked(cx: &Context<'_>) -> Outcome {
    let options = cx.options;
    let (mut journal, damaged) = read_journal(&cx.journal_path);
    let resuming = journal.runs.last().is_some_and(|r| !r.finished());
    if !resuming {
        let previous = journal.runs.iter().rev().find(|r| r.finished() && !r.nothing).map(|r| r.report.id.clone());
        if let Some(last) = journal.runs.last().filter(|r| r.finished()) {
            let same = !last.nothing
                && last.renderer_fingerprint.as_deref() == Some(renderer_fingerprint(&options.source, &options.renderer_origin).as_str());
            if same || (last.nothing && !has_electron_data(&options.source)) {
                return Outcome::AlreadyDone { id: last.report.id.clone() };
            }
        }
        let report = Report {
            id: format!("{:x}-{:x}", now_ms(), std::process::id()),
            mode: match &options.mode {
                Mode::InPlace { snapshot: true } => "in-place with snapshot".to_owned(),
                Mode::InPlace { snapshot: false } => "in-place".to_owned(),
                Mode::CopyTo(_) => "copy".to_owned(),
            },
            source: options.source.display().to_string(),
            target: options.data_folder().display().to_string(),
            started_at_ms: now_ms(),
            follow_up_of: previous.clone(),
            warnings: damaged.into_iter().collect(),
            ..Report::default()
        };
        let nothing = !has_electron_data(&options.source);
        journal.runs.push(Run {
            report,
            steps_done: Vec::new(),
            follow_up: previous.is_some(),
            nothing,
            copy: None,
            database_secrets: Vec::new(),
            renderer_fingerprint: None,
        });
        if nothing {
            let run = journal.runs.last_mut().expect("pushed");
            run.report.finished_at_ms = Some(now_ms());
            run.steps_done = STEPS.to_vec();
            return match save_journal(&cx.journal_path, &journal) {
                Ok(()) => Outcome::NothingToMigrate,
                Err(error) => Outcome::Interrupted(error),
            };
        }
        if let Err(error) = save_journal(&cx.journal_path, &journal) {
            return Outcome::Interrupted(error);
        }
    }
    for step in STEPS {
        if journal.runs.last().is_some_and(|r| r.steps_done.contains(&step)) {
            continue;
        }
        if let Some(outcome) = run_step(cx, &mut journal, step) {
            return outcome;
        }
        let run = journal.runs.last_mut().expect("a run");
        run.steps_done.push(step);
        if let Err(error) = save_journal(&cx.journal_path, &journal) {
            return Outcome::Interrupted(error);
        }
        if options.test_hooks.stop_after_step == Some(step) {
            return Outcome::Interrupted(format!("stopped after {step:?} by the test hook"));
        }
    }
    let _ = std::fs::remove_dir_all(cx.scratch());
    Outcome::Migrated(Box::new(journal.runs.last().expect("a run").report.clone()))
}

/// Runs one step; Some ends the run (blocked or interrupted).
fn run_step(cx: &Context<'_>, journal: &mut Journal, step: Step) -> Option<Outcome> {
    let options = cx.options;
    match step {
        Step::Inventory => {
            let (files, unreadable) = walk(&options.source);
            let run = journal.runs.last_mut()?;
            run.report.inventory = Some(summarize(&files, unreadable));
            None
        }
        Step::Copy => copy_step(cx, journal),
        Step::Databases => {
            let (files, _) = walk(&options.source);
            let target = match &options.mode {
                Mode::CopyTo(target) => Some(target.clone()),
                Mode::InPlace { .. } => None,
            };
            let mut entries = Vec::new();
            let mut sealed = Vec::new();
            let mut errors = Vec::new();
            let mut warnings = Vec::new();
            for file in files.iter().filter(|f| f.category == Category::AppState && is_database(&options.source, f)) {
                let mut blobs = Vec::new();
                let source = sqlite_check::check_with(&file.rel.join_to(&options.source), &cx.scratch(), &mut |conn| {
                    blobs = secrets::database_blobs(conn);
                });
                if !source.ok() {
                    warnings.push(format!("the database {} of the Electron app is damaged: {}", file.rel.as_str(), source.quick_check));
                }
                if !blobs.is_empty() {
                    sealed.push((file.rel.clone(), blobs));
                }
                let copy = target.as_ref().map(|t| sqlite_check::check(&file.rel.join_to(t), &cx.scratch()));
                if let Some(copy) = &copy
                    && (copy.tables != source.tables || copy.quick_check != source.quick_check)
                {
                    errors.push(format!("the copy of {} differs from the source (tables or row counts)", file.rel.as_str()));
                }
                entries.push(DatabaseEntry { file: file.rel.clone(), source, copy });
            }
            let keys = secrets::Keys { os: cx.keys().cloned() };
            let opened = secrets::check(&options.source, &[], &sealed, &keys);
            drop(sealed);
            let run = journal.runs.last_mut()?;
            run.database_secrets = opened.files.into_iter().collect();
            run.report.databases = entries;
            run.report.errors.extend(errors);
            run.report.warnings.extend(warnings);
            None
        }
        Step::Secrets => {
            let (files, _) = walk(&options.source);
            let names: Vec<RelPath> = files
                .iter()
                .filter(|f| matches!(f.category, Category::AppState | Category::Secret) && !f.link && !is_database(&options.source, f))
                .map(|f| f.rel.clone())
                .collect();
            let keys = secrets::Keys { os: cx.keys().cloned() };
            let mut check = secrets::check(&options.source, &names, &[], &keys);
            let run = journal.runs.last_mut()?;
            check.files.extend(run.database_secrets.iter().cloned());
            if let Some(Err(reason)) = &check.os_key {
                run.report.warnings.push(format!("the OS key of the Electron app could not be read: {reason}"));
            }
            if let Some(Err(reason)) = &check.key_file {
                run.report.warnings.push(format!("secret-storage.key could not be read: {reason}"));
            }
            let closed = check.sealed() - check.opened();
            if closed > 0 && check.os_key.is_some() {
                run.report.warnings.push(format!(
                    "{closed} of {} sealed values do not open with the reused keys (the Electron app cannot open them either)",
                    check.sealed()
                ));
            }
            run.report.secrets = Some(check);
            None
        }
        Step::Renderer => {
            let fingerprint = renderer_fingerprint(&options.source, &options.renderer_origin);
            let local = renderer::extract_local_storage(&options.source, &cx.migration_dir, &options.renderer_origin);
            let backdrops = renderer::extract_backdrops(&options.source, &cx.migration_dir, &options.renderer_origin);
            let run = journal.runs.last_mut()?;
            match local {
                Ok(local) => {
                    if !local.problems.is_empty() {
                        run.report.warnings.push(format!("localStorage: {} damaged parts were skipped", local.problems.len()));
                    }
                    run.report.local_storage = Some(local);
                }
                Err(error) => run.report.errors.push(format!("localStorage: {error}")),
            }
            if backdrops.extracted < backdrops.found {
                run.report.errors.push(format!("{} of {} backdrops could not be extracted", backdrops.found - backdrops.extracted, backdrops.found));
            }
            run.report.backdrops = Some(backdrops);
            run.renderer_fingerprint = Some(fingerprint);
            None
        }
        Step::Browser => {
            let partitions = browser_profiles::summarize(&options.source, &cx.scratch(), cx.usable_keys());
            let run = journal.runs.last_mut()?;
            run.report.browser_partitions = partitions;
            None
        }
        Step::Finish => {
            let run = journal.runs.last_mut()?;
            run.report.finished_at_ms = Some(now_ms());
            let report = run.report.clone();
            let json = serde_json::to_vec_pretty(&report).unwrap_or_default();
            if let Err(error) = write_atomic(&cx.migration_dir.join(REPORT_JSON), &json)
                .and_then(|()| write_atomic(&cx.migration_dir.join(REPORT_TEXT), report.text().as_bytes()))
            {
                run.report.finished_at_ms = None;
                return Some(Outcome::Interrupted(format!("cannot write the report: {error}")));
            }
            None
        }
    }
}

fn is_database(root: &Path, file: &FileEntry) -> bool {
    let name = file.rel.as_str();
    if file.link {
        return false;
    }
    if [".db-wal", ".db-shm", ".db-journal", "-wal", "-shm", "-journal"].iter().any(|s| name.ends_with(s)) || file.size < 512 {
        return false;
    }
    let mut head = [0u8; 16];
    std::fs::File::open(file.rel.join_to(root)).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok()
        && inventory::is_sqlite_header(&head)
}

fn copy_step(cx: &Context<'_>, journal: &mut Journal) -> Option<Outcome> {
    let options = cx.options;
    let follow_up = journal.runs.last()?.follow_up;
    let (kind, dest, wanted): (&str, PathBuf, fn(inventory::Policy) -> bool) = match &options.mode {
        Mode::InPlace { snapshot: false } => return None,
        Mode::InPlace { snapshot: true } => ("snapshot", cx.migration_dir.join(SNAPSHOT_DIR), |p| p.snapshot),
        Mode::CopyTo(target) => ("copy", target.clone(), |p| p.copy),
    };
    if follow_up {
        let run = journal.runs.last_mut()?;
        if kind == "copy" {
            run.report.warnings.push(
                "the Electron app was used again after the copy; its later changes stay in the old folder (only its renderer data is read again)"
                    .to_owned(),
            );
        }
        return None;
    }
    let include = |rel: &RelPath, _is_dir: bool| wanted(inventory::policy(inventory::classify(rel)));
    let (planned, skipped) = match copy::plan(&options.source, &include) {
        Ok(plan) => plan,
        Err(error) => return Some(Outcome::Interrupted(format!("cannot list {}: {error}", options.source.display()))),
    };
    let mut state = journal.runs.last_mut()?.copy.take().unwrap_or_default();
    state.done.retain(|rel, _| planned.iter().any(|p| &p.rel == rel));
    state.failed.clear();
    state.planned = planned;
    let needed: u64 = state.planned.iter().filter(|p| !state.done.contains_key(&p.rel)).map(|p| p.size).sum();
    let free = options.test_hooks.free_bytes.or_else(|| free_bytes(&dest));
    let mut summary = CopySummary { kind: kind.to_owned(), target: dest.display().to_string(), skipped, ..CopySummary::default() };
    if let Some(free) = free
        && free < needed.saturating_add(options.free_space_margin)
    {
        let reason = format!("{needed} bytes are needed, {free} are free (with a margin of {})", options.free_space_margin);
        let run = journal.runs.last_mut()?;
        run.copy = Some(state);
        if kind == "copy" {
            let _ = save_journal(&cx.journal_path, journal);
            return Some(Outcome::Blocked(format!("not enough free disk space for the copy: {reason}")));
        }
        run.report.warnings.push(format!("no rollback snapshot was made: {reason}"));
        summary.not_made = Some(reason);
        run.report.copy = Some(summary);
        return None;
    }
    if kind == "snapshot"
        && let Err(error) = create_private_dir(&dest)
    {
        return Some(Outcome::Interrupted(format!("cannot make {}: {error}", dest.display())));
    }
    copy::remove_parts(&dest);
    let mut saver = Saver {
        journal,
        path: &cx.journal_path,
        since_save: 0,
        last_save: Instant::now(),
        verified: 0,
        stop_after: options.test_hooks.stop_after_files,
    };
    let result = copy::run(&options.source, &dest, &mut state, &mut saver);
    let run = journal.runs.last_mut()?;
    for file in &state.planned {
        summary.planned.add(file.size);
        if state.done.contains_key(&file.rel) {
            summary.verified.add(file.size);
        }
    }
    summary.failed = state.failed.clone();
    run.copy = Some(state);
    if let Err(stop) = result {
        let _ = save_journal(&cx.journal_path, journal);
        return Some(Outcome::Interrupted(stop));
    }
    if !summary.failed.is_empty() {
        let list = summary.failed.keys().map(RelPath::as_str).collect::<Vec<_>>().join(", ");
        if kind == "copy" {
            run.report.errors.push(format!("{} files were not copied: {list}", summary.failed.len()));
        } else {
            run.report.warnings.push(format!("the rollback snapshot misses {} files: {list}", summary.failed.len()));
        }
    }
    run.report.copy = Some(summary);
    None
}

/// Free bytes on the disk of `path` (or of its nearest existing parent).
fn free_bytes(path: &Path) -> Option<u64> {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        probe = probe.parent()?.to_path_buf();
    }
    codebot_os::machine::read_disk(&probe).map(|d| d.free_bytes)
}

/// What [`restore_snapshot`] did.
#[derive(Debug, Default, serde::Serialize)]
pub struct Restore {
    pub restored: u32,
    pub unchanged: u32,
    /// Where the files that were replaced went (nothing is deleted).
    pub moved_aside_to: String,
    pub moved_aside: u32,
    pub failed: Vec<String>,
}

/// Puts the files of the rollback snapshot back in the data folder (support tool, for a rollback after the new app
/// changed a file in a way the Electron app cannot read). The current version of every file that is replaced, and
/// the SQLite side files (`-wal`, `-shm`, `-journal`) of a restored database, go to
/// `migration/before-restore-<time>/`. Files that are not in the snapshot stay. Refused while the Electron app runs.
pub fn restore_snapshot(data_folder: &Path) -> Result<Restore, String> {
    if let ElectronLock::Held(why) | ElectronLock::OtherHost(why) = electron_lock::check(data_folder) {
        return Err(format!("the data folder is in use ({why})"));
    }
    let migration_dir = data_folder.join(MIGRATION_DIR);
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(migration_dir.join(LOCK_FILE))
        .map_err(|e| format!("cannot open the migration lock: {e}"))?;
    lock.try_lock().map_err(|_| "the migration lock is held (is the app running?)".to_owned())?;
    let journal = read_journal_quiet(&migration_dir.join(JOURNAL_FILE));
    let state = journal
        .runs
        .iter()
        .find_map(|r| r.copy.as_ref().filter(|_| r.report.mode.starts_with("in-place")))
        .ok_or("there is no rollback snapshot")?;
    let snapshot = migration_dir.join(SNAPSHOT_DIR);
    let aside = migration_dir.join(format!("before-restore-{}", now_ms()));
    let mut out = Restore { moved_aside_to: aside.display().to_string(), ..Restore::default() };
    let in_snapshot = |rel: &str| state.done.contains_key(&RelPath(rel.to_owned()));
    for (rel, done) in &state.done {
        let saved = rel.join_to(&snapshot);
        let link = std::fs::read_link(&saved).ok().and_then(|t| t.to_str().map(str::to_owned));
        if link.is_none() && !matches!(sha256_file(&saved), Ok((size, hash)) if size == done.size && hash == done.sha256) {
            out.failed.push(format!("{}: the snapshot copy is damaged", rel.as_str()));
            continue;
        }
        let current = rel.join_to(data_folder);
        let same = match &link {
            Some(target) => std::fs::read_link(&current).is_ok_and(|t| t.to_str() == Some(target.as_str())),
            None => matches!(sha256_file(&current), Ok((size, hash)) if size == done.size && hash == done.sha256),
        };
        if same {
            out.unchanged += 1;
            continue;
        }
        let mut move_aside = vec![rel.clone()];
        for suffix in ["-wal", "-shm", "-journal"] {
            let side = format!("{}{suffix}", rel.as_str());
            if !in_snapshot(&side) {
                move_aside.push(RelPath(side));
            }
        }
        let mut ok = true;
        for item in &move_aside {
            let from = item.join_to(data_folder);
            if std::fs::symlink_metadata(&from).is_err() {
                continue;
            }
            let to = item.join_to(&aside);
            let moved = to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::rename(&from, &to));
            match moved {
                Ok(()) => out.moved_aside += 1,
                Err(error) => {
                    out.failed.push(format!("{}: cannot move the current file aside: {error}", item.as_str()));
                    ok = false;
                }
            }
        }
        if !ok {
            continue;
        }
        let file = PlannedFile { rel: rel.clone(), size: done.size, link };
        match copy::copy_one(&snapshot, data_folder, &file) {
            Ok(_) => out.restored += 1,
            Err(error) => out.failed.push(format!("{}: {error}", rel.as_str())),
        }
    }
    drop(lock);
    Ok(out)
}

/// What a run would do, without writing anything (`codebot-migrate plan`).
#[derive(Debug, serde::Serialize)]
pub struct Plan {
    pub source: String,
    pub electron_data: bool,
    pub electron_lock: String,
    pub finished_run: Option<String>,
    pub inventory: Inventory,
    /// Bytes of the rollback snapshot (in-place mode) and of a copy (copy mode).
    pub snapshot_bytes: u64,
    pub copy_bytes: u64,
    pub free_bytes: Option<u64>,
}

pub fn plan(source: &Path) -> Plan {
    let (files, unreadable) = walk(source);
    let sum = |wanted: fn(inventory::Policy) -> bool| -> u64 {
        files.iter().filter(|f| wanted(inventory::policy(f.category))).map(|f| f.size).sum()
    };
    Plan {
        source: source.display().to_string(),
        electron_data: has_electron_data(source),
        electron_lock: format!("{:?}", electron_lock::check(source)),
        finished_run: finished_run(source),
        snapshot_bytes: sum(|p| p.snapshot),
        copy_bytes: sum(|p| p.copy),
        free_bytes: free_bytes(source),
        inventory: summarize(&files, unreadable),
    }
}
