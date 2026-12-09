//! QA (QA-WT): skill paths that try to leave their folder. A skill lock (`.codebot/skills-lock.json`) lives in the
//! agent workspace, where the agent itself can write; its `slug` names the folders that remove and enable change.
//! The TypeScript `isLockEntry` checks `folders` against `SKILL_FOLDER_PATTERN` but takes any `slug`, and
//! `assertSkillPaths` refuses links only, so with CODEBOT_RUST_SERVICES off (or when the Rust call does not run and the
//! service falls back to TypeScript) removing such an entry runs `rm -rf` outside the workspace (QA bug #9,
//! src/main/rust-bridge/qa-services-skill-paths.test.ts). The Rust port refuses the entry; these tests pin that.
use std::path::PathBuf;

use codebot_services::skill_lock;
use codebot_services::skill_state::LocalSkillLibrary;
use serde_json::json;

const LOCK_INVALID: &str = "The installed skill record is invalid. It was left unchanged.";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("qa-wt-skills-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A workspace at `<root>/home/ws` whose lock has one entry with `slug`, and a folder `<root>/home/victim` with a file.
fn workspace_with_slug(root: &std::path::Path, slug: &str) -> (PathBuf, PathBuf) {
    let workspace = root.join("home").join("ws");
    let victim = root.join("home").join("victim");
    std::fs::create_dir_all(workspace.join(".codebot")).unwrap();
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::write(victim.join("keep.txt"), "user data").unwrap();
    let lock = json!({ "version": 1, "skills": { "evil": {
        "skillId": "evil", "slug": slug, "name": "Evil", "version": 1, "bundleSha256": "x", "receiptId": "r", "files": {}
    } } });
    std::fs::write(workspace.join(".codebot").join("skills-lock.json"), lock.to_string()).unwrap();
    (workspace, victim)
}

#[test]
fn a_lock_entry_whose_slug_leaves_the_workspace_is_refused() {
    for slug in ["../../../victim", "..", "a/../../../../victim", "/tmp/qa-wt-not-there"] {
        let root = scratch("slug");
        let (workspace, victim) = workspace_with_slug(&root, slug);
        let lock_before = std::fs::read_to_string(workspace.join(".codebot").join("skills-lock.json")).unwrap();
        assert_eq!(skill_lock::uninstall(&workspace, "evil", true).unwrap_err().message, LOCK_INVALID, "{slug}");
        assert_eq!(skill_lock::set_enabled(&workspace, "evil", false).unwrap_err().message, LOCK_INVALID, "{slug}");
        assert!(victim.join("keep.txt").exists(), "{slug}: the folder outside the workspace stays");
        let lock_after = std::fs::read_to_string(workspace.join(".codebot").join("skills-lock.json")).unwrap();
        assert_eq!(lock_after, lock_before, "{slug}: the lock is left unchanged");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn local_skill_ids_that_are_not_library_ids_are_refused() {
    let root = scratch("library");
    let library_root = root.join("library");
    std::fs::create_dir_all(root.join("outside").join("1")).unwrap();
    std::fs::write(root.join("outside").join("1").join("bundle.zip"), b"PK").unwrap();
    let library = LocalSkillLibrary::new(&library_root);
    let good = "local-skill-00000000-0000-0000-0000-000000000000";
    for id in [
        "../outside",
        "local-skill-00000000-0000-0000-0000-000000000000/../../outside",
        "LOCAL-SKILL-00000000-0000-0000-0000-000000000000",
        "local-skill-00000000-0000-0000-0000-00000000000\n",
        "local-skill-00000000-0000-0000-0000-0000000000000",
        "",
    ] {
        assert_eq!(library.revisions(id).unwrap_err().message, "Invalid local skill ID.", "{id:?}");
        assert_eq!(library.bundle(id, 1).unwrap_err().message, "Invalid local skill ID.", "{id:?}");
        assert_eq!(library.withdraw(id, 1).unwrap_err().message, "Invalid local skill ID.", "{id:?}");
    }
    assert_eq!(
        library.revisions(good).unwrap_err().message,
        "This local skill does not exist. Check its ID in the list of local skills."
    );
    assert!(root.join("outside").join("1").join("bundle.zip").exists());
    let _ = std::fs::remove_dir_all(&root);
}
