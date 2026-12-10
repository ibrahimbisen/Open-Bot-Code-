//! The migration run: preflight, the steps, the journal, the report, and the rollback restore.
//!
//! Journal: `migration/state.json`, written atomically after each step and during the copy (every 200 files or
//! second). A run that stops (crash, power loss, kill) is resumed by the next start: finished steps are not run again
//! and the copy goes on from its last verified file. When the last run finished, the next start only checks that the
//! Electron app does not run and compares the fingerprint of the Electron renderer stores (a few file names, sizes and
//! times): when the Electron app was used again after the migration (a rollback), a follow-up run reads its renderer
//! data again.
//!
//! The rollback snapshot must hold the Electron state only. So, until the snapshot step is recorded as done (made, or
//! skipped for lack of space), a run that cannot go on returns [`Outcome::Blocked`], never [`Outcome::Interrupted`]:
//! the app does not open the data folder, and the next start goes on from a folder that nothing else changed. After
//! that step, a failure is `Interrupted` and the app starts.
use std::cell::{Cell, OnceCell};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use codebot_os::safe_storage::{OsCryptKeys, Platform, SystemKeys};

use crate::copy::{self, CopyObserver, CopyState, PlannedFile, Stop};
use crate::electron_lock::{self, ElectronLock};
use crate::fsutil::{RelPath, create_private_dir, sha256_bytes, sha256_file, write_atomic};
use crate::inventory::{self, Category, MIGRATION_DIR};
use crate::report::{CopySummary, DatabaseEntry, Inventory, Report, Totals};
use crate::{browser_profiles, paths, renderer, secrets, sqlite_check};

pub const JOURNAL_FILE: &str = "state.json";
pub const REPORT_JSON: &str = "report.json";
pub const REPORT_TEXT: &str = "report.txt";
pub const LOCK_FILE: &str = "migration.lock";
/// Held by the new app while it runs on the data folder ([`hold_app_lock`]); the restore refuses while it is held.
pub const APP_LOCK_FILE: &str = "app.lock";
pub const SNAPSHOT_DIR: &str = "electron-snapshot";
pub const SCRATCH_DIR: &str = "scratch";
/// `app.getName()` of the Electron app (its Keychain item, keyring entry and KWallet folder).
pub const ELECTRON_APP_NAME: &str = "OpenBot Code";
/// Folders and files only Chromium makes in a used Electron data folder. The app's own files (`codebot.db`) and
/// `Local State` (the Rust `safeStorage` makes it on Windows) are no markers: the new app makes them too.
const ELECTRON_MARKERS: &[&str] = &["Preferences", "Local Storage", "Session Storage", "IndexedDB", "Partitions"];
const JOURNAL_FORMAT: u32 = 1;
/// How many times the copy goes over the files that changed while it ran before it gives up the snapshot.
const COPY_PASSES: usize = 3;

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
    /// The key store refused (for example the user denied the Keychain prompt): the reason. For tests; the system
    /// source gives the same result when the OS refuses.
    Unavailable(String),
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

/// A test callback: it gets the number of files verified so far in this run.
pub type FileHook = Arc<dyn Fn(usize) + Send + Sync>;

/// Hooks for tests: stop a run at a chosen point (as a crash would), pretend the disk is full, make the journal
/// unwritable, change the data while the copy runs, or make a step fail as a bug would.
#[derive(Clone, Default)]
pub struct TestHooks {
    pub stop_after_files: Option<usize>,
    pub stop_after_step: Option<Step>,
    pub free_bytes: Option<u64>,
    /// The copy of the next file fails as on a full disk after this many verified files.
    pub disk_full_after_files: Option<usize>,
    /// Journal writes fail (as on a full disk or a read-only folder) after this many successful ones.
    pub journal_writes: Option<usize>,
    /// Called after each verified file of the copy.
    pub after_file: Option<FileHook>,
    /// This step panics.
    pub panic_in_step: Option<Step>,
    /// The run panics after it took the lock, before the steps (outside the guard of each step).
    pub panic_before_steps: bool,
}

