//! End-to-end tests of the migration on a real Electron profile (`tests/fixtures/electron-profile`, recorded with
//! `record-electron-profile.mjs` by Electron 45) plus app data made here the way the app writes it, with real
//! Electron `safeStorage` values (`crates/os/tests/fixtures/safe_storage/electron-macos.json`, mock Keychain
//! password). Every test works on a copy in a temporary folder.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use codebot_migrate::chromium::{cookies, local_storage};
use codebot_migrate::engine::{self, KeySource, Mode, Options, Outcome, Step, TestHooks};
use codebot_migrate::fsutil::sha256_file;
use codebot_migrate::js_string::JsString;
use codebot_migrate::{browser_profiles, indexeddb, renderer};
use codebot_os::safe_storage::{OsCryptKeys, Platform, crypto, test_keys};
use rusqlite::Connection;
use serde_json::Value;

const ORIGIN: &str = "codebot-app://app";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/electron-profile")
}

fn expected() -> Value {
    serde_json::from_slice(&std::fs::read(fixture().join("expected.json")).unwrap()).unwrap()
}

fn keys() -> OsCryptKeys {
    test_keys(Platform::Mac, "mock_password")
}

/// Real Electron `safeStorage.encryptString` output (base64) and the plain text.
fn electron_sealed() -> Vec<(String, String)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../os/tests/fixtures/safe_storage/electron-macos.json");
    let fixture: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    fixture["encrypt"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| !e["value"].as_str().unwrap_or("").is_empty())
        .map(|e| (e["plain"].as_str().unwrap().to_owned(), e["value"].as_str().unwrap().to_owned()))
        .collect()
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Size and SHA-256 of every file below `root` (links: their target), outside the migration folder.
fn tree(root: &Path) -> BTreeMap<String, (u64, String)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let rel = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            if rel == "migration" {
                continue;
            }
            let kind = entry.file_type().unwrap();
            if kind.is_symlink() {
                out.insert(rel, (0, std::fs::read_link(&path).unwrap().to_string_lossy().into_owned()));
            } else if kind.is_dir() {
                stack.push(path);
            } else {
                out.insert(rel, sha256_file(&path).unwrap());
            }
        }
    }
    out
}

