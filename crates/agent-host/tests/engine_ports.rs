//! Replays `tests/fixtures/engine-ports.json` (recorded from the TypeScript modules by `tools/record-engine-ports.ts`):
//! the answers of the engine ports that AGENT-ENGINES gives in `src/engine_routes/` (workspace sandbox, lock level,
//! folder lock, workspace instructions, tool catalog, developer context and the option callbacks of the thread
//! lifecycle). The test makes the recorder's folder tree in a temporary folder, stores the recorder's channel folders
//! as channel rows of the host's database, and sends each case, in order, to the host's port table.
//!
//! The tree has symbolic links, so the test runs where links can be made without rights (not Windows).
#![cfg(unix)]

use codebot_agent_host::host::{AgentHost, AgentHostConfig};
use codebot_app_services::AppServices;
use codebot_db::endpoints::MainDb;
use codebot_runtime::host_ports::HostCall;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/engine-ports.json")).expect("the fixture is JSON")
}

/// The recorder's tree (`tree` of `record-engine-ports.ts`).
fn make_tree(root: &Path) {
    let dir = |path: &str| std::fs::create_dir_all(root.join(path)).unwrap();
    let file = |path: &str, text: &str| std::fs::write(root.join(path), text).unwrap();
    let link = |path: &str, target: &str| std::os::unix::fs::symlink(target, root.join(path)).unwrap();
    for folder in ["data", "shared", "ws1", "ws1/secret", "extra", "chan", "ws2", "ws3", "ws4", "outside"] {
        dir(folder);
    }
    file("ws1/AGENTS.md", "  Use tabs.\n\n");
    file("file.txt", "not a folder");
    file("ws2/notes.md", "Read me.");
    link("ws2/CLAUDE.md", "notes.md");
    file("ws3/AGENTS.md", &"x".repeat(70_000));
    file("outside/AGENTS.md", "Outside.");
    link("ws4/AGENTS.md", "../outside/AGENTS.md");
}

fn scope_of(name: &str) -> &'static str {
    match name {
        "threads" => "threads",
        "drain" => "drain",
        "turns" => "turns",
        "boot" => "boot",
        other => panic!("unknown scope {other}"),
    }
}

/// `$ROOT` in a recorded value is the temporary folder.
fn with_root(value: &Value, root: &str) -> Value {
    serde_json::from_str(&value.to_string().replace("$ROOT", root)).unwrap()
}

fn without_root(value: &Value, root: &str) -> Value {
    serde_json::from_str(&value.to_string().replace(root, "$ROOT")).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_engine_port_answers_match_electron() {
    let fixture = fixture();
    let folder = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(folder.path()).unwrap();
    let root_text = root.display().to_string();
    make_tree(&root);
    let host = AgentHost::new(AgentHostConfig {
        user_data: root.join("data"),
        home: root.join("home"),
        app_version: "0.0.0".into(),
        db: Arc::new(MainDb::new(None)),
        services: AppServices::not_ready(),
    });
    // `ChannelStore.memberFolders`: one channel per agent with its folders.
    let channels = with_root(&fixture["channelFolders"], &root_text);
    host.with_db(|db| {
        for (index, (agent_id, folders)) in channels.as_object().unwrap().iter().enumerate() {
            let channel = json!({ "folders": folders, "members": [{ "agentId": agent_id }], "archived": false });
            db.connection()
                .execute(
                    "INSERT INTO projection_channels (channel_id, channel_json) VALUES (?, ?)",
                    [format!("channel-{index}"), channel.to_string()],
                )
                .expect("a channel row");
        }
    })
    .expect("the database opens");

    let same_platform = fixture["platform"].as_str() == Some(platform());
    let mut differences = Vec::new();
    let mut checked = 0;
    for case in fixture["cases"].as_array().unwrap() {
        let port = case["port"].as_str().unwrap().to_string();
        if port == "developer.context" && !same_platform {
            continue;
        }
        let call = HostCall {
            scope: scope_of(case["scope"].as_str().unwrap()),
            ctx: None,
            name: port.clone(),
            args: with_root(&case["args"], &root_text).as_array().unwrap().clone(),
        };
        let result = host
            .run(move |host| async move { host.ports().handle_async(&call).await })
            .await
            .expect("the agent thread runs");
        let got = match result {
            Ok(answer) => json!({ "answer": without_root(&answer, &root_text) }),
            Err(error) => json!({ "error": error.replace(&root_text, "$ROOT") }),
        };
        let want = match case.get("error") {
            Some(error) => json!({ "error": error }),
            None => json!({ "answer": case["answer"] }),
        };
        checked += 1;
        if got != want {
            let short = |value: &Value| value.to_string().chars().take(600).collect::<String>();
            differences.push(format!(
                "{} {} {}\n  want {}\n  got  {}",
                case["scope"],
                port,
                short(&case["args"]),
                short(&want),
                short(&got)
            ));
        }
    }
    assert!(checked > 100, "only {checked} cases ran");
    assert!(differences.is_empty(), "{} of {checked} cases differ:\n{}", differences.len(), differences.join("\n"));
}

/// `process.platform`.
fn platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    }
}