impl std::fmt::Debug for TestHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestHooks")
            .field("stop_after_files", &self.stop_after_files)
            .field("stop_after_step", &self.stop_after_step)
            .field("free_bytes", &self.free_bytes)
            .field("disk_full_after_files", &self.disk_full_after_files)
            .field("journal_writes", &self.journal_writes)
            .field("after_file", &self.after_file.is_some())
            .field("panic_in_step", &self.panic_in_step)
            .field("panic_before_steps", &self.panic_before_steps)
            .finish()
    }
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
    /// Not started or not finished, and nothing is lost; the app must not open the data folder now. The Electron app
    /// runs on the folder (also checked at every start after the migration), another migration runs, the copy has no
    /// room, or the migration cannot write its own folder before the rollback snapshot is made. The text says which
    /// and what to do; the next start tries again.
    Blocked(String),
    /// Stopped part way after the rollback snapshot was settled (or with nothing to protect): the app can start, and
    /// the next start resumes.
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

/// Why a run stops before its end.
enum Halt {
    /// The app must not open the data folder (the text says why).
    Blocked(String),
    /// The run cannot go on now (its own folder cannot be written, ...).
    Failed(String),
    /// A test hook stopped it.
    Hook(String),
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
        KeySource::Unavailable(reason) => Some(Err(reason.clone())),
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

/// The Electron app (or one of its server processes) runs on the folder, unless the options say to ignore it.
fn electron_running(options: &Options) -> Option<String> {
    if options.ignore_electron_lock {
        return None;
    }
    match electron_lock::check(&options.source) {
        ElectronLock::Free => None,
        ElectronLock::Held(why) => Some(format!("the Electron app is running ({why}); quit it, then open this app again")),
        ElectronLock::OtherHost(why) => Some(format!(
            "the data folder is in use on another computer ({why}); quit the app there, or confirm that no other computer uses this folder"
        )),
    }
}

/// Saves the journal while the copy runs, and stops it for a test hook.
struct Saver<'a, 'b> {
    cx: &'a Context<'b>,
    journal: &'a mut Journal,
    since_save: usize,
    last_save: Instant,
    verified: usize,
    stopped_by_hook: bool,
}

impl CopyObserver for Saver<'_, '_> {
    fn verified(&mut self, state: &CopyState, _rel: &RelPath) -> Result<(), Stop> {
        self.verified += 1;
        self.since_save += 1;
        let hooks = &self.cx.options.test_hooks;
        if let Some(hook) = &hooks.after_file {
            hook(self.verified);
        }
        let stop = hooks.stop_after_files.is_some_and(|n| self.verified >= n);
        if stop || self.since_save >= 200 || self.last_save.elapsed().as_secs() >= 1 {
            if let Some(run) = self.journal.runs.last_mut() {
                run.copy = Some(state.clone());
            }
            self.cx.save(self.journal).map_err(Stop::Observer)?;
            self.since_save = 0;
            self.last_save = Instant::now();
        }
        if stop {
            self.stopped_by_hook = true;
            return Err(Stop::Observer("stopped by the test hook".to_owned()));
        }
        Ok(())
    }
}

struct Context<'a> {
    options: &'a Options,
    migration_dir: PathBuf,
    journal_path: PathBuf,
    keys: OnceCell<Option<Result<OsCryptKeys, String>>>,
    journal_writes: Cell<usize>,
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
    fn save(&self, journal: &Journal) -> Result<(), String> {
        let written = self.journal_writes.get();
        if self.options.test_hooks.journal_writes.is_some_and(|n| written >= n) {
            return Err(format!("cannot write the journal {}: no space left on the disk (test hook)", self.journal_path.display()));
        }
        let bytes = serde_json::to_vec(journal).map_err(|e| e.to_string())?;
        write_atomic(&self.journal_path, &bytes).map_err(|e| format!("cannot write the journal {}: {e}", self.journal_path.display()))?;
        self.journal_writes.set(written + 1);
        Ok(())
    }
    /// The outcome of a halted run. Until the snapshot or copy step is done, a failure keeps the data folder closed.
    fn outcome(&self, journal: &Journal, halt: Halt) -> Outcome {
        match halt {
            Halt::Blocked(why) => Outcome::Blocked(why),
            Halt::Hook(why) => Outcome::Interrupted(why),
            Halt::Failed(why) if snapshot_pending(self.options, journal) => Outcome::Blocked(format!(
                "the migration could not save its work before the rollback snapshot was made ({why}); free some disk space or fix the folder's permissions, then open this app again"
            )),
            Halt::Failed(why) => Outcome::Interrupted(why),
        }
    }
}

/// True while the rollback snapshot (or the copy) of the current run is not settled, so the app must not change the
/// data folder yet.
fn snapshot_pending(options: &Options, journal: &Journal) -> bool {
    let wanted = !matches!(options.mode, Mode::InPlace { snapshot: false });
    let Some(run) = journal.runs.last() else {
        return wanted && has_electron_data(&options.source);
    };
    wanted && !run.nothing && !run.follow_up && !run.finished() && !run.steps_done.contains(&Step::Copy)
}

