//! Failure paths of the migration, with faults made for real where the test can (a running process named like the
//! Electron app with Chromium's lock, unreadable folders and files, a read-only data folder, a file written while
//! the copy runs, a damaged journal, damaged Chromium stores) and through the engine's test hooks where it cannot (a
//! full disk, a journal that cannot be written, an internal error). Every test works on a copy of the recorded
//! Electron profile in a temporary folder below a non-ASCII path.
mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use codebot_migrate::chromium::local_storage;
use codebot_migrate::engine::{self, KeySource, Outcome, Step};
use codebot_migrate::indexeddb;
use common::*;

fn snapshot_matches_source(root: &std::path::Path) {
    let source = tree(root);
    let snapshot = tree(&root.join("migration/electron-snapshot"));
    assert!(!snapshot.is_empty());
    for (name, entry) in &snapshot {
        assert_eq!(Some(entry), source.get(name), "{name}");
    }
}

fn complete(report: &codebot_migrate::report::Report) {
    let copy = report.copy.as_ref().expect("a snapshot summary");
    assert_eq!(copy.not_made, None);
    assert!(copy.failed.is_empty(), "{:?}", copy.failed);
    assert_eq!(copy.verified, copy.planned);
}

#[cfg(unix)]
#[test]
fn a_running_electron_app_or_server_process_blocks_every_start_also_after_the_migration() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let before = tree(&root);

    let app = FakeApp::start(&root);
    let why = blocked(engine::run(&options(&root)));
    assert!(why.contains("the Electron app is running") && why.contains("OpenBot Code"), "{why}");
    assert!(!root.join("migration").exists(), "nothing is written while the Electron app runs");
    app.quit();
    let report = migrated(engine::run(&options(&root)));
    assert!(report.ok(), "{}", report.text());

    let again = FakeApp::start(&root);
    blocked(engine::run(&options(&root)));
    again.quit();
    assert!(matches!(engine::run(&options(&root)), Outcome::AlreadyDone { .. }));

    let server = FakeApp::start(&root.join("local-servers/srv-1"));
    let why = blocked(engine::run(&options(&root)));
    assert!(why.contains("local-servers"), "{why}");
    assert!(engine::restore_snapshot(&root).unwrap_err().contains("in use"));
    server.quit();
    assert!(matches!(engine::run(&options(&root)), Outcome::AlreadyDone { .. }));
    assert_eq!(tree(&root), before);
}

#[cfg(unix)]
#[test]
fn an_electron_app_that_starts_during_the_snapshot_keeps_the_folder_closed_until_it_quits() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let before = tree(&root);
    let started: Arc<std::sync::Mutex<Option<FakeApp>>> = Arc::default();
    let mut opts = options(&root);
    let (slot, folder) = (started.clone(), root.clone());
    opts.test_hooks.after_file = Some(Arc::new(move |verified| {
        let mut app = slot.lock().unwrap();
        if verified == 2 && app.is_none() {
            *app = Some(FakeApp::start(&folder));
        }
    }));
    let why = blocked(engine::run(&opts));
    assert!(why.contains("started during the migration"), "{why}");
    started.lock().unwrap().take().expect("the app started").quit();
    assert_eq!(tree(&root), before);

    let report = migrated(engine::run(&options(&root)));
    assert!(report.ok(), "{}", report.text());
    complete(&report);
    snapshot_matches_source(&root);
    assert_eq!(journal(&root)["runs"].as_array().unwrap().len(), 1, "the same run went on");
}

#[test]
fn a_full_disk_during_the_snapshot_leaves_no_partial_snapshot_and_the_app_starts() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let before = tree(&root);
    let mut opts = options(&root);
    opts.test_hooks.disk_full_after_files = Some(3);
    let report = migrated(engine::run(&opts));
    assert!(report.ok(), "{}", report.text());
    let not_made = report.copy.as_ref().and_then(|c| c.not_made.clone()).expect("no snapshot");
    assert!(not_made.contains("the disk became full"), "{not_made}");
    assert!(report.warnings.iter().any(|w| w.contains("the disk became full")), "{:?}", report.warnings);
    assert!(!root.join("migration/electron-snapshot").exists(), "the partial snapshot gives its space back");
    assert_eq!(report.local_storage.as_ref().unwrap().keys, 361, "the renderer data is still extracted");
    assert_eq!(report.backdrops.as_ref().unwrap().extracted, 2);
    assert_eq!(tree(&root), before);
    assert!(engine::restore_snapshot(&root).unwrap_err().contains("no rollback snapshot"));
    assert!(matches!(engine::run(&options(&root)), Outcome::AlreadyDone { .. }));
}