/// App data as the Electron app leaves it, next to the recorded Chromium profile.
fn make_app_data(root: &Path, big_db_rows: usize) {
    let keys = keys();
    let sealed = electron_sealed();
    let db = Connection::open(root.join("codebot.db")).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; PRAGMA user_version=62;
         CREATE TABLE threads(id TEXT PRIMARY KEY, title TEXT);
         CREATE TABLE messages(id INTEGER PRIMARY KEY, thread TEXT, body BLOB);
         CREATE TABLE browser_proxies(proxy_id TEXT PRIMARY KEY, username TEXT, password BLOB);",
    )
    .unwrap();
    db.execute("INSERT INTO threads VALUES ('t1', 'Thread ünï 😀')", []).unwrap();
    db.execute("INSERT INTO browser_proxies VALUES ('p1', 'user', ?1)", [keys.encrypt(b"proxy-pass").unwrap()]).unwrap();
    db.execute("INSERT INTO browser_proxies VALUES ('p2', NULL, NULL)", []).unwrap();
    let tx = db.unchecked_transaction().unwrap();
    for i in 0..big_db_rows {
        tx.execute("INSERT INTO messages(thread, body) VALUES ('t1', randomblob(1000 + ?1 % 3000))", [i64::try_from(i).unwrap()]).unwrap();
    }
    tx.commit().unwrap();
    // Keep the connection open: the WAL stays as the app leaves it while it runs (rows only in the WAL).
    std::mem::forget(db);
    let store = serde_json::json!({
        "version": 1,
        "agents": sealed.iter().enumerate().map(|(i, (_, v))| serde_json::json!({"id": format!("a{i}"), "sealed": v})).collect::<Vec<_>>(),
    });
    std::fs::write(root.join("custom-agents.json"), serde_json::to_vec_pretty(&store).unwrap()).unwrap();
    std::fs::write(root.join("codebot-central-auth-v1.bin"), &sealed[1].1).unwrap();
    let file_key = [9u8; 32];
    use base64::Engine;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    std::fs::write(root.join("secret-storage.key"), b64(&file_key)).unwrap();
    let obk1 = crypto::obk1_seal(&file_key, b"vault record", None);
    std::fs::write(root.join("codebot-vault-v1.json"), serde_json::json!({"record": b64(&obk1)}).to_string()).unwrap();
    std::fs::write(root.join("codebot-settings-v1.json"), r#"{"theme":"dark","fontSize":14}"#).unwrap();
    std::fs::write(root.join("remote-desktop-login-window.json"), r#"{"password":"plain-text-login"}"#).unwrap();
    for (path, bytes) in [
        ("avatars/agents/ünï 😀.png", vec![0x89, b'P', b'N', b'G', 0, 1, 2]),
        ("whatsapp/store-1.db", Vec::new()),
        ("logs/main/main.log", b"log line\n".to_vec()),
        ("runtimes/whisper/model.bin", vec![5; 4096]),
        ("Code Cache/js/index", vec![1; 100]),
        ("remote-attachments/cached.bin", vec![2; 100]),
        ("provider-state/opencode/codebot-agent-defaults.json", b"{}".to_vec()),
        ("provider-state/bitwarden-cli/bw", vec![7; 100]),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if !bytes.is_empty() || !path.exists() {
            std::fs::write(path, bytes).unwrap();
        }
    }
    let wa = Connection::open(root.join("whatsapp/store-1.db")).unwrap();
    wa.execute_batch("CREATE TABLE kv(k TEXT, v TEXT); INSERT INTO kv VALUES ('a', 'b');").unwrap();
    drop(wa);
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::OsStr::from_bytes(b"draft-\xff\xfe.txt");
        std::fs::create_dir_all(root.join("attachment-drafts")).unwrap();
        // APFS refuses names that are not UTF-8 (EILSEQ); ext4 and most Linux file systems take them.
        if let Err(error) = std::fs::write(root.join("attachment-drafts").join(name), b"not utf-8 name") {
            assert_eq!(error.raw_os_error(), Some(nix::libc::EILSEQ), "{error}");
        }
        std::os::unix::fs::symlink("custom-agents.json", root.join("agents-link")).unwrap();
    }
}

fn profile(parent: &Path) -> PathBuf {
    let root = parent.join("Ünïcødé 用户 😀").join("CodeBot");
    copy_tree(&fixture(), &root);
    std::fs::remove_file(root.join("expected.json")).unwrap();
    root
}

fn options(source: &Path) -> Options {
    let mut options = Options::in_place(source.to_path_buf());
    options.keys = KeySource::Given(keys());
    options.free_space_margin = 0;
    options
}

fn migrated(outcome: Outcome) -> Box<codebot_migrate::report::Report> {
    match outcome {
        Outcome::Migrated(report) => report,
        other => panic!("not migrated: {other:?}"),
    }
}

fn units(value: &Value) -> Vec<u16> {
    value.as_array().unwrap().iter().map(|u| u16::try_from(u.as_u64().unwrap()).unwrap()).collect()
}

