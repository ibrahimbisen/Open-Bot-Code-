//! The workflow folders: `WorkflowFoldersStore` (src/backend/workflow-folders-store.ts, file
//! `codebot-workflow-folders-v1.json`), the actions and their refusals (`applyWorkflowFolderAction`,
//! packages/contracts/src/ipc-workflow-folders.ts) and the payload parser (`parseWorkflowFolderAction`).
use super::contract::{is_identifier, stringify};
use super::text::{text, text_with};
use crate::fail::{Failure, Outcome, message_reference};
use crate::files::write_atomic;
use crate::js;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

pub const FILE: &str = "codebot-workflow-folders-v1.json";
const STORED_VERSION: f64 = 1.0;
const FOLDERS: usize = 200;
const NAME: usize = 80;
const PLACEMENTS: usize = 10_000;
const WORKFLOWS: usize = 1_000;

/// `WorkflowFoldersSnapshot`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Snapshot {
    pub revision: u64,
    pub folders: Vec<(String, String)>,
    pub placement: Map<String, Value>,
}

impl Snapshot {
    pub fn to_value(&self) -> Value {
        json!({
            "revision": self.revision,
            "folders": self.folders.iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>(),
            "placement": self.placement,
        })
    }

    /// `prunedWorkflowFolders(snapshot, workflowIds)`.
    pub fn pruned(&self, workflow_ids: &HashSet<String>) -> Snapshot {
        let mut copy = self.clone();
        copy.placement.retain(|workflow_id, _| workflow_ids.contains(workflow_id));
        copy
    }
}

/// `WorkflowFolderAction`.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Create { id: String, name: String, workflow_ids: Option<Vec<String>> },
    Rename { folder_id: String, name: String },
    Delete { folder_id: String },
    Place { workflow_ids: Vec<String>, folder_id: Option<String> },
}

fn invalid<T>(label: &str) -> Outcome<T> {
    Err(Failure::text(format!("Invalid {label}.")))
}

fn identifier(value: Option<&Value>, label: &str) -> Outcome<String> {
    match value {
        Some(value) if is_identifier(value) => Ok(value.as_str().unwrap_or_default().to_owned()),
        _ => invalid(label),
    }
}

fn folder_name(value: Option<&Value>) -> Outcome<String> {
    match value.and_then(Value::as_str) {
        Some(name) if !name.is_empty() && js::len(name) <= NAME => Ok(name.to_owned()),
        _ => invalid("workflow folder name"),
    }
}

fn workflow_ids(value: Option<&Value>) -> Outcome<Vec<String>> {
    match value.and_then(Value::as_array) {
        Some(list) if list.len() <= WORKFLOWS => {
            list.iter().map(|id| identifier(Some(id), "workflow folder workflow")).collect()
        }
        _ => invalid("workflow folder workflows"),
    }
}

fn exact<'a>(value: &'a Value, names: &[&str]) -> Outcome<&'a Map<String, Value>> {
    match value.as_object() {
        Some(map) if map.keys().all(|key| names.contains(&key.as_str())) => Ok(map),
        _ => invalid("workflow folder action"),
    }
}

/// `parseWorkflowFolderAction`.
pub fn parse_action(value: &Value) -> Outcome<Action> {
    if !value.is_object() {
        return invalid("workflow folder action");
    }
    match value["type"].as_str() {
        Some("create") => {
            let input = exact(value, &["type", "id", "name", "workflowIds"])?;
            let id = identifier(input.get("id"), "workflow folder")?;
            let name = folder_name(input.get("name"))?;
            let workflow_ids = input.get("workflowIds").map(|ids| workflow_ids(Some(ids))).transpose()?;
            Ok(Action::Create { id, name, workflow_ids })
        }
        Some("rename") => {
            let input = exact(value, &["type", "folderId", "name"])?;
            Ok(Action::Rename {
                folder_id: identifier(input.get("folderId"), "workflow folder")?,
                name: folder_name(input.get("name"))?,
            })
        }
        Some("delete") => {
            let input = exact(value, &["type", "folderId"])?;
            Ok(Action::Delete { folder_id: identifier(input.get("folderId"), "workflow folder")? })
        }
        Some("place") => {
            let input = exact(value, &["type", "workflowIds", "folderId"])?;
            let workflow_ids = workflow_ids(input.get("workflowIds"))?;
            let folder_id = match input.get("folderId") {
                Some(Value::Null) => None,
                other => Some(identifier(other, "workflow folder")?),
            };
            Ok(Action::Place { workflow_ids, folder_id })
        }
        _ => invalid("workflow folder action"),
    }
}