#[test]
fn a_journal_that_cannot_be_written_before_the_snapshot_keeps_the_folder_closed() {
    for allowed in 0..4 {
        let parent = tempfile::tempdir().unwrap();
        let root = profile(parent.path());
        make_app_data(&root, 5);
        let before = tree(&root);
        let mut opts = options(&root);
        opts.test_hooks.journal_writes = Some(allowed);
        let why = blocked(engine::run(&opts));
        assert!(why.contains("could not save its work before the rollback snapshot"), "{allowed}: {why}");
        assert_eq!(tree(&root), before, "{allowed}");
        let report = migrated(engine::run(&options(&root)));
        assert!(report.ok(), "{allowed}: {}", report.text());
        complete(&report);
        snapshot_matches_source(&root);
    }
}

#[test]
fn after_the_snapshot_a_failure_lets_the_app_start_and_the_next_start_finishes() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let mut stop = options(&root);
    stop.test_hooks.stop_after_step = Some(Step::Copy);
    assert!(matches!(engine::run(&stop), Outcome::Interrupted(_)));
    let mut full = options(&root);
    full.test_hooks.journal_writes = Some(0);
    match engine::run(&full) {
        Outcome::Interrupted(why) => assert!(why.contains("cannot write the journal"), "{why}"),
        other => panic!("the snapshot is made, so the app may start: {other:?}"),
    }
    assert!(!root.join("migration/scratch").exists(), "no copy of a database or cookie store stays behind");
    let report = migrated(engine::run(&options(&root)));
    assert!(report.ok(), "{}", report.text());
    complete(&report);
    assert_eq!(journal(&root)["runs"].as_array().unwrap().len(), 1);
}

/// Gives read access back when the test ends, so the temporary folder can be removed.
#[cfg(unix)]
struct Unlock(Vec<(std::path::PathBuf, u32)>);

#[cfg(unix)]
impl Unlock {
    fn set(&mut self, path: &std::path::Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        let old = std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        self.0.push((path.to_path_buf(), old));
    }
}

#[cfg(unix)]
impl Drop for Unlock {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        for (path, mode) in self.0.drain(..).rev() {
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode));
        }
    }
}

#[cfg(unix)]
fn running_as_root() -> bool {
    nix::unistd::Uid::effective().is_root()
}

#[cfg(unix)]
#[test]
fn an_unreadable_folder_or_file_does_not_stop_the_migration() {
    if running_as_root() {
        return;
    }
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    std::fs::create_dir_all(root.join("agent-duplications/locked")).unwrap();
    std::fs::write(root.join("agent-duplications/locked/a.json"), "{}").unwrap();
    std::fs::write(root.join("codebot-locked-v1.json"), "{\"x\":1}").unwrap();
    let mut unlock = Unlock(Vec::new());
    unlock.set(&root.join("agent-duplications/locked"), 0o000);
    unlock.set(&root.join("codebot-locked-v1.json"), 0o000);
    let before = tree_without(&root, &["agent-duplications/locked", "codebot-locked-v1.json"]);

    let report = migrated(engine::run(&options(&root)));
    assert!(report.ok(), "{}", report.text());
    let copy = report.copy.as_ref().unwrap();
    assert!(copy.skipped.iter().any(|s| s.starts_with("agent-duplications/locked")), "{:?}", copy.skipped);
    assert!(copy.failed.keys().any(|k| k.as_str() == "codebot-locked-v1.json"), "{:?}", copy.failed);
    assert!(report.warnings.iter().any(|w| w.contains("agent-duplications/locked")), "{:?}", report.warnings);
    assert_eq!(report.local_storage.as_ref().unwrap().keys, 361);
    assert_eq!(report.backdrops.as_ref().unwrap().extracted, 2);
    assert_eq!(tree_without(&root, &["agent-duplications/locked", "codebot-locked-v1.json"]), before);

    let refused = engine::restore_snapshot(&root).unwrap_err();
    assert!(refused.contains("misses 1 files") && refused.contains("codebot-locked-v1.json"), "{refused}");
    std::fs::write(root.join("custom-agents.json"), "{\"changed\":true}").unwrap();
    let done = engine::restore_snapshot_with(&root, engine::RestoreOptions { allow_partial: true }).unwrap();
    assert!(done.failed.is_empty(), "{:?}", done.failed);
    assert_eq!(done.restored, 1);
    assert_eq!(tree_without(&root, &["agent-duplications/locked", "codebot-locked-v1.json"]), before);
}

