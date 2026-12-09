//! The real-path methods of `codebot_services::dispatch` (`REAL_PATH_METHODS`): what the app calls through the core
//! connection when `CODEBOT_RUST_SERVICES` is on. Each works on the absolute folders named in its params. The scenario
//! fixtures (`svc-*`, `svcw-*`) check the functions behind them against the TypeScript code, and
//! `src/main/rust-bridge/services-skills.test.ts` runs them through the TypeScript call sites; these tests check the
//! params, the results, the files and the locks of every method.
use base64::Engine;
use codebot_services::dispatch::{self, REAL_PATH_METHODS};
use codebot_services::{INVALID_PARAMS, ServiceError};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Calls a method and notes its name, so the last check can see that every real-path method ran.
struct Calls(Mutex<BTreeSet<String>>);

impl Calls {
    fn new() -> Self {
        Self(Mutex::new(BTreeSet::new()))
    }
    fn call(&self, method: &str, params: Value) -> Result<Value, ServiceError> {
        self.0.lock().expect("calls").insert(method.to_owned());
        dispatch::call(method, &params)
    }
    fn ok(&self, method: &str, params: Value) -> Value {
        self.call(method, params).unwrap_or_else(|error| panic!("{method} failed: {}", error.message))
    }
    fn error(&self, method: &str, params: Value) -> ServiceError {
        match self.call(method, params) {
            Ok(value) => panic!("{method} should fail, gave {value}"),
            Err(error) => error,
        }
    }
}

fn skill_md(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n\n# Body\nDo it.\n")
}

fn zip(files: &[(&str, &str)]) -> Vec<u8> {
    let files: BTreeMap<String, Vec<u8>> = files.iter().map(|(name, text)| ((*name).to_owned(), text.as_bytes().to_vec())).collect();
    codebot_services::skill_source::zip_files(&files, &BTreeSet::new()).expect("zip")
}

fn sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn detail(id: &str, slug: &str, name: &str, bytes: &[u8]) -> Value {
    json!({ "id": id, "slug": slug, "name": name, "version": 1, "bundleSha256": sha(bytes) })
}

fn path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The skill folder facts of the Claude Code provider.
fn claude(workspace: &Path) -> Value {
    json!({
        "workspace": path(workspace),
        "reads": [".claude/skills"],
        "cliName": "Claude Code",
        "allFolders": [".agents/skills", ".claude/skills"],
    })
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(base), Some(extra)) = (base.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    base
}