/// `WorkflowFolderChangeRefused`: the text of the refusal, with the reference of its error name.
fn refuse<T>(reason: &str) -> Outcome<T> {
    let message = match reason {
        "name" => text_with("error.backend.libraryFolderName", &[("limit", &NAME.to_string())]),
        "folder-limit" => text_with("error.backend.workflowFolderLimit", &[("limit", &FOLDERS.to_string())]),
        "placement-limit" => text("error.backend.workflowFolderPlacementLimit"),
        "unknown-folder" => text("error.backend.libraryFolderGone"),
        "unknown-workflow" => text("error.workflow.missing"),
        _ => "Invalid workflow folder.".to_owned(),
    };
    let reference = message_reference(&message).unwrap_or_else(|| "error/WorkflowFolderChangeRefused".to_owned());
    Err(Failure { message, reference: Some(reference) })
}

/// `workflowFolderName`.
fn checked_name(name: &str) -> Outcome<String> {
    let trimmed = js::trim(name);
    if trimmed.is_empty() || js::len(trimmed) > NAME {
        return refuse("name");
    }
    Ok(trimmed.to_owned())
}

fn require_folder<'a>(snapshot: &'a Snapshot, folder_id: &str) -> Outcome<&'a (String, String)> {
    match snapshot.folders.iter().find(|(id, _)| id == folder_id) {
        Some(folder) => Ok(folder),
        None => refuse("unknown-folder"),
    }
}

fn placed(
    placement: &Map<String, Value>,
    workflow_ids: &[String],
    folder_id: &str,
    known: &HashSet<String>,
) -> Outcome<Map<String, Value>> {
    if workflow_ids.len() > WORKFLOWS {
        return refuse("placement-limit");
    }
    let mut next = placement.clone();
    let mut seen = HashSet::new();
    for workflow_id in workflow_ids {
        if !seen.insert(workflow_id) {
            continue;
        }
        if !known.contains(workflow_id) {
            return refuse("unknown-workflow");
        }
        next.insert(workflow_id.clone(), json!(folder_id));
    }
    if next.len() > PLACEMENTS {
        return refuse("placement-limit");
    }
    Ok(next)
}

fn same_placement(left: &Map<String, Value>, right: &Map<String, Value>) -> bool {
    left.len() == right.len() && left.iter().all(|(id, folder)| right.get(id) == Some(folder))
}