#[test]
fn local_storage_of_the_real_profile_matches_what_electron_reported() {
    let expected = expected();
    let read = local_storage::read(&fixture().join("Local Storage/leveldb")).unwrap();
    assert!(read.problems.is_empty(), "{:?}", read.problems);
    assert!(read.used_manifest);
    let items = read.origin(ORIGIN).expect("the app origin");
    assert_eq!(items.len() as u64, expected["localKeys"].as_u64().unwrap());
    for entry in expected["localUnits"].as_array().unwrap() {
        let key = JsString(units(&entry["key"]));
        let value = items.get(&key).unwrap_or_else(|| panic!("missing key {}", key.to_string_lossy()));
        if entry["value"].is_array() {
            assert_eq!(value.0, units(&entry["value"]), "value of {}", key.to_string_lossy());
        } else {
            assert_eq!(value.len() as u64, entry["value"]["length"].as_u64().unwrap());
            let hash = codebot_migrate::fsutil::sha256_bytes(&value.utf16le_bytes());
            assert_eq!(hash, expected["bigSha256"].as_str().unwrap());
        }
    }
    assert!(!items.contains_key(&JsString::from_str_units("codebot:to-delete")));
    assert_eq!(items[&JsString::from_str_units("codebot:to-change")].to_string_lossy(), "second value");
    assert!(items[&JsString::from_str_units("codebot:lone-surrogate")].has_lone_surrogate());
}

#[test]
fn backdrops_of_the_real_profile_match_what_electron_reported() {
    let expected = expected();
    let read = indexeddb::read_backdrops(&fixture(), ORIGIN).unwrap();
    assert!(read.problems.is_empty(), "{:?}", read.problems);
    let want = expected["backdrops"].as_array().unwrap();
    assert_eq!(read.backdrops.len(), want.len());
    for record in want {
        let id = record["id"].as_str().unwrap();
        let got = read.backdrops.iter().find(|b| b.id == id).unwrap_or_else(|| panic!("missing backdrop {id}"));
        assert_eq!(got.name, record["name"].as_str().unwrap());
        assert_eq!(got.kind, record["kind"].as_str().unwrap());
        assert_eq!(got.mime_type, record["mimeType"].as_str().unwrap());
        assert_eq!(got.created_at, record["createdAt"].as_f64().unwrap());
        assert_eq!(got.size, record["size"].as_u64().unwrap());
        assert_eq!(sha256_file(&got.blob_path).unwrap().1, record["sha256"].as_str().unwrap());
    }
    assert!(read.backdrops.iter().all(|b| b.id != "backdrop-removed"));
}

#[test]
fn cookies_and_site_storage_of_the_real_partition_match_what_electron_reported() {
    let expected = expected();
    let scratch = tempfile::tempdir().unwrap();
    let partition = fixture().join("Partitions/codebot-browser-profile-fixture");
    let read = cookies::read(&cookies::database_path(&partition).unwrap(), scratch.path(), Some(&keys())).unwrap();
    assert!(read.failed.is_empty(), "{:?}", read.failed);
    assert!(read.version >= 24);
    let want = expected["cookies"].as_array().unwrap();
    assert_eq!(read.cookies.len(), want.len());
    for cookie in want {
        let name = cookie["name"].as_str().unwrap();
        let got = read.cookies.iter().find(|c| c.name == name).unwrap();
        assert_eq!(got.value, cookie["value"].as_str().unwrap());
        assert_eq!(got.domain, cookie["domain"].as_str().unwrap());
        assert_eq!(got.host_only, !cookie["domain"].as_str().unwrap().starts_with('.'));
        assert_eq!(got.path, cookie["path"].as_str().unwrap());
        assert_eq!(got.secure, cookie["secure"].as_bool().unwrap());
        assert_eq!(got.http_only, cookie["httpOnly"].as_bool().unwrap());
        let same_site = match cookie["sameSite"].as_str().unwrap() {
            "strict" => Some("Strict"),
            "lax" => Some("Lax"),
            "no_restriction" => Some("None"),
            _ => None,
        };
        assert_eq!(got.same_site, same_site);
        assert!((got.expires.unwrap() - cookie["expirationDate"].as_f64().unwrap()).abs() < 0.001);
    }
    let site = local_storage::read(&partition.join("Local Storage/leveldb")).unwrap();
    let items = site.origin("https://example.test").unwrap();
    assert_eq!(items[&JsString::from_str_units("token")].to_string_lossy(), "site-token-123");
    assert_eq!(items[&JsString::from_str_units("ünï")].to_string_lossy(), "✓");
}

