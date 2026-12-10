//! The exports against `maintenance-service.ts`: what goes in, what stays out (secrets, workspace paths), the
//! canceled dialog and the trace summary.
use super::*;
use async_trait::async_trait;
use codebot_app_services::{AgentService, ShellEffects};
use std::sync::{Arc, Mutex};

/// A registered secret (a test key, W-11) and a token shape that the redaction knows.
const SECRET: &str = "core3b-test-secret-0123456789";
const BEARER: &str = "Bearer abcdefghijklmnopqrstuvwxyz012345";

struct Fake {
    save_to: Option<PathBuf>,
    attachment: PathBuf,
    dialogs: Mutex<Vec<Value>>,
}

#[async_trait]
impl ShellEffects for Fake {
    async fn show_save_dialog(&self, options: Value) -> Result<Value, ServiceError> {
        self.dialogs.lock().unwrap().push(options);
        Ok(match &self.save_to {
            Some(path) => json!({ "canceled": false, "filePath": path.to_string_lossy() }),
            None => json!({ "canceled": true }),
        })
    }
    fn documents_folder(&self) -> Option<PathBuf> {
        Some(PathBuf::from("/Documents"))
    }
    async fn update_status(&self) -> Result<Value, ServiceError> {
        Ok(json!({ "phase": "idle", "currentVersion": "1.2.3", "availableVersion": null, "checkedAt": null,
            "errorCode": null, "message": "raw text that stays out" }))
    }
    async fn update_diagnostics(&self) -> Result<Value, ServiceError> {
        Ok(json!([]))
    }
    async fn resource_diagnostics(&self) -> Result<Value, ServiceError> {
        Ok(json!({ "samples": 0 }))
    }
    async fn list_browser_tabs(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(vec![json!({ "url": "https://example.com/private" }), json!({})])
    }
    async fn browser_control_state(&self) -> Result<Value, ServiceError> {
        Ok(json!({ "sessions": [{}] }))
    }
}

#[async_trait]
impl AgentService for Fake {
    async fn list_agents(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(vec![json!({ "id": "a1", "provider": "codex", "name": "Ada", "workspacePath": "/Users/someone/work",
            "avatarSeed": "s", "extra": "not copied" })])
    }
    async fn read_conversation(&self, agent_id: &str) -> Result<Value, ServiceError> {
        Ok(json!({ "agentId": agent_id, "messages": [{ "text": format!("my key is {SECRET} and {BEARER}") }] }))
    }
    async fn list_queue(&self, agent_id: &str) -> Result<Value, ServiceError> {
        Ok(json!({ "agentId": agent_id, "deliveries": [{ "status": "queued" }, { "status": "failed" },
            { "status": "queued" }] }))
    }
    async fn list_memories(&self, agent_id: &str) -> Result<Vec<Value>, ServiceError> {
        Ok(vec![json!({ "agentId": agent_id, "text": "likes tea" })])
    }
    async fn list_export_attachments(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(vec![
            json!({ "sourcePath": self.attachment.to_string_lossy(), "relativePath": "attachments/a1/note.txt" }),
            json!({ "sourcePath": self.attachment.to_string_lossy(), "relativePath": "../escaped.txt" }),
        ])
    }
    async fn get_status(&self) -> Result<Value, ServiceError> {
        Ok(json!({ "phase": "ready", "cliVersion": "0.9", "auth": { "kind": "chatgpt", "email": "a@b.c" },
            "capabilities": { "images": true }, "fullAccess": false }))
    }
    async fn list_mcp_servers(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(vec![
            json!({ "id": "m1", "transport": "stdio", "enabled": true, "command": "/bin/secret-tool" }),
            json!({ "id": "m2", "transport": "http", "enabled": false, "url": "https://example.com" }),
        ])
    }
}