/// `applyWorkflowFolderAction`: the next snapshot, or none when nothing changes (`next === current`).
pub fn apply(current: &Snapshot, action: &Action, known: &HashSet<String>) -> Outcome<Option<Snapshot>> {
    let revision = current.revision + 1;
    match action {
        Action::Create { id, name, workflow_ids } => {
            if current.folders.len() >= FOLDERS {
                return refuse("folder-limit");
            }
            if current.folders.iter().any(|(folder, _)| folder == id) {
                return refuse("taken-id");
            }
            let name = checked_name(name)?;
            let placement = match workflow_ids {
                Some(ids) => placed(&current.placement, ids, id, known)?,
                None => current.placement.clone(),
            };
            let mut folders = current.folders.clone();
            folders.push((id.clone(), name));
            Ok(Some(Snapshot { revision, folders, placement }))
        }
        Action::Rename { folder_id, name } => {
            let folder = require_folder(current, folder_id)?;
            let name = checked_name(name)?;
            if name == folder.1 {
                return Ok(None);
            }
            let folders = current
                .folders
                .iter()
                .map(|(id, old)| if id == folder_id { (id.clone(), name.clone()) } else { (id.clone(), old.clone()) })
                .collect();
            Ok(Some(Snapshot { revision, folders, placement: current.placement.clone() }))
        }
        Action::Delete { folder_id } => {
            require_folder(current, folder_id)?;
            let folders = current.folders.iter().filter(|(id, _)| id != folder_id).cloned().collect();
            let mut placement = current.placement.clone();
            placement.retain(|_, folder| folder.as_str() != Some(folder_id));
            Ok(Some(Snapshot { revision, folders, placement }))
        }
        Action::Place { workflow_ids, folder_id } => {
            let placement = match folder_id {
                None => {
                    if workflow_ids.len() > WORKFLOWS {
                        return refuse("placement-limit");
                    }
                    let mut placement = current.placement.clone();
                    for workflow_id in workflow_ids {
                        placement.shift_remove(workflow_id);
                    }
                    placement
                }
                Some(folder_id) => {
                    require_folder(current, folder_id)?;
                    placed(&current.placement, workflow_ids, folder_id, known)?
                }
            };
            if same_placement(&placement, &current.placement) {
                return Ok(None);
            }
            Ok(Some(Snapshot { revision, folders: current.folders.clone(), placement }))
        }
    }
}

/// `decodeWorkflowFoldersSnapshot`.
pub fn decode(value: &Value) -> Outcome<Snapshot> {
    let Some(file) = value.as_object() else { return invalid("workflow folders") };
    let revision = match file.get("revision").and_then(Value::as_f64) {
        Some(n) if n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n) => n as u64,
        _ => return invalid("workflow folders revision"),
    };
    let list = match file.get("folders").and_then(Value::as_array) {
        Some(list) if list.len() <= FOLDERS => list,
        _ => return invalid("workflow folders"),
    };
    let mut folders: Vec<(String, String)> = Vec::new();
    for folder in list {
        if !folder.is_object() {
            return invalid("workflow folder");
        }
        let id = identifier(folder.get("id"), "workflow folder")?;
        let name = folder_name(folder.get("name"))?;
        if !folders.iter().any(|(known, _)| *known == id) {
            folders.push((id, name));
        }
    }
    let Some(stored) = file.get("placement").and_then(Value::as_object) else {
        return invalid("workflow folder placement");
    };
    if stored.len() > PLACEMENTS {
        return invalid("workflow folder placement");
    }
    let mut placement = Map::new();
    for (workflow_id, folder_id) in stored {
        identifier(Some(&json!(workflow_id)), "workflow folder workflow")?;
        let folder_id = identifier(Some(folder_id), "workflow folder")?;
        placement.insert(workflow_id.clone(), json!(folder_id));
    }
    placement.retain(|_, folder| folders.iter().any(|(id, _)| Some(id.as_str()) == folder.as_str()));
    Ok(Snapshot { revision, folders, placement })
}

/// `isEmptyStoredFile`.
fn is_empty_stored_file(contents: &str) -> bool {
    js::trim(&contents.replace('\0', "")).is_empty()
}

enum OneFile {
    Missing,
    Unreadable,
    Kept,
    Damaged,
    Loaded(Snapshot),
}

/// `setAsideDamagedFile`: `<path>.corrupt-<ms>`, errors ignored.
fn set_aside(path: &Path) {
    let target = PathBuf::from(format!("{}.corrupt-{}", path.display(), js::now_ms()));
    let _ = std::fs::rename(path, target);
}

fn read_one(path: &Path) -> OneFile {
    let contents = match std::fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return OneFile::Missing,
        Err(_) => return OneFile::Unreadable,
    };
    let parsed = if is_empty_stored_file(&contents) {
        None
    } else {
        serde_json::from_str::<Value>(contents.strip_prefix('\u{feff}').unwrap_or(&contents)).ok()
    };
    let file = parsed.filter(Value::is_object);
    let version = file.as_ref().and_then(|file| file.get("version")).and_then(Value::as_f64);
    if version.is_some_and(|version| version > STORED_VERSION) {
        return OneFile::Kept;
    }
    if let (Some(file), Some(STORED_VERSION)) = (&file, version)
        && let Ok(snapshot) = decode(file)
    {
        return OneFile::Loaded(snapshot);
    }
    set_aside(path);
    OneFile::Damaged
}