#[test]
fn every_real_path_method_works_on_real_folders() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (workspace, library, home) = (dir.path().join("ws"), dir.path().join("library"), dir.path().join("home"));
    let ws = || json!({ "workspace": path(&workspace) });
    let calls = Calls::new();

    // An empty workspace.
    assert_eq!(calls.ok("services:skills.lockedIds", ws()), json!([]));
    assert_eq!(calls.ok("services:skills.versionIds", ws()), json!([]));
    assert_eq!(calls.ok("services:skills.packFolders", ws()), json!({}));
    assert_eq!(calls.ok("services:skills.installedRevision", with(ws(), json!({ "skillId": "skill-report" }))), Value::Null);
    assert_eq!(calls.ok("services:skills.listInstalled", with(claude(&workspace), json!({ "available": {} }))), json!([]));

    // Install a catalog skill and a GitHub skill.
    let report = zip(&[("SKILL.md", &skill_md("Report Writer", "Writes reports.")), ("scripts/run.sh", "echo run\n")]);
    let installed = calls.ok(
        "services:skills.install",
        with(ws(), json!({ "detail": detail("skill-report", "report-writer", "Report Writer", &report), "bundle": B64.encode(&report), "replaceModified": false, "limit": 32 })),
    );
    assert_eq!(installed["skill"]["state"], "installed");
    assert_eq!(installed["skill"]["installedVersion"], 1);
    let receipt = installed["receiptId"].as_str().expect("receipt");
    assert!(uuid::Uuid::parse_str(receipt).is_ok(), "{receipt}");
    for root in [".agents/skills/report-writer", ".claude/skills/report-writer"] {
        assert_eq!(std::fs::read_to_string(workspace.join(root).join("scripts/run.sh")).expect("copy"), "echo run\n");
    }
    let lock: Value = serde_json::from_str(&std::fs::read_to_string(workspace.join(".codebot/skills-lock.json")).expect("lock")).expect("json");
    assert_eq!(lock["skills"]["skill-report"]["receiptId"], receipt);
    let github_id = format!("github:octo/tools@{}:skills/notes", "a".repeat(40));
    let notes = zip(&[("SKILL.md", &skill_md("Notes", "Takes notes."))]);
    calls.ok(
        "services:skills.install",
        with(ws(), json!({ "detail": detail(&github_id, "notes", "Notes", &notes), "bundle": B64.encode(&notes), "replaceModified": false, "limit": 32 })),
    );
    assert_eq!(calls.ok("services:skills.lockedIds", ws()), json!(["skill-report", github_id]));
    assert_eq!(calls.ok("services:skills.versionIds", ws()), json!(["skill-report"]), "GitHub skills have no newer version to look up");
    assert_eq!(calls.ok("services:skills.installedRevision", with(ws(), json!({ "skillId": "skill-report" }))), json!(1));

    // Reads with the newest catalog version and for chat tags.
    let listed = calls.ok("services:skills.listInstalled", with(claude(&workspace), json!({ "available": { "skill-report": 3 } })));
    let report_row = listed.as_array().expect("list").iter().find(|row| row["skillId"] == "skill-report").expect("row").clone();
    assert_eq!((report_row["state"].clone(), report_row["availableVersion"].clone()), (json!("update-available"), json!(3)));
    std::fs::create_dir_all(home.join(".agents/skills/home-skill")).expect("home");
    std::fs::write(home.join(".agents/skills/home-skill/SKILL.md"), skill_md("home-skill", "From home.")).expect("home skill");
    let tags = calls.ok("services:skills.listForChatTags", with(claude(&workspace), json!({ "home": path(&home), "problems": false })));
    let slugs: Vec<&str> = tags.as_array().expect("tags").iter().filter_map(|row| row["slug"].as_str()).collect();
    assert_eq!(slugs, vec!["home-skill", "notes", "report-writer"]);

    // Disable, enable, uninstall.
    let disabled = calls.ok("services:skills.setEnabled", with(ws(), json!({ "skillId": "skill-report", "enabled": false })));
    assert_eq!((disabled["changed"].clone(), disabled["skill"]["enabled"].clone()), (json!(true), json!(false)));
    assert!(workspace.join(".codebot/skills-disabled/report-writer/SKILL.md").exists());
    assert!(!workspace.join(".claude/skills/report-writer").exists());
    let again = calls.ok("services:skills.setEnabled", with(ws(), json!({ "skillId": "skill-report", "enabled": false })));
    assert_eq!(again["changed"], false);
    let enabled = calls.ok("services:skills.setEnabled", with(ws(), json!({ "skillId": "skill-report", "enabled": true })));
    assert_eq!((enabled["changed"].clone(), enabled["skill"]["enabled"].clone()), (json!(true), json!(true)));
    assert_eq!(calls.error("services:skills.setEnabled", with(ws(), json!({ "skillId": "missing", "enabled": true }))).message, "Skill not found.");
    assert_eq!(calls.ok("services:skills.uninstall", with(ws(), json!({ "skillId": "skill-report", "removeModified": false }))), json!(true));
    assert_eq!(calls.ok("services:skills.uninstall", with(ws(), json!({ "skillId": "skill-report" }))), json!(false));
    assert_eq!(calls.ok("services:skills.lockedIds", ws()), json!([github_id]));

    // The local skill library.
    let root = || json!({ "root": path(&library) });
    assert_eq!(calls.ok("services:skills.library.list", root()), json!({ "skills": [], "unreadable": [] }));
    let alpha = zip(&[("SKILL.md", &skill_md("Alpha Skill", "First."))]);
    let created = calls.ok("services:skills.library.createFromBundle", with(root(), json!({ "bundle": B64.encode(&alpha) })));
    let id = created["id"].as_str().expect("id").to_owned();
    assert!(id.starts_with("local-skill-") && id.len() == "local-skill-".len() + 36, "{id}");
    assert_eq!(created["version"], 1);
    assert_eq!(created["bundleSha256"], sha(&alpha));
    assert_eq!(calls.ok("services:skills.library.get", with(root(), json!({ "id": id })))["version"], 1);
    assert_eq!(calls.ok("services:skills.library.get", with(root(), json!({ "id": id, "revision": null })))["id"], id.as_str());
    assert_eq!(calls.ok("services:skills.library.revisions", with(root(), json!({ "id": id }))), json!([1]));
    assert_eq!(calls.ok("services:skills.library.bundle", with(root(), json!({ "id": id, "revision": 1 }))), json!(B64.encode(&alpha)));
    let alpha2 = zip(&[("SKILL.md", &skill_md("Alpha Skill", "First, revised."))]);
    let revised = calls.ok("services:skills.library.reviseFromBundle", with(root(), json!({ "id": id, "expected": 1, "bundle": B64.encode(&alpha2) })));
    assert_eq!((revised["version"].clone(), revised["description"].clone()), (json!(2), json!("First, revised.")));
    std::fs::create_dir_all(workspace.join("skills/src")).expect("source");
    std::fs::write(workspace.join("skills/src/SKILL.md"), skill_md("Source Skill", "Made from a folder.")).expect("source skill");
    let from_source = calls.ok("services:skills.library.createFromSource", with(root(), json!({ "workspace": path(&workspace), "source": "skills/src" })));
    assert_eq!(from_source["slug"], "source-skill");
    let source_id = from_source["id"].as_str().expect("id").to_owned();
    let revised_source = calls.ok(
        "services:skills.library.reviseFromSource",
        with(root(), json!({ "workspace": path(&workspace), "id": source_id, "expected": 1, "source": "skills/src" })),
    );
    assert_eq!(revised_source["version"], 2);
    let no_agent = calls.error("services:skills.library.createFromSource", with(root(), json!({ "workspace": null, "source": "skills/src" })));
    assert_eq!(no_agent.message, "Choose a local agent first.");
    // A revise checks the expected revision before the agent, like the TypeScript library.
    let stale = calls.error("services:skills.library.reviseFromSource", with(root(), json!({ "workspace": null, "id": source_id, "expected": 1, "source": "skills/src" })));
    assert_eq!(stale.message, "The skill changed. Read its latest revision before revising it.");
    assert_eq!(calls.ok("services:skills.library.withdraw", with(root(), json!({ "id": id, "revision": 2 }))), Value::Null);
    assert_eq!(calls.ok("services:skills.library.revisions", with(root(), json!({ "id": id }))), json!([1]));
    let names: Vec<Value> = calls.ok("services:skills.library.list", root())["skills"].as_array().expect("skills").iter().map(|s| s["name"].clone()).collect();
    assert_eq!(names, vec![json!("Alpha Skill"), json!("Source Skill")]);

    // Install a local skill with the library root, so its saved revisions count as known copies.
    let local = calls.ok("services:skills.library.get", with(root(), json!({ "id": id, "revision": 1 })));
    let local_bundle = calls.ok("services:skills.library.bundle", with(root(), json!({ "id": id, "revision": 1 })));
    let local_installed = calls.ok(
        "services:skills.install",
        with(ws(), json!({ "detail": local, "bundle": local_bundle, "replaceModified": false, "libraryRoot": path(&library), "limit": 32 })),
    );
    assert_eq!(local_installed["skill"]["origin"], "local");

    let missing: Vec<_> = REAL_PATH_METHODS.iter().filter(|m| !calls.0.lock().expect("calls").contains(**m)).collect();
    assert!(missing.is_empty(), "not called: {missing:?}");
}

