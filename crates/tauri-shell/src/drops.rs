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

use codebot_app_services::path_grants::{approve, is_file_id, FILE_ID_PREFIX};
use serde_json::Value;
use tauri::{DragDropEvent, Manager, State, Window, WindowEvent};

/// The paths of the last native drop on each window, by label, and the file ids (W-17) that the shell minted for
/// them (at most [`IDS_PER_WINDOW`] per window, until the window closes).
#[derive(Default)]
pub struct LastDrops(Mutex<HashMap<String, Vec<PathBuf>>>, Mutex<HashMap<String, Vec<(String, PathBuf)>>>);

pub const IDS_PER_WINDOW: usize = 256;
/// The refusal of a path that the main side did not hand out.
pub const NOT_GRANTED: &str = "File not granted. Drop or choose the file again.";

impl LastDrops {
    fn record(&self, label: &str, paths: &[PathBuf]) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(label.to_owned(), paths.to_vec());
    }

    fn forget(&self, label: &str) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(label);
        self.1.lock().unwrap_or_else(PoisonError::into_inner).remove(label);
    }

    /// A file id for each path (the same id for a path that has one already). Only for the paths of the last drop.
    fn mint(&self, label: &str, asked: &[String]) -> Result<Vec<String>, String> {
        let dropped = self.paths(label);
        let mut all = self.1.lock().unwrap_or_else(PoisonError::into_inner);
        let ids = all.entry(label.to_owned()).or_default();
        asked
            .iter()
            .map(|path| {
                let path = PathBuf::from(path);
                if !dropped.contains(&path) {
                    return Err(format!("{} is not a path of the last drop on this window.", path.display()));
                }
                if let Some((id, _)) = ids.iter().find(|(_, known)| *known == path) {
                    return Ok(id.clone());
                }
                if ids.len() >= IDS_PER_WINDOW {
                    ids.remove(0);
                }
                let id = format!("{}{}", FILE_ID_PREFIX, uuid::Uuid::new_v4().simple());
                ids.push((id.clone(), path));
                Ok(id)
            })
            .collect()
    }

    /// The path of a file id of this window.
    fn resolve(&self, label: &str, id: &str) -> Option<PathBuf> {
        let all = self.1.lock().unwrap_or_else(PoisonError::into_inner);
        all.get(label)?.iter().find(|(known, _)| known == id).map(|(_, path)| path.clone())
    }

    /// W-17: the params of a renderer call with every file id of this window replaced by its path. `agent:import-attachments`
    /// and `browser:drop-live-view-files` take ids only. The folder grants of the local server take an id or, for an
    /// agent, a path inside what it reaches (the core checks that); an id is approved for the core, once. Other
    /// servers' paths are paths on their host and stay.
    pub fn vet(&self, label: &str, channel: &str, params: &mut Value) -> Result<(), String> {
        let (paths_only, folder) = match channel {
            "agent:import-attachments" | "browser:drop-live-view-files" => (true, false),
            "agent:folders:add" | "agent:channel-folders:add" | "projects:add-folder" => (false, true),
            _ => return Ok(()),
        };
        let scoped = params.get("payload").is_some() && params.get("serverId").is_some();
        let local = !scoped || params.get("serverId").and_then(Value::as_str) == Some("local");
        if folder && !local {
            return Ok(());
        }
        let target = if scoped { params.get_mut("payload") } else { Some(&mut *params) };
        let Some(Value::Object(map)) = target else { return Ok(()) };
        let mut one = |value: &mut Value| -> Result<(), String> {
            let Some(text) = value.as_str() else { return Ok(()) };
            if is_file_id(text) {
                let path = self.resolve(label, text).ok_or(NOT_GRANTED)?;
                if folder {
                    approve(&path);
                }
                *value = Value::String(path.to_string_lossy().into_owned());
                Ok(())
            } else if paths_only {
                Err(NOT_GRANTED.to_owned())
            } else {
                Ok(())
            }
        };
        if paths_only {
            if let Some(Value::Array(list)) = map.get_mut("paths") {
                list.iter_mut().try_for_each(&mut one)?;
            } else if map.contains_key("paths") {
                return Err(NOT_GRANTED.to_owned());
            }
        } else if let Some(value) = map.get_mut("path") {
            one(value)?;
        }
        Ok(())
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

/// `shell_drop_mint {paths}` -> `[id]`: a file id for each path of the last native drop on the calling window (W-17).
/// The page sends the id where Electron's preload sends the path from `getPathForFile`.
#[tauri::command]
pub fn shell_drop_mint(
    webview: tauri::Webview,
    drops: State<'_, LastDrops>,
    paths: Vec<String>,
) -> Result<Vec<String>, String> {
    drops.mint(webview.label(), &paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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

    fn dropped(label: &str, path: &str) -> (LastDrops, String) {
        let drops = LastDrops::default();
        drops.record(label, &[PathBuf::from(path)]);
        let id = drops.mint(label, &[path.to_owned()]).unwrap().remove(0);
        (drops, id)
    }

    #[test]
    fn only_a_path_of_the_last_drop_gets_an_id() {
        let (drops, id) = dropped("main", "/tmp/w17/a.txt");
        assert!(id.starts_with(FILE_ID_PREFIX));
        assert_eq!(drops.mint("main", &["/tmp/w17/a.txt".into()]).unwrap(), vec![id]);
        assert!(drops.mint("main", &["/Users/me/.ssh/id_rsa".into()]).is_err());
        assert!(drops.mint("chat-x", &["/tmp/w17/a.txt".into()]).is_err());
    }

    #[test]
    fn a_raw_path_for_an_import_or_a_page_drop_is_refused_and_an_id_works() {
        let (drops, id) = dropped("main", "/tmp/w17/a.txt");
        for channel in ["agent:import-attachments", "browser:drop-live-view-files"] {
            let mut raw = json!({ "serverId": "local", "payload": { "paths": ["/Users/me/.ssh/id_rsa"], "data": [] } });
            if channel.starts_with("browser") {
                raw = json!({ "paths": ["/Users/me/.ssh/id_rsa"], "x": 1, "y": 2 });
            }
            assert_eq!(drops.vet("main", channel, &mut raw), Err(NOT_GRANTED.to_owned()), "{channel}");
            let mut forged = json!({ "paths": ["obc-file:00000000000000000000000000000000"] });
            assert!(drops.vet("main", channel, &mut forged).is_err(), "{channel}");
            let mut good = if channel.starts_with("browser") {
                json!({ "paths": [id], "x": 1 })
            } else {
                json!({ "serverId": "s1", "payload": { "paths": [id], "data": [] } })
            };
            drops.vet("main", channel, &mut good).unwrap();
            let paths = if channel.starts_with("browser") { &good["paths"] } else { &good["payload"]["paths"] };
            assert_eq!(paths, &json!(["/tmp/w17/a.txt"]));
            // Another window cannot use the id.
            let mut other = json!({ "paths": [id] });
            assert!(drops.vet("chat-x", channel, &mut other).is_err());
        }
    }

    #[test]
    fn a_folder_id_is_approved_once_and_a_raw_local_path_is_not() {
        let (drops, id) = dropped("main", "/tmp/w17/folder");
        let mut raw = json!({ "serverId": "local", "payload": { "agentId": "a", "path": "/Users/me/.ssh" } });
        drops.vet("main", "agent:folders:add", &mut raw).unwrap();
        assert_eq!(raw["payload"]["path"], json!("/Users/me/.ssh"));
        assert!(!codebot_app_services::path_grants::take_approval(Path::new("/Users/me/.ssh")));
        let mut good = json!({ "serverId": "local", "payload": { "agentId": "a", "path": id } });
        drops.vet("main", "agent:folders:add", &mut good).unwrap();
        assert_eq!(good["payload"]["path"], json!("/tmp/w17/folder"));
        assert!(codebot_app_services::path_grants::take_approval(Path::new("/tmp/w17/folder")));
        let mut forged = json!({ "serverId": "local", "payload": { "path": "obc-file:ffffffffffffffffffffffffffffffff" } });
        assert!(drops.vet("main", "agent:channel-folders:add", &mut forged).is_err());
        let mut remote = json!({ "serverId": "s9", "payload": { "agentId": "a", "path": "/srv/x" } });
        drops.vet("main", "agent:folders:add", &mut remote).unwrap();
        assert_eq!(remote["payload"]["path"], json!("/srv/x"));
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
