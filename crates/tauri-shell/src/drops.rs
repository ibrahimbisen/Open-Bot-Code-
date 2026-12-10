//! The kinds of the paths of a native file drop (TAURI-COMPAT "Folder drops"). The shim (`web/src/drop-paths.ts`)
//! makes a `File` for each dropped path, so `DataTransferItem.webkitGetAsEntry()` has no folder entry and
//! `droppedFolders()` (`AgentFolders.tsx`, "add folder" by drop) never sees a folder. With `shell_drop_path_kinds` the
//! shim can tell folders from files.
//!
//! The command answers only for the paths of the last native drop on the calling window (recorded from Tauri's
//! `WindowEvent::DragDrop`), so a page cannot use it to look at other paths on the disk.
//!
//! In-page drags (HTML5 drag and drop: sidebar, queue, server rail, explorer) need the patched wry runtime of the
//! workspace (`[patch.crates-io]`, `vendor/tauri-runtime-wry`): Tauri's handler takes only drags with file paths, so
//! the other drags reach WebKit.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use tauri::{DragDropEvent, Manager, State, Window, WindowEvent};

/// The paths of the last native drop on each window, by label.
#[derive(Default)]
pub struct LastDrops(Mutex<HashMap<String, Vec<PathBuf>>>);

impl LastDrops {
    fn record(&self, label: &str, paths: &[PathBuf]) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(label.to_owned(), paths.to_vec());
    }

    fn forget(&self, label: &str) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(label);
    }

    fn paths(&self, label: &str) -> Vec<PathBuf> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get(label).cloned().unwrap_or_default()
    }
}

/// For `tauri::Builder::on_window_event`: records each native drop and forgets a closed window.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let Some(drops) = window.try_state::<LastDrops>() else {
        return;
    };
    match event {
        WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => drops.record(window.label(), paths),
        WindowEvent::Destroyed => drops.forget(window.label()),
        _ => {}
    }
}

/// For each asked path, true when it is a folder (a link to a folder counts as a folder, as in a file drop of the
/// Electron app). Every asked path must be a path of `dropped`.
pub fn kinds(dropped: &[PathBuf], asked: &[String]) -> Result<Vec<bool>, String> {
    asked
        .iter()
        .map(|path| {
            let path = Path::new(path);
            if dropped.iter().any(|dropped| dropped == path) {
                Ok(path.is_dir())
            } else {
                Err(format!("{} is not a path of the last drop on this window.", path.display()))
            }
        })
        .collect()
}

/// `shell_drop_path_kinds {paths}` -> `[bool]` (true: a folder), for paths of the last native drop on the calling
/// window only.
#[tauri::command]
pub async fn shell_drop_path_kinds(
    webview: tauri::Webview,
    drops: State<'_, LastDrops>,
    paths: Vec<String>,
) -> Result<Vec<bool>, String> {
    let dropped = drops.paths(webview.label());
    tauri::async_runtime::spawn_blocking(move || kinds(&dropped, &paths)).await.map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn folders_and_files_of_the_last_drop_are_told_apart() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Project Ünïcødé");
        let file = temp.path().join("notes.txt");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(&file, "x").unwrap();
        let dropped = vec![folder.clone(), file.clone()];
        assert_eq!(kinds(&dropped, &[text(&folder), text(&file)]), Ok(vec![true, false]));
        assert_eq!(kinds(&dropped, &[text(&file)]), Ok(vec![false]));
        assert_eq!(kinds(&dropped, &[]), Ok(vec![]));
        // A dropped path that is gone since: not a folder.
        std::fs::remove_dir(&folder).unwrap();
        assert_eq!(kinds(&dropped, &[text(&folder)]), Ok(vec![false]));
    }

    #[test]
    fn a_path_that_was_not_dropped_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let dropped = vec![temp.path().join("a")];
        let error = kinds(&dropped, &[text(&temp.path().join("a")), text(temp.path())]).unwrap_err();
        assert!(error.contains("is not a path of the last drop"), "{error}");
        assert!(kinds(&[], &["/".to_owned()]).is_err());
    }

    /// The `[patch.crates-io]` copy is in use: Cargo.lock has the path crate (no registry source), and the copy has the
    /// change. After a Tauri update this fails until the patch is applied to the new version (or dropped).
    #[test]
    fn the_wry_runtime_is_the_patched_copy() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let lock = std::fs::read_to_string(root.join("Cargo.lock")).unwrap();
        let entry = lock.split("[[package]]").find(|entry| entry.contains("name = \"tauri-runtime-wry\"")).unwrap();
        assert!(!entry.contains("source ="), "tauri-runtime-wry comes from crates.io, not from vendor/:{entry}");
        let source = std::fs::read_to_string(root.join("vendor/tauri-runtime-wry/src/lib.rs")).unwrap();
        assert!(source.contains("if !takes_drag(&file_drag, &event) {\n        return false;\n      }"));
        assert!(source.contains("WryDragDropEvent::Enter { paths, .. } | WryDragDropEvent::Drop { paths, .. } => {"));
    }

    #[test]
    fn each_window_keeps_only_its_last_drop() {
        let drops = LastDrops::default();
        drops.record("main", &[PathBuf::from("/a")]);
        drops.record("chat-local-x", &[PathBuf::from("/b")]);
        drops.record("main", &[PathBuf::from("/c"), PathBuf::from("/d")]);
        assert_eq!(drops.paths("main"), vec![PathBuf::from("/c"), PathBuf::from("/d")]);
        assert_eq!(drops.paths("chat-local-x"), vec![PathBuf::from("/b")]);
        drops.forget("main");
        assert!(drops.paths("main").is_empty());
        assert!(drops.paths("island-1-0").is_empty());
    }
}