#[test]
fn params_are_checked_and_revisions_fail_in_the_typescript_order() {
    let dir = tempfile::tempdir().expect("tempdir");
    let library = dir.path().join("library");
    let root = || json!({ "root": path(&library) });
    let calls = Calls::new();
    let relative = calls.error("services:skills.lockedIds", json!({ "workspace": "relative/ws" }));
    assert_eq!((relative.code, relative.message.as_str()), (INVALID_PARAMS, "Parameter workspace must be an absolute path."));
    let ws = path(&dir.path().join("ws"));
    let bad_bundle = calls.error(
        "services:skills.install",
        json!({ "workspace": ws, "detail": detail("skill-x", "x", "X", b"x"), "bundle": "not base64!", "limit": 32 }),
    );
    assert_eq!(bad_bundle.code, INVALID_PARAMS);
    assert_eq!(calls.error("services:skills.install", json!({ "workspace": ws, "detail": { "id": "x" }, "bundle": "" })).code, INVALID_PARAMS);
    assert_eq!(calls.error("services:skills.setEnabled", json!({ "workspace": ws, "skillId": "x" })).code, INVALID_PARAMS);

    let alpha = zip(&[("SKILL.md", &skill_md("Alpha Skill", "First."))]);
    let id = calls.ok("services:skills.library.createFromBundle", with(root(), json!({ "bundle": B64.encode(&alpha) })))["id"].as_str().expect("id").to_owned();
    for revision in [json!(1.5), json!(0), json!(-1), json!("1")] {
        let error = calls.error("services:skills.library.get", with(root(), json!({ "id": id, "revision": revision })));
        assert_eq!(error.message, "Invalid skill revision.", "{revision}");
    }
    // `get` checks the revision before the id, `bundle` and `withdraw` the id first.
    assert_eq!(calls.error("services:skills.library.get", with(root(), json!({ "id": "bad", "revision": 1.5 }))).message, "Invalid skill revision.");
    assert_eq!(calls.error("services:skills.library.bundle", with(root(), json!({ "id": "bad", "revision": 1.5 }))).message, "Invalid local skill ID.");
    assert_eq!(calls.error("services:skills.library.bundle", with(root(), json!({ "id": id, "revision": 1.5 }))).message, "Invalid skill revision.");
    assert_eq!(calls.error("services:skills.library.withdraw", with(root(), json!({ "id": "bad", "revision": null }))).message, "Invalid local skill ID.");
    assert_eq!(calls.error("services:skills.library.withdraw", with(root(), json!({ "id": id }))).message, "Invalid skill revision.");
    for expected in [json!(1.5), json!(null), json!("1"), json!(2)] {
        let error = calls.error("services:skills.library.reviseFromBundle", with(root(), json!({ "id": id, "expected": expected, "bundle": B64.encode(&alpha) })));
        assert_eq!(error.message, "The skill changed. Read its latest revision before revising it.", "{expected}");
    }
}