#[test]
fn a_full_in_place_run_keeps_the_electron_data_and_checks_everything() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 300);
    let before = tree(&root);
    let report = migrated(engine::run(&options(&root)));
    assert!(report.ok(), "{}", report.text());
    assert_eq!(tree(&root), before, "the Electron data changed");

    let inventory = report.inventory.as_ref().unwrap();
    assert!(inventory.entries.contains_key("codebot.db"));
    let copy = report.copy.as_ref().unwrap();
    assert_eq!(copy.kind, "snapshot");
    assert!(copy.failed.is_empty(), "{:?}", copy.failed);
    assert_eq!(copy.verified, copy.planned);
    let snapshot = tree(&root.join("migration/electron-snapshot"));
    for name in ["codebot.db", "codebot.db-wal", "custom-agents.json", "secret-storage.key", "Local State", "whatsapp/store-1.db"] {
        assert_eq!(snapshot.get(name), before.get(name), "{name}");
    }
    assert!(snapshot.keys().any(|k| k.starts_with("avatars/agents/ünï")));
    for skipped in ["Local Storage", "IndexedDB", "Partitions", "logs", "runtimes", "Code Cache", "remote-attachments", "provider-state/bitwarden-cli"] {
        assert!(!snapshot.keys().any(|k| k.starts_with(skipped)), "{skipped} is not app state");
    }
    #[cfg(unix)]
    {
        assert_eq!(
            snapshot.keys().filter(|k| k.starts_with("attachment-drafts/draft-")).count(),
            before.keys().filter(|k| k.starts_with("attachment-drafts/draft-")).count()
        );
        assert_eq!(snapshot.get("agents-link"), Some(&(0, "custom-agents.json".to_owned())));
    }

    let db = report.databases.iter().find(|d| d.file.as_str() == "codebot.db").unwrap();
    assert!(db.source.ok(), "{:?}", db.source);
    assert_eq!(db.source.tables["messages"], 300);
    assert_eq!(db.source.user_version, 62);
    assert!(report.databases.iter().any(|d| d.file.as_str() == "whatsapp/store-1.db"));

    let secrets = report.secrets.as_ref().unwrap();
    assert_eq!(secrets.os_key, Some(Ok(())));
    assert_eq!(secrets.sealed(), secrets.opened(), "{secrets:?}");
    let agents = &secrets.files[&codebot_migrate::fsutil::RelPath("custom-agents.json".into())];
    assert_eq!(agents.sealed as usize, electron_sealed().len());
    assert_eq!(secrets.files[&codebot_migrate::fsutil::RelPath("codebot.db".into())].opened, 1);
    assert_eq!(secrets.files[&codebot_migrate::fsutil::RelPath("codebot-vault-v1.json".into())].opened, 1);
    let text = std::fs::read_to_string(root.join("migration/report.json")).unwrap() + &std::fs::read_to_string(root.join("migration/state.json")).unwrap();
    for secret in ["proxy-pass", "vault record", "plain-text-login", "hello secret", "Draft with"] {
        assert!(!text.contains(secret), "{secret} leaked into the report or journal");
    }

    let local = report.local_storage.as_ref().unwrap();
    assert_eq!(u64::from(local.keys), expected()["localKeys"].as_u64().unwrap());
    assert_eq!(local.user_content_keys, vec!["codebot:composer-drafts".to_owned()]);
    let backdrops = report.backdrops.as_ref().unwrap();
    assert_eq!((backdrops.found, backdrops.extracted), (2, 2));
    assert_eq!(report.browser_partitions.len(), 1);
    assert_eq!(report.browser_partitions[0].cookie_rows, 3);
    assert_eq!(report.browser_partitions[0].cookies_opened, Some(3));

    let items = renderer::read_local_storage_file(&root.join("migration/renderer/local-storage.jsonl")).unwrap();
    assert_eq!(items[0].0.to_string_lossy(), "codebot:composer-drafts");
    let script = renderer::seed_script(&root.join("migration"), &report.id, &["tauri://localhost"]).unwrap();
    assert!(script.contains("codebot:left-panel-width") && script.contains("backdrop-big"));
    for (entry, record) in renderer::read_backdrop_manifest(&root.join("migration")).iter().zip(indexeddb::read_backdrops(&root, ORIGIN).unwrap().backdrops) {
        assert_eq!(renderer::backdrop_bytes(&root.join("migration"), &entry.id).unwrap(), std::fs::read(record.blob_path).unwrap());
    }
    let seeded = renderer::SeedReport { id: report.id.clone(), added: local.keys, ..renderer::SeedReport::default() };
    renderer::confirm_seed(&root.join("migration"), &seeded).unwrap();
    assert!(renderer::seed_script(&root.join("migration"), &report.id, &["tauri://localhost"]).is_none());

    match engine::run(&options(&root)) {
        Outcome::AlreadyDone { id } => assert_eq!(id, report.id),
        other => panic!("a second run must be quick: {other:?}"),
    }
    assert_eq!(engine::finished_run(&root), Some(report.id.clone()));
    assert_eq!(tree(&root), before);
}

