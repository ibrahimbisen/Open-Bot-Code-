//! The two file sources of the storage scan that the agent service answers (STORAGE-3): `channelFiles(channelId)` and
//! `workflowFiles()` of `application-services.ts` (`storageSources`), the second one being `workflowFileOwners`
//! (`workflows/workflow-file-owners.ts`) over the workflow run store, the workflow store and the workflow folders file.
use crate::channels::contract::is_identifier;
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// `STORAGE_LIMITS.title`.
const TITLE: usize = 255;
/// The workflow folders file (`WORKFLOW_FOLDERS_FILE`) and its limits (`workflow-folders-store.ts`).
const FOLDERS_FILE: &str = "codebot-workflow-folders-v1.json";
const FOLDERS: usize = 200;
const FOLDER_NAME: usize = 80;
const PLACEMENTS: usize = 10_000;

/// `text.slice(0, limit)` of JavaScript: UTF-16 units.
fn slice_units(text: &str, limit: usize) -> String {
    let mut units = 0;
    let mut out = String::new();
    for ch in text.chars() {
        units += ch.len_utf16();
        if units > limit {
            break;
        }
        out.push(ch);
    }
    out
}

/// `channelFiles(channelId)`: `{ attachmentId, messageId }` of each file in the channel's shown messages, or `None`
/// when the channel does not exist.
pub fn channel_files(host: &AgentHost, channel_id: &str) -> AgentResult<Option<Vec<Value>>> {
    let store = crate::channels::store::store(host);
    if !store.exists(channel_id)? {
        return Ok(None);
    }
    let mut files = Vec::new();
    for entry in store.messages(channel_id, None, None)? {
        let attachments = entry["message"]["attachments"].as_array().cloned().unwrap_or_default();
        for attachment in attachments {
            files.push(json!({ "attachmentId": attachment["id"], "messageId": entry["id"] }));
        }
    }
    Ok(Some(files))
}

/// `WorkflowFoldersStore` as the scan sees it: the folders `(id, name)` and the placement of the workflows, read from
/// the stored file (a missing, damaged or newer file is empty, or the `.v1` file next to a newer one).
type Folders = (Vec<(String, String)>, Map<String, Value>);

fn read_folders(path: &Path) -> Option<Folders> {
    let bytes = std::fs::read(path).ok()?;
    let contents = String::from_utf8_lossy(&bytes).into_owned();
    let contents = contents.strip_prefix('\u{feff}').unwrap_or(&contents);
    let file: Value = serde_json::from_str(contents).ok().filter(Value::is_object)?;
    let version = file.get("version").and_then(Value::as_f64)?;
    if version > 1.0 {
        let fallback = format!("{}.v1", path.display());
        return if Path::new(&fallback) == path { None } else { read_folders(Path::new(&fallback)) };
    }
    if version != 1.0 {
        return None;
    }
    let revision = file.get("revision").and_then(Value::as_f64)?;
    if revision.fract() != 0.0 || !(0.0..=9_007_199_254_740_991.0).contains(&revision) {
        return None;
    }
    let list = file.get("folders")?.as_array().filter(|list| list.len() <= FOLDERS)?;
    let mut folders: Vec<(String, String)> = Vec::new();
    for folder in list {
        let object = folder.as_object()?;
        if !is_identifier(object.get("id")) {
            return None;
        }
        let name = object.get("name").and_then(Value::as_str).filter(|n| !n.is_empty() && n.encode_utf16().count() <= FOLDER_NAME)?;
        let id = object["id"].as_str()?.to_owned();
        if !folders.iter().any(|(known, _)| *known == id) {
            folders.push((id, name.to_owned()));
        }
    }
    let stored = file.get("placement")?.as_object().filter(|stored| stored.len() <= PLACEMENTS)?;
    let mut placement = Map::new();
    for (workflow_id, folder_id) in stored {
        if !is_identifier(Some(&json!(workflow_id))) || !is_identifier(Some(folder_id)) {
            return None;
        }
        if folders.iter().any(|(id, _)| Some(id.as_str()) == folder_id.as_str()) {
            placement.insert(workflow_id.clone(), folder_id.clone());
        }
    }
    Some((folders, placement))
}