fn app(folder: &Path, save_to: Option<PathBuf>) -> (App, Arc<Fake>) {
    let attachment = folder.join("note.txt");
    std::fs::write(&attachment, "attached words").unwrap();
    let fake = Arc::new(Fake { save_to, attachment, dialogs: Mutex::new(Vec::new()) });
    let services = AppServices::not_ready();
    services.install_shell(fake.clone());
    services.install_agents(fake.clone());
    let logs = folder.join("logs");
    (App { services, version: "1.2.3".to_owned(), packaged: false, logs }, fake)
}

/// The files of a zip, unpacked by the system's tool.
fn unzip(archive: &Path, into: &Path) {
    let status = if cfg!(target_os = "macos") {
        std::process::Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(archive).arg(into).status()
    } else if cfg!(windows) {
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!("Expand-Archive -LiteralPath '{}' -DestinationPath '{}'", archive.display(), into.display()))
            .status()
    } else {
        std::process::Command::new("unzip").arg("-q").arg(archive).arg("-d").arg(into).status()
    };
    assert!(status.unwrap().success());
}

#[tokio::test]
async fn the_backup_has_the_manifest_and_attachments_and_no_secret() {
    codebot_runtime::redaction::register_secret_value(SECRET, false);
    let folder = tempfile::tempdir().unwrap();
    let destination = folder.path().join("backup.zip");
    let (app, fake) = app(folder.path(), Some(destination.clone()));
    assert_eq!(export_data(app).await.unwrap(), json!({ "saved": true }));

    let dialog = fake.dialogs.lock().unwrap()[0].clone();
    let name = dialog["defaultPath"].as_str().unwrap();
    assert!(name.starts_with("/Documents") && name.contains("CodeBot-backup-") && name.ends_with(".zip"), "{dialog}");
    assert_eq!(dialog["filters"], json!([{ "name": "ZIP archive", "extensions": ["zip"] }]));
    assert_eq!(dialog["showsTagField"], false);
    let leftovers: Vec<_> = std::fs::read_dir(folder.path())
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.contains(".tmp.zip"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    let unpacked = folder.path().join("unpacked");
    std::fs::create_dir(&unpacked).unwrap();
    unzip(&destination, &unpacked);
    let root = unpacked.join(BACKUP_FOLDER);
    let text = std::fs::read_to_string(root.join(MANIFEST_FILE)).unwrap();
    assert!(text.ends_with("}\n") && text.contains("\n  \"schemaVersion\": 4,"), "two-space JSON and a line end");
    assert!(!text.contains(SECRET), "the registered secret is redacted: {text}");
    assert!(!text.contains("abcdefghijklmnopqrstuvwxyz012345"), "the bearer token is redacted: {text}");
    assert!(!text.contains("/Users/someone/work"), "no workspace path");
    let manifest: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(manifest["application"], json!({ "name": "CodeBot", "version": "1.2.3" }));
    assert_eq!(manifest["agents"], json!([{ "id": "a1", "provider": "codex", "name": "Ada", "avatarSeed": "s" }]));
    assert_eq!(manifest["memories"], json!([{ "agentId": "a1", "text": "likes tea" }]));
    assert_eq!(manifest["queues"][0]["deliveries"].as_array().unwrap().len(), 3);
    assert_eq!(manifest["conversations"][0]["agentId"], "a1");
    assert_eq!(manifest["scope"]["excludes"][3], "custom agent environment values");
    assert_eq!(std::fs::read_to_string(root.join("attachments/a1/note.txt")).unwrap(), "attached words");
    assert!(!unpacked.join("escaped.txt").exists() && !folder.path().join("escaped.txt").exists());
}

#[tokio::test]
async fn a_canceled_dialog_saves_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let (data, _) = app(folder.path(), None);
    assert_eq!(export_data(data).await.unwrap(), json!({ "saved": false }));
    let (diagnostics, _) = app(folder.path(), None);
    assert_eq!(export_diagnostics(diagnostics).await.unwrap(), json!({ "saved": false }));
}