/// Runs the migration (or its quick check when it is done). Safe to call at every start. An internal error (a panic)
/// never ends the caller's thread: it gives `Blocked` while the rollback snapshot is not settled, else `Interrupted`.
pub fn run(options: &Options) -> Outcome {
    let payload = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_guarded(options))) {
        Ok(outcome) => return outcome,
        Err(payload) => payload,
    };
    let text = panic_text(payload.as_ref());
    let pending = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        snapshot_pending(options, &read_journal_quiet(&options.migration_dir().join(JOURNAL_FILE)))
    }))
    .unwrap_or(true);
    if pending {
        Outcome::Blocked(format!(
            "the migration stopped with an internal error before the rollback snapshot was made ({text}); nothing was changed"
        ))
    } else {
        Outcome::Interrupted(format!("the migration stopped with an internal error: {text}"))
    }
}

fn run_guarded(options: &Options) -> Outcome {
    let migration_dir = options.migration_dir();
    let journal_path = migration_dir.join(JOURNAL_FILE);
    let journal = read_journal_quiet(&journal_path);
    if let Some(why) = electron_running(options) {
        return Outcome::Blocked(why);
    }
    if let Some(id) = done_before(&journal, options) {
        return Outcome::AlreadyDone { id };
    }
    let cx = Context { options, migration_dir, journal_path, keys: OnceCell::new(), journal_writes: Cell::new(0) };
    if let Err(error) = create_private_dir(&cx.migration_dir) {
        return cx.outcome(&journal, Halt::Failed(format!("cannot make {}: {error}", cx.migration_dir.display())));
    }
    let lock = match std::fs::File::options().create(true).truncate(false).write(true).open(cx.migration_dir.join(LOCK_FILE)) {
        Ok(file) => file,
        Err(error) => return cx.outcome(&journal, Halt::Failed(format!("cannot open the migration lock: {error}"))),
    };
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Outcome::Blocked("another migration is running".to_owned()),
        Err(std::fs::TryLockError::Error(error)) => {
            return cx.outcome(&journal, Halt::Failed(format!("cannot take the migration lock: {error}")));
        }
    }
    let outcome = run_locked(&cx);
    let _ = std::fs::remove_dir_all(cx.scratch());
    drop(lock);
    outcome
}

/// The id of the last run when it finished and nothing changed since.
fn done_before(journal: &Journal, options: &Options) -> Option<String> {
    let last = journal.runs.last().filter(|r| r.finished())?;
    let same = if last.nothing {
        !has_electron_data(&options.source)
    } else {
        last.renderer_fingerprint.as_deref() == Some(renderer_fingerprint(&options.source, &options.renderer_origin).as_str())
    };
    same.then(|| last.report.id.clone())
}