#[test]
fn an_interrupted_snapshot_resumes_where_it_stopped() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 50);
    let before = tree(&root);
    let mut first = options(&root);
    first.test_hooks = TestHooks { stop_after_files: Some(3), ..TestHooks::default() };
    assert!(matches!(engine::run(&first), Outcome::Interrupted(_)));
    let journal: Value = serde_json::from_slice(&std::fs::read(root.join("migration/state.json")).unwrap()).unwrap();
    assert_eq!(journal["runs"][0]["copy"]["done"].as_object().unwrap().len(), 3);
    let part = root.join("migration/electron-snapshot/.codebot-settings-v1.json.cbmigrate-part");
    std::fs::write(&part, "half a file").unwrap();
    std::fs::write(root.join("migration/electron-snapshot/Local State"), "damaged copy").unwrap();
    let report = migrated(engine::run(&options(&root)));
    assert!(report.ok(), "{}", report.text());
    assert!(!part.exists());
    let copy = report.copy.unwrap();
    assert_eq!(copy.verified, copy.planned);
    let snapshot = tree(&root.join("migration/electron-snapshot"));
    for (name, entry) in &snapshot {
        assert_eq!(Some(entry), before.get(name), "{name}");
    }
    let journal: Value = serde_json::from_slice(&std::fs::read(root.join("migration/state.json")).unwrap()).unwrap();
    assert_eq!(journal["runs"].as_array().unwrap().len(), 1, "the resumed run is the same run");
    assert_eq!(tree(&root), before);
}

#[test]
fn a_stop_after_each_step_resumes_to_the_same_result() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 20);
    for step in [Step::Inventory, Step::Copy, Step::Databases, Step::Secrets, Step::Renderer, Step::Browser] {
        let mut stop = options(&root);
        stop.test_hooks.stop_after_step = Some(step);
        assert!(matches!(engine::run(&stop), Outcome::Interrupted(_)), "{step:?}");
    }
    let report = migrated(engine::run(&options(&root)));
    assert!(report.ok(), "{}", report.text());
    assert!(report.inventory.is_some() && report.copy.is_some() && report.secrets.is_some());
    assert_eq!(report.local_storage.as_ref().unwrap().keys, 361);
    let journal: Value = serde_json::from_slice(&std::fs::read(root.join("migration/state.json")).unwrap()).unwrap();
    assert_eq!(journal["runs"].as_array().unwrap().len(), 1);
}