/// `workflowFiles()`: `{ attachmentId, workflow: { id, name, folder }, createdAt }` of the images that workflow runs
/// made, the first owner of an attachment winning; a run of a workflow that is gone owns nothing.
pub fn workflow_files(host: &AgentHost) -> AgentResult<Vec<Value>> {
    let db_failure = |error: codebot_db::schema::DbError| AgentError::new(error.to_string());
    let outputs = host
        .with_db(|db| codebot_db::workflow_runs::call(db, "q", &json!({ "op": "mediaOutputs", "args": [] })))?
        .map_err(db_failure)?;
    let outputs = outputs.as_array().cloned().unwrap_or_default();
    if outputs.is_empty() {
        return Ok(Vec::new());
    }
    let summaries = host.with_db(|db| codebot_db::workflows::call(db, "summaries", &json!({})))?.map_err(db_failure)?;
    let summaries = summaries.as_array().cloned().unwrap_or_default();
    let ids: HashSet<&str> = summaries.iter().filter_map(|summary| summary["workflow_id"].as_str()).collect();
    let (folders, placement) = read_folders(&host.user_data().join(FOLDERS_FILE)).unwrap_or_default();
    let by_id: HashMap<&str, &str> = folders.iter().map(|(id, name)| (id.as_str(), name.as_str())).collect();
    let mut workflows: HashMap<String, Value> = HashMap::new();
    for summary in &summaries {
        let Some(id) = summary["workflow_id"].as_str() else { continue };
        let folder = placement
            .get(id)
            .and_then(Value::as_str)
            .filter(|_| ids.contains(id))
            .and_then(|folder_id| by_id.get(folder_id).map(|name| json!({ "id": folder_id, "name": slice_units(name, TITLE) })));
        let title = summary["title"].as_str().unwrap_or_default();
        workflows.insert(id.to_owned(), json!({ "id": id, "name": slice_units(title, TITLE), "folder": folder }));
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut owners = Vec::new();
    for output in &outputs {
        let (Some(attachment), Some(workflow_id)) = (output["output"].as_str(), output["workflow_id"].as_str()) else { continue };
        if seen.contains(attachment) {
            continue;
        }
        if let Some(workflow) = workflows.get(workflow_id) {
            seen.insert(attachment.to_owned());
            owners.push(json!({ "attachmentId": attachment, "workflow": workflow, "createdAt": output["ended_at"] }));
        }
    }
    Ok(owners)
}

#[cfg(test)]
mod tests {
    use crate::host::{AgentHost, AgentHostConfig};
    use codebot_app_services::AppServices;
    use codebot_db::endpoints::MainDb;
    use serde_json::{Value, json};
    use std::sync::Arc;

    /// A host on its own new folder under `data/storage-3` (never the user's data).
    fn host() -> (Arc<AgentHost>, AppServices) {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../data/storage-3");
        std::fs::create_dir_all(&base).expect("base");
        let folder = tempfile::tempdir_in(base).expect("temp folder").keep();
        let services = AppServices::not_ready();
        let host = AgentHost::new(AgentHostConfig {
            user_data: folder.join("user-data"),
            home: folder.join("home"),
            app_version: "0.0.0".into(),
            db: Arc::new(MainDb::new(None)),
            services: services.clone(),
        });
        services.install_agents(host.clone());
        (host, services)
    }

    fn sql(host: &AgentHost, statements: &str) {
        host.with_db(|db| db.connection().execute_batch(statements)).expect("db").expect("sql");
    }

    #[tokio::test]
    async fn channel_files_lists_the_attachments_of_the_shown_messages_and_none_for_a_missing_channel() {
        let (host, services) = host();
        let agents = services.agents();
        assert_eq!(agents.storage_channel_files("nope").await, Ok(None));
        let message = |id: &str, extra: Value| {
            let mut value = json!({
                "id": id, "channelId": "ch1", "sequence": 1, "author": { "kind": "member", "id": "u1", "name": "Ann" },
                "taskId": null, "superseded": false,
                "message": { "id": format!("c-{id}"), "text": "hi", "createdAt": "2026-01-01T00:00:00.000Z", "author": "user", "status": "completed",
                    "attachments": [{ "id": format!("att-{id}"), "name": "a.png", "size": 3, "kind": "image", "mimeType": "image/png", "previewKind": "image", "previewUrl": null }] },
            });
            value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            value.to_string().replace('\'', "''")
        };
        let (first, second, hidden) = (message("m1", json!({ "sequence": 1 })), message("m2", json!({ "sequence": 2 })), message("m3", json!({ "sequence": 3, "deleted": 1 })));
        sql(&host, &format!(
            "INSERT INTO projection_channels (channel_id, channel_json) VALUES ('ch1', '{{}}');
             INSERT INTO projection_channel_messages VALUES ('ch1', 'm2', 2, '{second}');
             INSERT INTO projection_channel_messages VALUES ('ch1', 'm1', 1, '{first}');
             INSERT INTO projection_channel_messages VALUES ('ch1', 'm3', 3, '{hidden}');
             INSERT INTO projection_channels (channel_id, channel_json) VALUES ('empty', '{{}}');"
        ));
        // Oldest first, as `channels.store.messages`; the deleted message is not shown.
        assert_eq!(
            agents.storage_channel_files("ch1").await,
            Ok(Some(vec![
                json!({ "attachmentId": "att-m1", "messageId": "m1" }),
                json!({ "attachmentId": "att-m2", "messageId": "m2" }),
            ]))
        );
        assert_eq!(agents.storage_channel_files("empty").await, Ok(Some(Vec::new())));
    }

    #[tokio::test]
    async fn workflow_files_name_the_workflow_and_its_folder_and_the_first_owner_wins() {
        let (host, services) = host();
        let agents = services.agents();
        assert_eq!(agents.storage_workflow_files().await, Ok(Vec::new()));
        let step = |id: &str, workflow: &str, output: &str, created: &str, ended: &str| {
            format!(
                "INSERT INTO workflow_steps (step_id, workflow_id, node_id, attempt, request_id, kind, status, output, ended_at, created_at, updated_at)
                 VALUES ('{id}', '{workflow}', 'n1', 1, 'r-{id}', 'image', 'done', '{output}', '{ended}', '{created}', '{created}');"
            )
        };
        sql(&host, &format!(
            "INSERT INTO workflows (workflow_id, title, created_at, updated_at) VALUES ('wf1', 'Flow one', 'a', 'a'), ('wf2', 'Flow two', 'a', 'a');
             {} {} {} {}
             INSERT INTO workflow_steps (step_id, workflow_id, node_id, attempt, request_id, kind, status, output, created_at, updated_at)
               VALUES ('s5', 'wf1', 'n1', 1, 'r-s5', 'prompt', 'done', 'text-out', '2026-01-05', '2026-01-05');",
            step("s1", "wf1", "gen1", "2026-01-01", "2026-01-01T01:00:00.000Z"),
            step("s2", "wf2", "gen1", "2026-01-02", "2026-01-02T01:00:00.000Z"),
            step("s3", "wf2", "gen2", "2026-01-03", "2026-01-03T01:00:00.000Z"),
            step("s4", "wf1", "gen3", "2026-01-04", "2026-01-04T01:00:00.000Z"),
        ));
        let folders = json!({ "version": 1, "revision": 2, "folders": [{ "id": "f1", "name": "Folder" }], "placement": { "wf2": "f1", "gone": "f1" } });
        std::fs::create_dir_all(host.user_data()).expect("user data");
        std::fs::write(host.user_data().join(super::FOLDERS_FILE), folders.to_string()).expect("folders");
        let wf1 = json!({ "id": "wf1", "name": "Flow one", "folder": null });
        let wf2 = json!({ "id": "wf2", "name": "Flow two", "folder": { "id": "f1", "name": "Folder" } });
        assert_eq!(
            agents.storage_workflow_files().await,
            Ok(vec![
                json!({ "attachmentId": "gen1", "workflow": wf1, "createdAt": "2026-01-01T01:00:00.000Z" }),
                json!({ "attachmentId": "gen2", "workflow": wf2, "createdAt": "2026-01-03T01:00:00.000Z" }),
                json!({ "attachmentId": "gen3", "workflow": wf1, "createdAt": "2026-01-04T01:00:00.000Z" }),
            ])
        );
        // A damaged folders file reads as no folders.
        std::fs::write(host.user_data().join(super::FOLDERS_FILE), "{not json").expect("damaged");
        let again = agents.storage_workflow_files().await.expect("files");
        assert!(again.iter().all(|file| file["workflow"]["folder"].is_null()), "{again:?}");
        assert_eq!(super::slice_units("a\u{1F600}b", 2), "a");
    }

    #[tokio::test]
    async fn list_memories_answers_the_agents_memories_and_refuses_an_unknown_agent() {
        let (host, services) = host();
        let agents = services.agents();
        let error = agents.list_memories("nobody").await.unwrap_err();
        assert_eq!(error.message, "Unknown agent: nobody");
        let input = json!({ "projectId": "project-1", "name": "Ada", "role": "Reviewer", "avatarSeed": "seed-1" });
        let agent = agents.create_project_agent(input).await.expect("agent");
        let id = agent["id"].as_str().unwrap().to_owned();
        assert_eq!(agents.list_memories(&id).await, Ok(Vec::new()));
        let made = {
            let id = id.clone();
            host.run(move |host| async move { host.memories().with(&host, |memories| memories.create(&id, "Likes tea")) })
                .await
                .expect("thread")
                .expect("memory")
        };
        let listed = agents.list_memories(&id).await.expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], serde_json::to_value(&made).unwrap());
        assert_eq!(listed[0]["text"], "Likes tea");
        assert_eq!(listed[0]["origin"], "manual");
        assert_eq!(listed[0]["agentId"], json!(id));
        assert!(listed[0]["sourceTurnId"].is_null());
        let keys: Vec<&str> = listed[0].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["id", "text", "origin", "sourceTurnId", "createdAt", "updatedAt", "agentId"]);
    }
}