#[cfg(unix)]
fn tree_without(root: &std::path::Path, left_out: &[&str]) -> std::collections::BTreeMap<String, (u64, String)> {
    let mut stack = vec![root.to_path_buf()];
    let mut out = std::collections::BTreeMap::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let rel = entry.path().strip_prefix(root).unwrap().to_string_lossy().into_owned();
            if rel == "migration" || left_out.contains(&rel.as_str()) {
                continue;
            }
            let kind = entry.file_type().unwrap();
            if kind.is_symlink() {
                out.insert(rel, (0, std::fs::read_link(entry.path()).unwrap().to_string_lossy().into_owned()));
            } else if kind.is_dir() {
                stack.push(entry.path());
            } else {
                out.insert(rel, codebot_migrate::fsutil::sha256_file(&entry.path()).unwrap());
            }
        }
    }
    out
}

#[cfg(unix)]
#[test]
fn a_read_only_data_folder_keeps_the_app_out_until_it_can_be_written() {
    if running_as_root() {
        return;
    }
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let before = tree(&root);
    let mut unlock = Unlock(Vec::new());
    unlock.set(&root, 0o555);
    let why = blocked(engine::run(&options(&root)));
    assert!(why.contains("cannot make") && why.contains("migration"), "{why}");
    drop(unlock);
    assert_eq!(tree(&root), before);
    let report = migrated(engine::run(&options(&root)));
    complete(&report);
}

#[cfg(unix)]
#[test]
fn read_only_app_files_are_snapshotted_and_restored() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let mut unlock = Unlock(Vec::new());
    unlock.set(&root.join("codebot-settings-v1.json"), 0o444);
    let before = tree(&root);
    let report = migrated(engine::run(&options(&root)));
    complete(&report);
    snapshot_matches_source(&root);
    unlock.set(&root.join("codebot-settings-v1.json"), 0o644);
    std::fs::write(root.join("codebot-settings-v1.json"), "{\"theme\":\"light\"}").unwrap();
    let done = engine::restore_snapshot(&root).unwrap();
    assert!(done.failed.is_empty(), "{:?}", done.failed);
    assert_eq!(tree(&root), before);
}

#[test]
fn a_file_written_during_the_copy_is_copied_again() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let written = Arc::new(AtomicBool::new(false));
    let mut opts = options(&root);
    let (flag, file) = (written.clone(), root.join("Local State"));
    opts.test_hooks.after_file = Some(Arc::new(move |_| {
        if !flag.swap(true, Ordering::SeqCst) {
            let mut text = std::fs::read(&file).unwrap();
            text.extend_from_slice(b" ");
            std::fs::write(&file, text).unwrap();
        }
    }));
    let report = migrated(engine::run(&opts));
    assert!(written.load(Ordering::SeqCst));
    assert!(report.ok(), "{}", report.text());
    complete(&report);
    snapshot_matches_source(&root);
}

#[test]
fn a_file_that_keeps_changing_gives_up_the_snapshot() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let mut opts = options(&root);
    let file = root.join("codebot-settings-v1.json");
    opts.test_hooks.after_file = Some(Arc::new(move |_| {
        let mut text = std::fs::read(&file).unwrap();
        text.push(b' ');
        std::fs::write(&file, text).unwrap();
    }));
    let report = migrated(engine::run(&opts));
    assert!(report.ok(), "{}", report.text());
    let not_made = report.copy.as_ref().and_then(|c| c.not_made.clone()).expect("no snapshot");
    assert!(not_made.contains("kept changing"), "{not_made}");
    assert!(!root.join("migration/electron-snapshot").exists());
    assert!(engine::restore_snapshot(&root).is_err());
}