/// `readVersionedJsonFile`: the snapshot (none when missing or damaged) and the path that later writes go to.
fn read_versioned(path: &Path) -> (Option<Snapshot>, PathBuf) {
    match read_one(path) {
        OneFile::Loaded(snapshot) => (Some(snapshot), path.to_path_buf()),
        OneFile::Missing | OneFile::Damaged => (None, path.to_path_buf()),
        OneFile::Kept | OneFile::Unreadable => {
            let fallback = PathBuf::from(format!("{}.v1", path.display()));
            match read_one(&fallback) {
                OneFile::Loaded(snapshot) => (Some(snapshot), fallback),
                _ => (None, fallback),
            }
        }
    }
}

struct Loaded {
    snapshot: Snapshot,
    write_path: PathBuf,
}

/// `WorkflowFoldersStore`: loaded at the first use (Electron loads it at the start), one change at a time.
pub struct FolderStore {
    path: PathBuf,
    state: Mutex<Option<Loaded>>,
}

impl FolderStore {
    pub fn new(user_data: &Path) -> Self {
        Self { path: user_data.join(FILE), state: Mutex::new(None) }
    }

    fn with<T>(&self, work: impl FnOnce(&mut Loaded) -> Outcome<T>) -> Outcome<T> {
        let mut slot = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            if let Some(parent) = self.path.parent() {
                make_private_folder(parent)?;
            }
            let (snapshot, write_path) = read_versioned(&self.path);
            *slot = Some(Loaded { snapshot: snapshot.unwrap_or_default(), write_path });
        }
        match slot.as_mut() {
            Some(loaded) => work(loaded),
            None => Err(Failure::text(text("error.app.notReady"))),
        }
    }

    /// `getSnapshot({ workflowIds })`.
    pub fn snapshot(&self, workflow_ids: &HashSet<String>) -> Outcome<Value> {
        self.with(|loaded| Ok(loaded.snapshot.pruned(workflow_ids).to_value()))
    }

    /// `mutate(action, { workflowIds })`: the snapshot after the action, and whether it changed (then the file is
    /// written and the change listeners run: `notifyWorkflowFoldersChanged`).
    pub fn mutate(&self, action: &Action, workflow_ids: &HashSet<String>) -> Outcome<(Value, bool)> {
        self.with(|loaded| {
            let current = loaded.snapshot.pruned(workflow_ids);
            let changed = match apply(&current, action, workflow_ids)? {
                Some(next) => {
                    let mut file = Map::new();
                    file.insert("version".into(), json!(1));
                    if let Value::Object(fields) = next.to_value() {
                        file.extend(fields);
                    }
                    let content = format!("{}\n", stringify(&Value::Object(file)));
                    write_atomic(&loaded.write_path, content.as_bytes()).map_err(Failure::from)?;
                    loaded.snapshot = next;
                    true
                }
                None => false,
            };
            Ok((loaded.snapshot.pruned(workflow_ids).to_value(), changed))
        })
    }
}