fn run_locked(cx: &Context<'_>) -> Outcome {
    let options = cx.options;
    let (mut journal, damaged) = read_journal(&cx.journal_path);
    let resuming = journal.runs.last().is_some_and(|r| !r.finished());
    if !resuming {
        if let Some(id) = done_before(&journal, options) {
            return Outcome::AlreadyDone { id };
        }
        let previous = journal.runs.iter().rev().find(|r| r.finished() && !r.nothing).map(|r| r.report.id.clone());
        let mut warnings: Vec<String> = damaged.into_iter().collect();
        let orphan_snapshot = previous.is_none() && matches!(options.mode, Mode::InPlace { snapshot: true }) && folder_has_files(&cx.migration_dir.join(SNAPSHOT_DIR));
        if orphan_snapshot {
            warnings.push(format!(
                "{} holds a snapshot that the journal does not describe; it was kept as it is, and no new snapshot was made over it",
                cx.migration_dir.join(SNAPSHOT_DIR).display()
            ));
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
            warnings,
            ..Report::default()
        };
        let nothing = !has_electron_data(&options.source);
        journal.runs.push(Run {
            report,
            steps_done: Vec::new(),
            follow_up: previous.is_some() || orphan_snapshot,
            nothing,
            copy: None,
            database_secrets: Vec::new(),
            renderer_fingerprint: None,
        });
        if nothing {
            let run = journal.runs.last_mut().expect("pushed");
            run.report.finished_at_ms = Some(now_ms());
            run.steps_done = STEPS.to_vec();
            return match cx.save(&journal) {
                Ok(()) => Outcome::NothingToMigrate,
                Err(error) => Outcome::Interrupted(error),
            };
        }
        if let Err(error) = cx.save(&journal) {
            return cx.outcome(&journal, Halt::Failed(error));
        }
    }
    if options.test_hooks.panic_before_steps {
        panic!("the test hook made the run fail before the steps");
    }
    for step in STEPS {
        if journal.runs.last().is_some_and(|r| r.steps_done.contains(&step)) {
            continue;
        }
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if options.test_hooks.panic_in_step == Some(step) {
                panic!("the test hook made the {step:?} step fail");
            }
            run_step(cx, &mut journal, step)
        }));
        match ran {
            Ok(Some(halt)) => return cx.outcome(&journal, halt),
            Ok(None) => {}
            Err(payload) => {
                let text = panic_text(payload.as_ref());
                if step == Step::Copy && matches!(options.mode, Mode::CopyTo(_)) {
                    return Outcome::Blocked(format!("the copy stopped with an internal error: {text}"));
                }
                step_failed(cx, &mut journal, step, &text);
            }
        }
        let run = journal.runs.last_mut().expect("a run");
        run.steps_done.push(step);
        if let Err(error) = cx.save(&journal) {
            if step == Step::Finish
                && let Some(run) = journal.runs.last_mut()
            {
                run.report.finished_at_ms = None;
            }
            journal.runs.last_mut().expect("a run").steps_done.retain(|s| *s != step);
            return cx.outcome(&journal, Halt::Failed(error));
        }
        if options.test_hooks.stop_after_step == Some(step) {
            return Outcome::Interrupted(format!("stopped after {step:?} by the test hook"));
        }
    }
    let report = journal.runs.last().expect("a run").report.clone();
    if let Some(why) = electron_running(options) {
        return Outcome::Blocked(why);
    }
    Outcome::Migrated(Box::new(report))
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    let text = payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".to_owned());
    text.chars().take(200).collect()
}

/// Records a step that stopped with an internal error (a panic), so the run goes on and the next start does not
/// stop at the same place again. A failed snapshot step leaves no snapshot.
fn step_failed(cx: &Context<'_>, journal: &mut Journal, step: Step, text: &str) {
    let Some(run) = journal.runs.last_mut() else { return };
    run.report.errors.push(format!("the {step:?} step stopped with an internal error: {text}"));
    if step == Step::Renderer {
        run.renderer_fingerprint = Some(renderer_fingerprint(&cx.options.source, &cx.options.renderer_origin));
    }
    if step == Step::Copy {
        if let Mode::InPlace { snapshot: true } = cx.options.mode {
            let _ = std::fs::remove_dir_all(cx.migration_dir.join(SNAPSHOT_DIR));
        }
        run.copy = None;
        let summary = run.report.copy.get_or_insert_with(|| CopySummary { kind: "snapshot".to_owned(), ..CopySummary::default() });
        summary.not_made = Some(format!("no rollback snapshot was made: an internal error: {text}"));
    }
}