#[tokio::test]
async fn without_a_shell_the_export_fails_and_writes_nothing() {
    let services = AppServices::not_ready();
    let folder = tempfile::tempdir().unwrap();
    let app = App { services, version: String::new(), packaged: false, logs: folder.path().join("logs") };
    assert!(export_data(app.clone()).await.is_err());
    assert!(export_diagnostics(app).await.is_err());
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn the_diagnostics_have_counts_and_states_only() {
    let folder = tempfile::tempdir().unwrap();
    let destination = folder.path().join("diagnostics.json");
    let (app, fake) = app(folder.path(), Some(destination.clone()));
    std::fs::create_dir_all(&app.logs).unwrap();
    std::fs::write(
        app.logs.join("trace.ndjson"),
        "{\"kind\":\"ipc\",\"name\":\"b\",\"durationMs\":5,\"outcome\":\"ok\"}\nnot json\n",
    )
    .unwrap();
    assert_eq!(export_diagnostics(app).await.unwrap(), json!({ "saved": true }));
    let dialog = fake.dialogs.lock().unwrap()[0].clone();
    assert_eq!(dialog["filters"], json!([{ "name": "JSON document", "extensions": ["json"] }]));
    let text = std::fs::read_to_string(&destination).unwrap();
    assert!(text.ends_with("}\n"));
    for private in ["a@b.c", "secret-tool", "example.com", "raw text", "/Users/someone"] {
        assert!(!text.contains(private), "{private} stays out: {text}");
    }
    let file: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(file["schemaVersion"], 4);
    assert_eq!(
        file["agent"],
        json!({ "phase": "ready", "cliVersion": "0.9", "authentication": "chatgpt", "capabilities": { "images": true },
            "fullAccess": false, "agentCount": 1, "queues": [{ "agentId": "a1", "deliveries": { "queued": 2,
            "starting": 0, "running": 0, "completed": 0, "failed": 1, "interrupted": 0, "cancelled": 0 } }] })
    );
    assert_eq!(
        file["mcpServers"],
        json!({ "count": 2, "enabledCount": 1, "servers": [
            { "mcpServerId": "m1", "transport": "stdio", "enabled": true },
            { "mcpServerId": "m2", "transport": "http", "enabled": false }] })
    );
    assert_eq!(file["browser"], json!({ "tabCount": 2, "activeControlCount": 1 }));
    assert_eq!(
        file["update"],
        json!({ "phase": "idle", "currentVersion": "1.2.3", "availableVersion": null, "checkedAt": null,
            "errorCode": null, "history": [] })
    );
    assert_eq!(file["application"]["version"], "1.2.3");
    assert_eq!(file["trace"], json!([{ "kind": "ipc", "name": "b", "count": 1, "outcomes": { "ok": 1 }, "p95Ms": 5,
        "maxMs": 5 }]));
    assert_eq!(file["privacy"], PRIVACY);
}

#[test]
fn the_trace_summary_is_that_of_trace_file_summarize() {
    let folder = tempfile::tempdir().unwrap();
    let line = |kind: &str, name: &str, ms: f64, outcome: &str| {
        json!({ "kind": kind, "name": name, "durationMs": ms, "outcome": outcome }).to_string()
    };
    let old = [line("turn", "B", 1.5, "ok")].join("\n");
    let mut new: Vec<String> = (1..=20).map(|ms| line("ipc", "a", f64::from(ms), "ok")).collect();
    new.push(line("ipc", "a", 30.0, "error"));
    new.push(line("other", "x", 1.0, "ok"));
    new.push(json!({ "kind": "ipc", "name": "a", "durationMs": "5", "outcome": "ok" }).to_string());
    std::fs::write(folder.path().join("trace.ndjson.1"), format!("{old}\n")).unwrap();
    std::fs::write(folder.path().join("trace.ndjson"), new.join("\n")).unwrap();
    assert_eq!(
        summarize_trace(folder.path()),
        json!([
            { "kind": "ipc", "name": "a", "count": 21, "outcomes": { "ok": 20, "error": 1 }, "p95Ms": 20, "maxMs": 30 },
            { "kind": "turn", "name": "B", "count": 1, "outcomes": { "ok": 1 }, "p95Ms": 1.5, "maxMs": 1.5 },
        ])
    );
    assert_eq!(summarize_trace(&folder.path().join("missing")), json!([]));
}

/// The exports over the real agent host (not a fake agent service): the shell saves to a folder of the test (as the
/// test mode of the Tauri shell does with `CODEBOT_SHELL_TEST_SAVE_DIR`), and the file is there.
fn real_app(folder: &Path, save_to: PathBuf) -> (App, Arc<codebot_agent_host::host::AgentHost>) {
    use codebot_agent_host::host::{AgentHost, AgentHostConfig};
    let (app, _) = app(folder, Some(save_to));
    let host = AgentHost::new(AgentHostConfig {
        user_data: folder.join("user-data"),
        home: folder.join("home"),
        app_version: "1.2.3".into(),
        db: Arc::new(codebot_db::endpoints::MainDb::new(None)),
        services: app.services.clone(),
    });
    app.services.install_agents(host.clone());
    (app, host)
}

fn storage_3_folder() -> PathBuf {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../data/storage-3");
    std::fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(base).unwrap().keep()
}

#[tokio::test]
async fn the_real_host_backup_has_the_memories_and_redacts_secrets() {
    codebot_runtime::redaction::register_secret_value(SECRET, false);
    let folder = storage_3_folder();
    let destination = folder.join("backup.zip");
    let (app, host) = real_app(&folder, destination.clone());
    let input = json!({ "projectId": "project-1", "name": "Ada", "role": "Reviewer", "avatarSeed": "seed-1" });
    let agent = app.services.agents().create_project_agent(input).await.unwrap();
    let id = agent["id"].as_str().unwrap().to_owned();
    let memory = {
        let id = id.clone();
        host.run(move |host| async move { host.memories().with(&host, |m| m.create(&id, &format!("token {SECRET} and tea"))) })
            .await
            .unwrap()
            .unwrap()
    };
    assert_eq!(export_data(app).await.unwrap(), json!({ "saved": true }));
    let unpacked = folder.join("unpacked");
    std::fs::create_dir(&unpacked).unwrap();
    unzip(&destination, &unpacked);
    let text = std::fs::read_to_string(unpacked.join(BACKUP_FOLDER).join(MANIFEST_FILE)).unwrap();
    assert!(!text.contains(SECRET), "the secret is redacted: {text}");
    let manifest: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(manifest["schemaVersion"], 4);
    assert_eq!(manifest["agents"][0]["name"], "Ada");
    assert!(manifest["agents"][0].get("workspacePath").is_none());
    let memories = manifest["memories"].as_array().unwrap();
    assert_eq!(memories.len(), 1, "the backup has the agent's memory: {text}");
    assert_eq!(memories[0]["id"], memory.id);
    assert_eq!(memories[0]["agentId"], json!(id));
    assert!(memories[0]["text"].as_str().unwrap().ends_with(" and tea"));
    assert_eq!(manifest["conversations"][0]["agentId"], json!(id));
    assert_eq!(manifest["queues"][0]["agentId"], json!(id));
}

#[tokio::test]
async fn the_real_host_diagnostics_are_written_without_secrets_or_names() {
    codebot_runtime::redaction::register_secret_value(SECRET, false);
    let folder = storage_3_folder();
    let destination = folder.join("diagnostics.json");
    let (app, _host) = real_app(&folder, destination.clone());
    let input = json!({ "projectId": "project-1", "name": SECRET, "role": "Reviewer", "avatarSeed": "seed-1" });
    app.services.agents().create_project_agent(input).await.unwrap();
    assert_eq!(export_diagnostics(app).await.unwrap(), json!({ "saved": true }));
    let text = std::fs::read_to_string(&destination).unwrap();
    assert!(text.ends_with("}\n") && !text.contains(SECRET) && !text.contains("Reviewer"), "{text}");
    let file: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(file["schemaVersion"], 4);
    assert_eq!(file["agent"]["agentCount"], 1);
    assert_eq!(file["privacy"], PRIVACY);
    assert_eq!(file["application"]["version"], "1.2.3");
}