#[test]
fn keychain_access_denied_finishes_without_opening_or_leaking_anything() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let before = tree(&root);
    let mut opts = options(&root);
    opts.keys = KeySource::Unavailable("User interaction is not allowed.".to_owned());
    let report = migrated(engine::run(&opts));
    assert!(report.ok(), "{}", report.text());
    let secrets = report.secrets.as_ref().unwrap();
    assert_eq!(secrets.os_key, Some(Err("User interaction is not allowed.".to_owned())));
    assert_eq!(secrets.opened(), 1, "only the obk1 value opens (its key file is readable)");
    assert!(secrets.sealed() > electron_sealed().len() as u32);
    assert!(report.warnings.iter().any(|w| w.contains("the OS key of the Electron app could not be read")), "{:?}", report.warnings);
    assert!(report.warnings.iter().any(|w| w.contains("because the keys could not be read")), "{:?}", report.warnings);
    assert!(!report.warnings.iter().any(|w| w.contains("cannot open them either")), "{:?}", report.warnings);
    assert_eq!(report.browser_partitions[0].cookies_opened, None);
    assert_eq!(tree(&root), before);
    let mut written = String::new();
    for name in ["migration/report.json", "migration/report.txt", "migration/state.json"] {
        written.push_str(&std::fs::read_to_string(root.join(name)).unwrap());
    }
    let mut secrets_in_data: Vec<String> = electron_sealed().into_iter().map(|(plain, _)| plain).filter(|p| p.len() > 3).collect();
    secrets_in_data.extend(["proxy-pass", "vault record", "plain-text-login", "session-changed"].map(str::to_owned));
    for secret in secrets_in_data {
        assert!(!written.contains(&secret), "{secret:?} leaked");
    }
}

#[test]
fn a_step_that_fails_inside_is_recorded_once_and_the_run_goes_on() {
    for step in [Step::Copy, Step::Databases, Step::Renderer] {
        let parent = tempfile::tempdir().unwrap();
        let root = profile(parent.path());
        make_app_data(&root, 5);
        let mut opts = options(&root);
        opts.test_hooks.panic_in_step = Some(step);
        let report = migrated(engine::run(&opts));
        assert!(report.errors.iter().any(|e| e.contains(&format!("the {step:?} step stopped with an internal error"))), "{step:?}: {:?}", report.errors);
        match step {
            Step::Copy => {
                assert!(report.copy.as_ref().unwrap().not_made.is_some());
                assert!(!root.join("migration/electron-snapshot").exists());
                assert!(engine::restore_snapshot(&root).is_err());
            }
            Step::Renderer => assert!(report.local_storage.is_none()),
            _ => complete(&report),
        }
        assert!(matches!(engine::run(&options(&root)), Outcome::AlreadyDone { .. }), "{step:?}: not run again at every start");
    }
}

#[test]
fn a_damaged_journal_never_lets_a_new_snapshot_replace_the_first_one() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let before = tree(&root);
    migrated(engine::run(&options(&root)));
    let first = tree(&root.join("migration/electron-snapshot"));
    std::fs::write(root.join("custom-agents.json"), "{\"written by\":\"the new app\"}").unwrap();
    std::fs::write(root.join("Local Storage/leveldb/000009.log"), b"").unwrap();
    std::fs::write(root.join("migration/state.json"), "{\"format\":1,\"runs\":[{\"rep").unwrap();
    let report = migrated(engine::run(&options(&root)));
    assert!(report.warnings.iter().any(|w| w.contains("journal was damaged")), "{:?}", report.warnings);
    assert!(report.warnings.iter().any(|w| w.contains("does not describe")), "{:?}", report.warnings);
    assert!(report.copy.is_none());
    assert_eq!(tree(&root.join("migration/electron-snapshot")), first);
    assert_eq!(first.get("custom-agents.json"), before.get("custom-agents.json"));
}

#[test]
fn restore_refuses_while_the_new_app_runs_and_moves_a_stale_wal_aside() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let before = tree(&root);
    migrated(engine::run(&options(&root)));
    let app = engine::hold_app_lock(&root).unwrap();
    assert!(engine::hold_app_lock(&root).is_err());
    assert!(engine::app_is_running(&root));
    assert!(engine::restore_snapshot(&root).unwrap_err().contains("the new app runs"));
    drop(app);
    assert!(!engine::app_is_running(&root));
    std::fs::write(root.join("whatsapp/store-1.db-wal"), b"pages the new app wrote and did not check in").unwrap();
    let done = engine::restore_snapshot(&root).unwrap();
    assert!(done.failed.is_empty(), "{:?}", done.failed);
    assert_eq!((done.restored, done.moved_aside), (0, 1));
    assert_eq!(tree(&root), before);
    let aside = std::path::PathBuf::from(&done.moved_aside_to);
    assert!(aside.join("whatsapp/store-1.db-wal").is_file());
}