#[test]
fn damaged_inputs_are_reported_and_do_not_stop_the_migration() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 10);
    let ldb = root.join("Local Storage/leveldb/000003.ldb");
    let mut bytes = std::fs::read(&ldb).unwrap();
    let middle = bytes.len() / 2;
    for byte in &mut bytes[middle..middle + 64] {
        *byte ^= 0x5a;
    }
    std::fs::write(&ldb, bytes).unwrap();
    let log = root.join("Local Storage/leveldb/000004.log");
    let length = std::fs::metadata(&log).unwrap().len();
    std::fs::OpenOptions::new().write(true).open(&log).unwrap().set_len(length / 2).unwrap();
    std::fs::write(root.join("codebot-broken-v1.json"), "{\"half\": \"djEw").unwrap();
    std::fs::write(root.join("turn-step-details.db"), [b"SQLite format 3\0".as_slice(), &[0xee; 4000]].concat()).unwrap();
    std::fs::write(root.join("migration-unrelated.json"), "[]").unwrap();
    let blob = root.join("IndexedDB/codebot-app_app_0.indexeddb.blob/1/00");
    let first = std::fs::read_dir(&blob).unwrap().next().unwrap().unwrap().path();
    std::fs::remove_file(first).unwrap();
    let report = migrated(engine::run(&options(&root)));
    assert!(report.warnings.iter().any(|w| w.contains("turn-step-details.db")), "{:?}", report.warnings);
    assert!(report.warnings.iter().any(|w| w.contains("localStorage")), "{:?}", report.warnings);
    assert!(report.errors.iter().any(|e| e.contains("backdrops")), "{:?}", report.errors);
    let local = report.local_storage.unwrap();
    assert!(local.keys > 0 && !local.problems.is_empty());
    let backdrops = report.backdrops.unwrap();
    assert_eq!((backdrops.found, backdrops.extracted), (2, 1));
}

#[test]
fn a_damaged_journal_is_kept_aside_and_a_new_run_starts() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    std::fs::create_dir_all(root.join("migration")).unwrap();
    std::fs::write(root.join("migration/state.json"), "{\"format\":1,\"runs\":[{\"report\"").unwrap();
    let report = migrated(engine::run(&options(&root)));
    assert!(report.warnings.iter().any(|w| w.contains("journal was damaged")));
    let aside: Vec<_> = std::fs::read_dir(root.join("migration"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("state.json.damaged-"))
        .collect();
    assert_eq!(aside.len(), 1);
}

#[test]
fn copy_mode_makes_a_verified_copy_and_waits_for_disk_space() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 100);
    let target = parent.path().join("new data ✓");
    let mut full = options(&root);
    full.mode = Mode::CopyTo(target.clone());
    full.test_hooks.free_bytes = Some(10);
    assert!(matches!(engine::run(&full), Outcome::Blocked(why) if why.contains("free disk space")));
    let mut copy = options(&root);
    copy.mode = Mode::CopyTo(target.clone());
    let before = tree(&root);
    let report = migrated(engine::run(&copy));
    assert!(report.ok(), "{}", report.text());
    assert_eq!(tree(&root), before);
    let copied = tree(&target);
    for name in ["codebot.db", "custom-agents.json", "secret-storage.key", "logs/main/main.log", "runtimes/whisper/model.bin", "provider-state/bitwarden-cli/bw"] {
        assert_eq!(copied.get(name), before.get(name), "{name}");
    }
    assert!(!copied.keys().any(|k| k.starts_with("Local Storage") || k.starts_with("Code Cache")));
    let db = report.databases.iter().find(|d| d.file.as_str() == "codebot.db").unwrap();
    assert_eq!(db.copy.as_ref().unwrap().tables, db.source.tables);
    assert!(target.join("migration/renderer/local-storage.jsonl").is_file());
    assert!(matches!(engine::run(&copy), Outcome::AlreadyDone { .. }));
}