#[test]
fn parallel_installs_into_one_workspace_keep_every_entry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = path(&dir.path().join("ws"));
    std::thread::scope(|scope| {
        for index in 0..8 {
            let workspace = workspace.clone();
            scope.spawn(move || {
                let name = format!("Skill {index}");
                let bytes = zip(&[("SKILL.md", &skill_md(&name, "Parallel."))]);
                let params = json!({
                    "workspace": workspace,
                    "detail": detail(&format!("skill-{index}"), &format!("skill-{index}"), &name, &bytes),
                    "bundle": B64.encode(&bytes),
                    "limit": 32,
                });
                dispatch::call("services:skills.install", &params).unwrap_or_else(|e| panic!("install {index}: {}", e.message));
            });
        }
    });
    let ids = dispatch::call("services:skills.lockedIds", &json!({ "workspace": workspace })).expect("ids");
    let ids: BTreeSet<&str> = ids.as_array().expect("ids").iter().filter_map(Value::as_str).collect();
    assert_eq!(ids, (0..8).map(|i| format!("skill-{i}")).collect::<BTreeSet<_>>().iter().map(String::as_str).collect());
}

#[test]
fn parallel_revisions_of_one_local_skill_publish_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = path(&dir.path().join("library"));
    let alpha = zip(&[("SKILL.md", &skill_md("Alpha Skill", "First."))]);
    let created = dispatch::call("services:skills.library.createFromBundle", &json!({ "root": root, "bundle": B64.encode(&alpha) })).expect("created");
    let id = created["id"].as_str().expect("id").to_owned();
    let outcomes: Vec<Result<Value, ServiceError>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..6)
            .map(|index| {
                let (root, id) = (root.clone(), id.clone());
                scope.spawn(move || {
                    let bytes = zip(&[("SKILL.md", &skill_md("Alpha Skill", &format!("Revision from writer {index}.")))]);
                    dispatch::call("services:skills.library.reviseFromBundle", &json!({ "root": root, "id": id, "expected": 1, "bundle": B64.encode(&bytes) }))
                })
            })
            .collect();
        handles.into_iter().map(|handle| handle.join().expect("thread")).collect()
    });
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1, "{outcomes:?}");
    for error in outcomes.iter().filter_map(|outcome| outcome.as_ref().err()) {
        assert_eq!(error.message, "The skill changed. Read its latest revision before revising it.");
    }
    let revisions = dispatch::call("services:skills.library.revisions", &json!({ "root": root, "id": id })).expect("revisions");
    assert_eq!(revisions, json!([1, 2]));
}