/// `mkdir(dirname(path), { recursive: true, mode: 0o700 })`.
fn make_private_folder(folder: &Path) -> Outcome<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(folder).map_err(|error| {
        let (code, text) = crate::fail::node_error_code(&error);
        Failure::with_reference(format!("{code}: {text}, mkdir '{}'", folder.display()), format!("errno/{code}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> HashSet<String> {
        list.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn actions_and_refusals() {
        let known = ids(&["w1", "w2"]);
        let empty = Snapshot::default();
        let created = apply(&empty, &Action::Create { id: "f".into(), name: " A ".into(), workflow_ids: Some(vec!["w1".into(), "w1".into()]) }, &known)
            .unwrap()
            .unwrap();
        assert_eq!(created.to_value(), json!({ "revision": 1, "folders": [{ "id": "f", "name": "A" }], "placement": { "w1": "f" } }));
        let taken = apply(&created, &Action::Create { id: "f".into(), name: "B".into(), workflow_ids: None }, &known).unwrap_err();
        assert_eq!((taken.message.as_str(), taken.reference.as_deref()), ("Invalid workflow folder.", Some("error/WorkflowFolderChangeRefused")));
        let unknown = apply(&created, &Action::Place { workflow_ids: vec!["w9".into()], folder_id: Some("f".into()) }, &known).unwrap_err();
        assert_eq!(unknown.message, text("error.workflow.missing"));
        assert_eq!(apply(&created, &Action::Rename { folder_id: "f".into(), name: "A".into() }, &known).unwrap(), None);
        assert_eq!(apply(&created, &Action::Place { workflow_ids: vec!["w1".into()], folder_id: Some("f".into()) }, &known).unwrap(), None);
        let name = apply(&created, &Action::Rename { folder_id: "f".into(), name: "  ".into() }, &known).unwrap_err();
        assert_eq!(name.message, "A folder name must have 1 to 80 characters.");
        let gone = apply(&created, &Action::Delete { folder_id: "x".into() }, &known).unwrap_err();
        assert_eq!(gone.message, text("error.backend.libraryFolderGone"));
        let deleted = apply(&created, &Action::Delete { folder_id: "f".into() }, &known).unwrap().unwrap();
        assert_eq!(deleted.to_value(), json!({ "revision": 2, "folders": [], "placement": {} }));
    }

    #[test]
    fn parse_texts() {
        assert_eq!(parse_action(&json!({ "type": "create", "id": "f", "name": "A", "x": 1 })).unwrap_err().message, "Invalid workflow folder action.");
        assert_eq!(parse_action(&json!({ "type": "create", "id": "f", "name": "A", "workflowIds": null })).unwrap_err().message, "Invalid workflow folder workflows.");
        assert_eq!(parse_action(&json!({ "type": "place", "workflowIds": [] })).unwrap_err().message, "Invalid workflow folder.");
        assert_eq!(parse_action(&json!({ "type": "rename", "folderId": "f", "name": "" })).unwrap_err().message, "Invalid workflow folder name.");
        assert_eq!(parse_action(&json!({ "type": "place", "workflowIds": ["a"], "folderId": null })).unwrap(), Action::Place { workflow_ids: vec!["a".into()], folder_id: None });
    }

    #[test]
    fn store_file_round_trip_and_damage() {
        let dir = tempfile::tempdir().unwrap();
        let store = FolderStore::new(dir.path());
        let known = ids(&["w1"]);
        let (snapshot, changed) = store.mutate(&Action::Create { id: "f".into(), name: "A".into(), workflow_ids: Some(vec!["w1".into()]) }, &known).unwrap();
        assert!(changed);
        assert_eq!(snapshot["placement"], json!({ "w1": "f" }));
        let written = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert_eq!(written, "{\"version\":1,\"revision\":1,\"folders\":[{\"id\":\"f\",\"name\":\"A\"}],\"placement\":{\"w1\":\"f\"}}\n");
        assert_eq!(FolderStore::new(dir.path()).snapshot(&ids(&[])).unwrap(), json!({ "revision": 1, "folders": [{ "id": "f", "name": "A" }], "placement": {} }));
        std::fs::write(dir.path().join(FILE), "{oops").unwrap();
        assert_eq!(FolderStore::new(dir.path()).snapshot(&known).unwrap(), json!({ "revision": 0, "folders": [], "placement": {} }));
        assert!(std::fs::read_dir(dir.path()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".corrupt-")));
        std::fs::write(dir.path().join(FILE), "{\"version\":2}").unwrap();
        std::fs::write(dir.path().join(format!("{FILE}.v1")), written).unwrap();
        assert_eq!(FolderStore::new(dir.path()).snapshot(&known).unwrap()["revision"], json!(1));
    }
}