#[test]
fn a_new_install_has_nothing_to_migrate_and_its_own_files_do_not_start_one_later() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("CodeBot");
    assert!(matches!(engine::run(&options(&root)), Outcome::NothingToMigrate));
    std::fs::write(root.join("codebot.db"), b"").unwrap();
    std::fs::write(root.join("Local State"), b"{}").unwrap();
    assert!(matches!(engine::run(&options(&root)), Outcome::AlreadyDone { .. }));
    assert_eq!(engine::finished_run(&root), None);
}

#[test]
fn using_the_electron_app_again_makes_a_follow_up_run() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let first = migrated(engine::run(&options(&root)));
    std::fs::write(root.join("Local Storage/leveldb/000005.log"), b"").unwrap();
    let second = migrated(engine::run(&options(&root)));
    assert_eq!(second.follow_up_of.as_deref(), Some(first.id.as_str()));
    assert!(second.copy.is_none(), "the snapshot is taken once");
    assert_ne!(second.id, first.id);
    assert_eq!(engine::finished_run(&root), Some(second.id.clone()));
    assert!(renderer::seed_script(&root.join("migration"), &second.id, &["tauri://localhost"]).is_some());
}

#[test]
fn restore_puts_the_snapshot_back_and_keeps_the_replaced_files() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 5);
    let before = tree(&root);
    migrated(engine::run(&options(&root)));
    std::fs::write(root.join("custom-agents.json"), "{\"changed\":true}").unwrap();
    std::fs::write(root.join("codebot-settings-v1.json-wal"), "unrelated side file").unwrap();
    std::fs::write(root.join("codebot.db-journal"), "a newer journal").unwrap();
    std::fs::remove_file(root.join("codebot.db")).unwrap();
    std::fs::write(root.join("codebot.db"), "upgraded by the new app").unwrap();
    let done = engine::restore_snapshot(&root).unwrap();
    assert!(done.failed.is_empty(), "{:?}", done.failed);
    assert_eq!(done.restored, 2);
    assert_eq!(done.moved_aside, 3);
    let after = tree(&root);
    for name in ["custom-agents.json", "codebot.db", "codebot.db-wal"] {
        assert_eq!(after.get(name), before.get(name), "{name}");
    }
    assert!(!root.join("codebot.db-journal").exists());
    let aside = PathBuf::from(&done.moved_aside_to);
    assert_eq!(std::fs::read_to_string(aside.join("codebot.db")).unwrap(), "upgraded by the new app");
    assert_eq!(std::fs::read_to_string(aside.join("codebot.db-journal")).unwrap(), "a newer journal");
}

#[test]
#[ignore = "big database (about 120 MB); run with --ignored"]
fn a_big_database_is_snapshotted_and_counted() {
    let parent = tempfile::tempdir().unwrap();
    let root = profile(parent.path());
    make_app_data(&root, 60_000);
    let size = std::fs::metadata(root.join("codebot.db")).unwrap().len() + std::fs::metadata(root.join("codebot.db-wal")).unwrap().len();
    assert!(size > 100 * 1024 * 1024, "{size}");
    let started = std::time::Instant::now();
    let report = migrated(engine::run(&options(&root)));
    eprintln!("{} bytes of database migrated in {:?}", size, started.elapsed());
    assert!(report.ok(), "{}", report.text());
    let db = report.databases.iter().find(|d| d.file.as_str() == "codebot.db").unwrap();
    assert_eq!(db.source.tables["messages"], 60_000);
    let snapshot = root.join("migration/electron-snapshot/codebot.db-wal");
    assert_eq!(sha256_file(&snapshot).unwrap(), sha256_file(&root.join("codebot.db-wal")).unwrap());
}

#[test]
fn partition_cookies_can_be_imported_for_the_new_browser() {
    let scratch = tempfile::tempdir().unwrap();
    let read = browser_profiles::import_cookies(&fixture(), "codebot-browser-profile-fixture", scratch.path(), &keys()).unwrap();
    assert_eq!(read.cookies.len(), 3);
    assert!(read.cookies.iter().any(|c| c.name == "sid" && c.value == "session-changed" && c.http_only));
}