/// Runs one step; Some ends the run.
fn run_step(cx: &Context<'_>, journal: &mut Journal, step: Step) -> Option<Halt> {
    let options = cx.options;
    match step {
        Step::Inventory => {
            let (files, unreadable) = walk(&options.source);
            let run = journal.runs.last_mut()?;
            if !unreadable.is_empty() {
                run.report.warnings.push(format!("{} folders or entries cannot be read: {}", unreadable.len(), unreadable.join("; ")));
            }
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
                if source.skipped {
                    warnings.push(format!("the database {} was not checked: {}", file.rel.as_str(), source.quick_check));
                } else if !source.ok() {
                    warnings.push(format!("the database {} of the Electron app is damaged: {}", file.rel.as_str(), source.quick_check));
                }
                if !blobs.is_empty() {
                    sealed.push((file.rel.clone(), blobs));
                }
                let copy = target.as_ref().map(|t| sqlite_check::check(&file.rel.join_to(t), &cx.scratch()));
                if let Some(copy) = &copy
                    && !copy.skipped
                    && !source.skipped
                    && (copy.tables != source.tables || copy.quick_check != source.quick_check)
                {
                    errors.push(format!("the copy of {} differs from the source (tables or row counts)", file.rel.as_str()));
                }
                entries.push(DatabaseEntry { file: file.rel.clone(), source, copy });
            }
            let opened = check_secrets(cx, &[], &sealed);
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
            let mut check = check_secrets(cx, &names, &[]);
            let run = journal.runs.last_mut()?;
            check.files.extend(run.database_secrets.iter().cloned());
            if let Some(Err(reason)) = &check.os_key {
                run.report.warnings.push(format!("the OS key of the Electron app could not be read: {reason}"));
            }
            if let Some(Err(reason)) = &check.key_file {
                run.report.warnings.push(format!("secret-storage.key could not be read: {reason}"));
            }
            let closed = check.sealed() - check.opened();
            if closed > 0 && matches!(check.os_key, Some(Ok(()))) {
                run.report.warnings.push(format!(
                    "{closed} of {} sealed values do not open with the reused keys (the Electron app cannot open them either)",
                    check.sealed()
                ));
            } else if closed > 0 {
                run.report.warnings.push(format!(
                    "{closed} of {} sealed values were not opened, because the keys could not be read; they stay sealed as they are",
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
                return Some(Halt::Failed(format!("cannot write the report: {error}")));
            }
            None
        }
    }
}

/// Opens the sealed values of `names` (paths below the data folder) and `from_databases`. Each data folder of a
/// server on this computer (`local-servers/<id>/`, an Electron data folder of its own) is checked with its own key
/// file and, on Windows, its own `Local State` key.
fn check_secrets(cx: &Context<'_>, names: &[RelPath], from_databases: &[(RelPath, Vec<Vec<u8>>)]) -> secrets::SecretsCheck {
    let source = &cx.options.source;
    let mut roots: BTreeSet<String> = BTreeSet::new();
    roots.insert(String::new());
    for rel in names.iter().chain(from_databases.iter().map(|(r, _)| r)) {
        roots.insert(inventory::data_root(rel));
    }
    let mut total = secrets::SecretsCheck::default();
    for root in roots {
        let within = |rel: &RelPath| -> Option<RelPath> {
            if root.is_empty() {
                (inventory::data_root(rel).is_empty()).then(|| rel.clone())
            } else {
                rel.as_str().strip_prefix(&format!("{root}/")).map(|rest| RelPath(rest.to_owned()))
            }
        };
        let local: Vec<RelPath> = names.iter().filter_map(within).collect();
        let databases: Vec<(RelPath, Vec<Vec<u8>>)> =
            from_databases.iter().filter_map(|(rel, blobs)| within(rel).map(|r| (r, blobs.clone()))).collect();
        let folder = RelPath(root.clone()).join_to(source);
        let keys = if root.is_empty() || !cfg!(windows) {
            secrets::Keys { os: cx.keys().cloned() }
        } else {
            secrets::Keys { os: load_keys(&cx.options.keys, &folder) }
        };
        let check = secrets::check(&folder, &local, &databases, &keys);
        if root.is_empty() {
            total.os_key = check.os_key.clone();
            total.key_file = check.key_file.clone();
        }
        for (rel, found) in check.files {
            let full = if root.is_empty() { rel } else { RelPath(format!("{root}/{}", rel.as_str())) };
            total.files.insert(full, found);
        }
    }
    total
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

fn folder_has_files(dir: &Path) -> bool {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(entry.path()),
                Ok(_) => return true,
                Err(_) => {}
            }
        }
    }
    false
}