#[cfg(unix)]
#[test]
fn a_forced_restore_of_an_incomplete_snapshot_leaves_incomplete_databases_alone() {
    if running_as_root() {
        return;
    }
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let mut unlock = Unlock(Vec::new());
    unlock.set(&root.join("codebot.db-wal"), 0o000);
    let report = migrated(engine::run(&options(&root)));
    assert!(report.warnings.iter().any(|w| w.contains("the database codebot.db was not checked")), "{:?}", report.warnings);
    drop(unlock);
    let original_agents = std::fs::read(root.join("custom-agents.json")).unwrap();
    std::fs::write(root.join("custom-agents.json"), "{\"changed\":true}").unwrap();
    std::fs::write(root.join("codebot.db"), "upgraded by the new app").unwrap();
    let refused = engine::restore_snapshot(&root).unwrap_err();
    assert!(refused.contains("codebot.db-wal"), "{refused}");
    let done = engine::restore_snapshot_with(&root, engine::RestoreOptions { allow_partial: true }).unwrap();
    assert!(done.failed.is_empty(), "{:?}", done.failed);
    assert!(done.left_alone.contains(&"codebot.db".to_owned()) && done.left_alone.contains(&"codebot.db-shm".to_owned()), "{:?}", done.left_alone);
    assert_eq!(std::fs::read(root.join("custom-agents.json")).unwrap(), original_agents);
    assert_eq!(std::fs::read_to_string(root.join("codebot.db")).unwrap(), "upgraded by the new app");
}

#[cfg(unix)]
#[test]
fn going_back_to_the_electron_app_and_forward_again_keeps_the_first_snapshot() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let first = migrated(engine::run(&options(&root)));
    let snapshot = tree(&root.join("migration/electron-snapshot"));
    std::fs::write(root.join("codebot-settings-v1.json"), "{\"theme\":\"set in the new app\"}").unwrap();
    let electron = FakeApp::start(&root);
    blocked(engine::run(&options(&root)));
    std::fs::write(root.join("codebot-settings-v1.json"), "{\"theme\":\"set in the Electron app\"}").unwrap();
    std::fs::write(root.join("Local Storage/leveldb/000010.log"), b"").unwrap();
    electron.quit();
    let second = migrated(engine::run(&options(&root)));
    assert_eq!(second.follow_up_of.as_deref(), Some(first.id.as_str()));
    assert!(second.copy.is_none());
    assert_eq!(tree(&root.join("migration/electron-snapshot")), snapshot, "the first snapshot stays");
    assert!(matches!(engine::run(&options(&root)), Outcome::AlreadyDone { id } if id == second.id));
}

/// A small, repeatable random source for the damaged-store test.
struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % (n.max(1) as u64)).unwrap()
    }
}

#[test]
fn damaged_chromium_stores_never_stop_the_readers() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path().join("CodeBot");
    copy_tree(&fixture(), &root);
    let mut files = Vec::new();
    for folder in ["Local Storage/leveldb", "IndexedDB/codebot-app_app_0.indexeddb.leveldb"] {
        for entry in std::fs::read_dir(root.join(folder)).unwrap() {
            let path = entry.unwrap().path();
            let original = std::fs::read(&path).unwrap();
            if !original.is_empty() {
                files.push((path, original));
            }
        }
    }
    let mut random = XorShift(0x9e37_79b9_7f4a_7c15);
    for round in 0..300 {
        let (path, original) = &files[random.below(files.len())];
        let mut bytes = original.clone();
        match random.below(4) {
            0 => {
                for _ in 0..=random.below(16) {
                    let at = random.below(bytes.len());
                    bytes[at] ^= u8::try_from(1 + random.below(255)).unwrap();
                }
            }
            1 => bytes.truncate(random.below(bytes.len())),
            2 => {
                let at = random.below(bytes.len());
                let end = (at + 1 + random.below(512)).min(bytes.len());
                bytes[at..end].fill(0);
            }
            _ => {
                let at = random.below(bytes.len());
                let end = (at + 1 + random.below(64)).min(bytes.len());
                bytes[at..end].fill(0xff);
            }
        }
        std::fs::write(path, &bytes).unwrap();
        let read = std::panic::catch_unwind(|| {
            let _ = local_storage::read(&root.join("Local Storage/leveldb"));
            let _ = indexeddb::read_backdrops(&root, ORIGIN);
        });
        std::fs::write(path, original).unwrap();
        assert!(read.is_ok(), "round {round}: a damaged {} stopped the reader", path.display());
    }
}