fn copy_step(cx: &Context<'_>, journal: &mut Journal) -> Option<Halt> {
    let options = cx.options;
    let follow_up = journal.runs.last()?.follow_up;
    let (kind, dest, wanted): (&str, PathBuf, fn(inventory::Policy) -> bool) = match &options.mode {
        Mode::InPlace { snapshot: false } => return None,
        Mode::InPlace { snapshot: true } => ("snapshot", cx.migration_dir.join(SNAPSHOT_DIR), |p| p.snapshot),
        Mode::CopyTo(target) => ("copy", target.clone(), |p| p.copy),
    };
    let snapshot = kind == "snapshot";
    if follow_up {
        let run = journal.runs.last_mut()?;
        if !snapshot {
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
        Err(error) => return Some(Halt::Failed(format!("cannot list {}: {error}", options.source.display()))),
    };
    let mut state = journal.runs.last_mut()?.copy.take().unwrap_or_default();
    let resumed = !state.done.is_empty();
    replan(&mut state, planned);
    let needed: u64 = state.planned.iter().filter(|p| !state.done.contains_key(&p.rel)).map(|p| p.size).sum();
    let free = options.test_hooks.free_bytes.or_else(|| free_bytes(&dest));
    let mut summary = CopySummary { kind: kind.to_owned(), target: dest.display().to_string(), skipped, ..CopySummary::default() };
    if !summary.skipped.is_empty() {
        let list = summary.skipped.join("; ");
        let run = journal.runs.last_mut()?;
        run.report.warnings.push(format!("the {kind} leaves out {} entries that cannot be read or copied: {list}", summary.skipped.len()));
    }
    if let Some(free) = free
        && free < needed.saturating_add(options.free_space_margin)
    {
        let reason = format!("{needed} bytes are needed, {free} are free (with a margin of {})", options.free_space_margin);
        let run = journal.runs.last_mut()?;
        if !snapshot {
            run.copy = Some(state);
            let _ = cx.save(journal);
            return Some(Halt::Blocked(format!("not enough free disk space for the copy: {reason}")));
        }
        return give_up_snapshot(journal, &dest, summary, format!("no rollback snapshot was made: {reason}"));
    }
    let made = if snapshot { create_private_dir(&dest) } else { create_private_dir(&dest).or_else(|_| std::fs::create_dir_all(&dest)) };
    if let Err(error) = made {
        if snapshot {
            return give_up_snapshot(journal, &dest, summary, format!("no rollback snapshot was made: cannot make {}: {error}", dest.display()));
        }
        return Some(Halt::Failed(format!("cannot make {}: {error}", dest.display())));
    }
    copy::remove_parts(&dest);
    journal.runs.last_mut()?.copy = Some(state.clone());
    if let Err(error) = cx.save(journal) {
        return Some(Halt::Failed(error));
    }
    let mut stable = false;
    for pass in 0..COPY_PASSES {
        let mut saver = Saver { cx, journal, since_save: 0, last_save: Instant::now(), verified: 0, stopped_by_hook: false };
        let result = copy::run(&options.source, &dest, &mut state, &mut saver, options.test_hooks.disk_full_after_files, pass == 0 && resumed);
        let stopped_by_hook = saver.stopped_by_hook;
        journal.runs.last_mut()?.copy = Some(state.clone());
        match result {
            Ok(()) => {}
            Err(Stop::Observer(why)) if stopped_by_hook => {
                let _ = cx.save(journal);
                return Some(Halt::Hook(why));
            }
            Err(Stop::Observer(why) | Stop::Target(why)) => {
                let _ = cx.save(journal);
                return Some(Halt::Failed(why));
            }
            Err(Stop::DiskFull(why)) => {
                copy::remove_parts(&dest);
                if !snapshot {
                    let _ = cx.save(journal);
                    return Some(Halt::Blocked(format!("the disk became full during the copy ({why}); free some disk space, then open the app again")));
                }
                return give_up_snapshot(journal, &dest, summary, format!("no rollback snapshot was made: the disk became full ({why})"));
            }
        }
        if let Some(why) = electron_running(options) {
            let _ = cx.save(journal);
            return Some(Halt::Blocked(format!("{why} (it started during the migration)")));
        }
        let changed = copy::changed_sources(&options.source, &state);
        if changed.is_empty() {
            stable = true;
            break;
        }
        let (planned, skipped) = match copy::plan(&options.source, &include) {
            Ok(plan) => plan,
            Err(error) => return Some(Halt::Failed(format!("cannot list {}: {error}", options.source.display()))),
        };
        for rel in changed {
            state.done.remove(&rel);
        }
        replan(&mut state, planned);
        summary.skipped = skipped;
    }
    if !stable {
        return give_up_snapshot_or_fail(cx, journal, &dest, summary, snapshot);
    }
    let run = journal.runs.last_mut()?;
    for file in &state.planned {
        summary.planned.add(file.size);
        if state.done.contains_key(&file.rel) {
            summary.verified.add(file.size);
        }
    }
    summary.failed = state.failed.clone();
    run.copy = Some(state);
    if !summary.failed.is_empty() {
        let list = summary.failed.keys().map(RelPath::as_str).collect::<Vec<_>>().join(", ");
        if snapshot {
            run.report.warnings.push(format!(
                "the rollback snapshot misses {} files, so a restore of it is refused unless it is forced: {list}",
                summary.failed.len()
            ));
        } else {
            run.report.errors.push(format!("{} files were not copied: {list}", summary.failed.len()));
        }
    }
    run.report.copy = Some(summary);
    None
}

/// Puts a new plan in the state: a verified file that is no longer planned (it is gone) leaves the done list.
fn replan(state: &mut CopyState, planned: Vec<PlannedFile>) {
    let names: BTreeSet<&RelPath> = planned.iter().map(|p| &p.rel).collect();
    state.done.retain(|rel, _| names.contains(rel));
    state.failed.clear();
    state.planned = planned;
}

fn give_up_snapshot_or_fail(cx: &Context<'_>, journal: &mut Journal, dest: &Path, summary: CopySummary, snapshot: bool) -> Option<Halt> {
    let why = "the data kept changing while it was copied";
    if snapshot {
        return give_up_snapshot(journal, dest, summary, format!("no rollback snapshot was made: {why}"));
    }
    let _ = cx.save(journal);
    Some(Halt::Blocked(format!("{why}; quit every program that uses the data folder, then open the app again")))
}

/// The run goes on without a rollback snapshot. A partial snapshot is not consistent, so it is removed (it holds only
/// the migration's own copies; on a full disk this gives the space back) and the restore finds none.
fn give_up_snapshot(journal: &mut Journal, dest: &Path, mut summary: CopySummary, reason: String) -> Option<Halt> {
    if dest.exists()
        && let Err(error) = std::fs::remove_dir_all(dest)
    {
        let run = journal.runs.last_mut()?;
        run.report.warnings.push(format!("the partial snapshot {} could not be removed: {error}", dest.display()));
    }
    let run = journal.runs.last_mut()?;
    run.copy = None;
    run.report.warnings.push(reason.clone());
    summary.not_made = Some(reason);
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

/// Takes the lock that says the new app runs on this data folder; the caller keeps the file open for as long as the
/// app runs (the OS releases the lock when the process ends). Err when another process holds it.
pub fn hold_app_lock(data_folder: &Path) -> Result<std::fs::File, String> {
    let dir = data_folder.join(MIGRATION_DIR);
    create_private_dir(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let file = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(APP_LOCK_FILE))
        .map_err(|e| format!("cannot open the app lock: {e}"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err("the app already runs on this data folder".to_owned()),
        Err(std::fs::TryLockError::Error(error)) => Err(format!("cannot take the app lock: {error}")),
    }
}

/// True while a process holds [`hold_app_lock`] on the folder.
pub fn app_is_running(data_folder: &Path) -> bool {
    let Ok(file) = std::fs::File::options().write(true).open(data_folder.join(MIGRATION_DIR).join(APP_LOCK_FILE)) else {
        return false;
    };
    matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

/// What [`restore_snapshot`] did.
#[derive(Debug, Default, serde::Serialize)]
pub struct Restore {
    pub restored: u32,
    pub unchanged: u32,
    /// Where the files that were replaced went (nothing is deleted).
    pub moved_aside_to: String,
    pub moved_aside: u32,
    /// Files of an incomplete database (a part is missing from the snapshot) that a forced restore left as they are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_alone: Vec<String>,
    pub failed: Vec<String>,
}

/// Options of [`restore_snapshot_with`].
#[derive(Debug, Clone, Copy, Default)]
pub struct RestoreOptions {
    /// Restore a snapshot that misses files: each file it has is put back, except the files of a database whose
    /// main file or side file (`-wal`, `-journal`) is missing from it.
    pub allow_partial: bool,
}

/// Puts the files of the rollback snapshot back in the data folder (support tool, for a rollback after the new app
/// changed a file in a way the Electron app cannot read). Refused while the Electron app or the new app runs, and for
/// a snapshot that is not complete (see [`RestoreOptions::allow_partial`]).
pub fn restore_snapshot(data_folder: &Path) -> Result<Restore, String> {
    restore_snapshot_with(data_folder, RestoreOptions::default())
}

/// [`restore_snapshot`] with options. The current version of every file that is replaced, and the SQLite side files
/// (`-wal`, `-shm`, `-journal`) of each database of the snapshot that the snapshot does not have, go to
/// `migration/before-restore-<time>/`. Files that are not in the snapshot stay.
pub fn restore_snapshot_with(data_folder: &Path, restore: RestoreOptions) -> Result<Restore, String> {
    if let ElectronLock::Held(why) | ElectronLock::OtherHost(why) = electron_lock::check(data_folder) {
        return Err(format!("the data folder is in use ({why})"));
    }
    if app_is_running(data_folder) {
        return Err("the new app runs on this data folder; quit it first".to_owned());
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
    let run = journal
        .runs
        .iter()
        .find(|r| r.copy.is_some() && r.report.mode.starts_with("in-place"))
        .ok_or("there is no rollback snapshot")?;
    let state = run.copy.as_ref().ok_or("there is no rollback snapshot")?;
    let summary = run.report.copy.as_ref();
    let settled = run.steps_done.contains(&Step::Copy) && summary.is_some_and(|s| s.not_made.is_none());
    if !settled {
        return Err("the rollback snapshot was never completed; it cannot be restored".to_owned());
    }
    let missing: Vec<&RelPath> = state.planned.iter().map(|p| &p.rel).filter(|rel| !state.done.contains_key(*rel)).collect();
    if !missing.is_empty() && !restore.allow_partial {
        let list = missing.iter().map(|r| r.as_str()).collect::<Vec<_>>().join(", ");
        return Err(format!("the rollback snapshot misses {} files ({list}); a restore would mix versions; force it to restore the rest", missing.len()));
    }
    let snapshot = migration_dir.join(SNAPSHOT_DIR);
    let aside = migration_dir.join(format!("before-restore-{}", now_ms()));
    let mut out = Restore { moved_aside_to: aside.display().to_string(), ..Restore::default() };
    let in_snapshot = |rel: &str| state.done.contains_key(&RelPath(rel.to_owned()));
    let planned = |rel: &str| state.planned.iter().any(|p| p.rel.as_str() == rel);
    let incomplete_database = |rel: &RelPath| {
        let base = database_base(rel.as_str());
        [base.to_owned(), format!("{base}-wal"), format!("{base}-journal")]
            .iter()
            .any(|name| planned(name) && !in_snapshot(name))
    };
    let move_aside = |item: &RelPath, out: &mut Restore| -> bool {
        let from = item.join_to(data_folder);
        if std::fs::symlink_metadata(&from).is_err() {
            return true;
        }
        let to = item.join_to(&aside);
        let moved = to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::rename(&from, &to));
        match moved {
            Ok(()) => {
                out.moved_aside += 1;
                true
            }
            Err(error) => {
                out.failed.push(format!("{}: cannot move the current file aside: {error}", item.as_str()));
                false
            }
        }
    };
    for (rel, done) in &state.done {
        if !missing.is_empty() && incomplete_database(rel) {
            out.left_alone.push(rel.as_str().to_owned());
            continue;
        }
        let saved = rel.join_to(&snapshot);
        let link = std::fs::read_link(&saved).ok().and_then(|t| t.to_str().map(str::to_owned));
        if link.is_none() && !matches!(sha256_file(&saved), Ok((size, hash)) if size == done.size && hash == done.sha256) {
            out.failed.push(format!("{}: the snapshot copy is damaged", rel.as_str()));
            continue;
        }
        let database = link.is_none() && is_sqlite_file(&saved);
        let stale_sides: Vec<RelPath> = if database {
            ["-wal", "-shm", "-journal"]
                .iter()
                .map(|suffix| format!("{}{suffix}", rel.as_str()))
                .filter(|side| !in_snapshot(side) && std::fs::symlink_metadata(RelPath(side.clone()).join_to(data_folder)).is_ok())
                .map(RelPath)
                .collect()
        } else {
            Vec::new()
        };
        let current = rel.join_to(data_folder);
        let same = match &link {
            Some(target) => std::fs::read_link(&current).is_ok_and(|t| t.to_str() == Some(target.as_str())),
            None => matches!(sha256_file(&current), Ok((size, hash)) if size == done.size && hash == done.sha256),
        };
        let mut ok = true;
        for side in &stale_sides {
            ok &= move_aside(side, &mut out);
        }
        if same {
            out.unchanged += 1;
            continue;
        }
        if !ok || !move_aside(rel, &mut out) {
            continue;
        }
        let file = PlannedFile { rel: rel.clone(), size: done.size, link, modified: None };
        match copy::copy_one(&snapshot, data_folder, &file) {
            Ok(_) => out.restored += 1,
            Err(error) => out.failed.push(format!("{}: {error}", rel.as_str())),
        }
    }
    if out.restored + out.moved_aside > 0
        && let Err(error) = copy::flush_to_disk(data_folder)
    {
        out.failed.push(format!("the restored files could not be flushed to the disk: {error}"));
    }
    drop(lock);
    Ok(out)
}

/// The main file of a SQLite file group (`x.db` for `x.db`, `x.db-wal`, `x.db-shm`, `x.db-journal`).
fn database_base(name: &str) -> &str {
    ["-wal", "-shm", "-journal"].iter().find_map(|suffix| name.strip_suffix(suffix)).unwrap_or(name)
}

fn is_sqlite_file(path: &Path) -> bool {
    let mut head = [0u8; 16];
    std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && inventory::is_sqlite_header(&head)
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