#[test]
#[ignore = "about 5 000 files; run with --ignored to see the time per file"]
fn many_small_files_are_snapshotted_in_reasonable_time() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    for i in 0..5_000 {
        let path = root.join(format!("local-skills/skill-{}/file-{i}.md", i % 50));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("# skill file {i}\n")).unwrap();
    }
    let started = std::time::Instant::now();
    let report = migrated(engine::run(&options(&root)));
    let took = started.elapsed();
    eprintln!("{} files snapshotted in {took:?}", report.copy.as_ref().unwrap().verified.files);
    complete(&report);
    assert!(took < std::time::Duration::from_secs(20), "{took:?} (about 3 s on an M-series Mac; a full sync per file takes 40 s)");
}

#[test]
fn an_internal_error_outside_the_steps_keeps_the_folder_closed_until_the_snapshot_is_made() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let before = tree(&root);
    let mut opts = options(&root);
    opts.test_hooks.panic_before_steps = true;
    let why = blocked(engine::run(&opts));
    assert!(why.contains("internal error before the rollback snapshot"), "{why}");
    assert_eq!(tree(&root), before);

    let mut stop = options(&root);
    stop.test_hooks.stop_after_step = Some(Step::Copy);
    assert!(matches!(engine::run(&stop), Outcome::Interrupted(_)));
    match engine::run(&opts) {
        Outcome::Interrupted(why) => assert!(why.contains("internal error"), "{why}"),
        other => panic!("the snapshot is made, so the app may start: {other:?}"),
    }
    let report = migrated(engine::run(&options(&root)));
    assert!(report.ok(), "{}", report.text());
    complete(&report);
    snapshot_matches_source(&root);
}

#[cfg(unix)]
#[test]
fn server_data_folders_and_links_are_handled() {
    use base64::Engine;
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let server = root.join("local-servers/srv-1");
    std::fs::create_dir_all(server.join("Local Storage/leveldb")).unwrap();
    let server_key = [4u8; 32];
    std::fs::write(server.join("secret-storage.key"), b64(&server_key)).unwrap();
    let sealed = codebot_os::safe_storage::crypto::obk1_seal(&server_key, b"server vault record", None);
    std::fs::write(server.join("codebot-vault-v1.json"), serde_json::json!({ "record": b64(&sealed) }).to_string()).unwrap();
    std::fs::write(server.join("custom-agents.json"), serde_json::json!({ "x": electron_sealed()[2].1 }).to_string()).unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("not-app-data.txt"), "outside the data folder").unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("linked-folder")).unwrap();
    std::os::unix::fs::symlink(".", root.join("loop")).unwrap();
    std::os::unix::fs::symlink("does-not-exist", root.join("dangling")).unwrap();
    let before = tree(&root);

    let report = migrated(engine::run(&options(&root)));
    assert!(report.ok(), "{}", report.text());
    complete(&report);
    let secrets = report.secrets.as_ref().unwrap();
    let file = |name: &str| secrets.files.get(&codebot_migrate::fsutil::RelPath(name.to_owned())).cloned().unwrap_or_default();
    assert_eq!((file("local-servers/srv-1/codebot-vault-v1.json").sealed, file("local-servers/srv-1/codebot-vault-v1.json").opened), (1, 1));
    assert_eq!(file("local-servers/srv-1/custom-agents.json").opened, 1);
    assert_eq!(file("codebot-vault-v1.json").opened, 1, "the main key file opens the main vault only");
    let snapshot = root.join("migration/electron-snapshot");
    for link in ["linked-folder", "loop", "dangling"] {
        let meta = std::fs::symlink_metadata(snapshot.join(link)).unwrap();
        assert!(meta.file_type().is_symlink(), "{link} is kept as a link");
        assert_eq!(std::fs::read_link(snapshot.join(link)).unwrap(), std::fs::read_link(root.join(link)).unwrap());
    }
    assert!(snapshot.join("local-servers/srv-1/codebot-vault-v1.json").is_file());
    assert_eq!(tree(&root), before);
    assert_eq!(std::fs::read_to_string(outside.path().join("not-app-data.txt")).unwrap(), "outside the data folder");

    std::fs::write(server.join("custom-agents.json"), "{}").unwrap();
    std::fs::remove_file(root.join("dangling")).unwrap();
    let done = engine::restore_snapshot(&root).unwrap();
    assert!(done.failed.is_empty(), "{:?}", done.failed);
    assert_eq!(tree(&root), before);
}
