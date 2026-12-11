//! "Use my Claude Code setup" against the fake CLI (`claude-probe`) with a fake HOME: with the switch on, the CLI
//! gets the user setting source and no `claudeMdExcludes` for `~/.claude/CLAUDE.md`; with it off, it gets neither the
//! user source nor the user's CLAUDE.md (excluded). No real model call, no real `~/.claude`.
use async_trait::async_trait;
use codebot_claude::agent::{AgentEvent, ClaudeAgentClient, ClaudeCli, ClaudeHost, CliSource};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Host {
    env: Vec<(String, String)>,
    config: String,
    home: PathBuf,
    user_setup: bool,
}

#[async_trait]
impl ClaudeHost for Host {
    fn agent_environment(&self) -> Option<Vec<(String, String)>> {
        Some(vec![("CLAUDE_CONFIG_DIR".into(), self.config.clone())])
    }
    fn process_environment(&self) -> Vec<(String, String)> {
        self.env.clone()
    }
    fn os_home(&self) -> PathBuf {
        self.home.clone()
    }
    fn user_setup(&self) -> bool {
        self.user_setup
    }
}

fn argv_of_one_turn(user_setup: bool) -> Vec<String> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let obc = std::env::var("OBC").map(PathBuf::from).unwrap_or_else(|_| manifest.join("../../.."));
    let data = obc.join(format!("tmp/user-setup-test-{}-{user_setup}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let home = data.join("home");
    let config = home.join(".claude");
    let work = data.join("work");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(data.join("tmp")).unwrap();
    std::fs::write(config.join("CLAUDE.md"), "Reply like a friend texting me.").unwrap();
    let wire = data.join("wire.jsonl");
    let probe = env!("CARGO_BIN_EXE_claude-probe").to_string();
    let env = vec![
        ("HOME".into(), home.to_string_lossy().into_owned()),
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("TMPDIR".into(), data.join("tmp").to_string_lossy().into_owned()),
        ("CLAUDE_CONFIG_DIR".into(), config.to_string_lossy().into_owned()),
        ("CLAUDE_PROBE_FAKE".into(), manifest.join("golden/traces/plain.jsonl").to_string_lossy().into_owned()),
        ("CLAUDE_PROBE_SEGMENT".into(), "0".into()),
        ("CLAUDE_PROBE_RECORD".into(), wire.to_string_lossy().into_owned()),
    ];
    let host = Arc::new(Host { env, config: config.to_string_lossy().into_owned(), home: home.clone(), user_setup });
    let cli = ClaudeCli { executable: probe, version: "2.1.336".into(), source: CliSource::System, ..ClaudeCli::default() };
    let argv = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap().block_on(async {
        let (client, mut rx) = ClaudeAgentClient::new(host, cli);
        client.start();
        let started = client
            .request("thread/start", json!({"cwd": work.to_string_lossy(), "model": "haiku", "developerInstructions": "x"}), None)
            .await
            .unwrap();
        let thread = started["thread"]["id"].as_str().unwrap().to_string();
        client
            .request(
                "turn/start",
                json!({"threadId": thread, "clientTurnId": "11111111-1111-4111-8111-111111111111", "input": [{"type": "text", "text": "ping"}]}),
                None,
            )
            .await
            .unwrap();
        let until = Instant::now() + Duration::from_secs(30);
        let mut done = false;
        while !done && Instant::now() < until {
            while let Ok(event) = rx.try_recv() {
                if matches!(&event, AgentEvent::Notification { method, .. } if method == "turn/completed") {
                    done = true;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(done, "the fake CLI answered");
        client.stop().await;
        let text = std::fs::read_to_string(&wire).unwrap_or_default();
        let first: Value = text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find(|v| v.get("argv").is_some()).expect("argv recorded");
        first["argv"].as_array().unwrap().iter().map(|v| v.as_str().unwrap_or_default().to_string()).collect::<Vec<_>>()
    });
    let _ = std::fs::remove_dir_all(&data);
    argv
}

fn flag<'a>(argv: &'a [String], name: &str) -> Option<&'a str> {
    argv.iter().find_map(|arg| arg.strip_prefix(name))
}

#[test]
fn with_the_user_setup_on_claude_loads_the_user_source_and_the_user_claude_md() {
    let argv = argv_of_one_turn(true);
    assert_eq!(flag(&argv, "--setting-sources="), Some("user,project,local"), "{argv:?}");
    let settings = argv.iter().skip_while(|arg| *arg != "--settings").nth(1).expect("--settings");
    assert!(!settings.contains("claudeMdExcludes"), "{settings}");
}

#[test]
fn with_the_user_setup_off_claude_excludes_the_user_claude_md() {
    let argv = argv_of_one_turn(false);
    assert_eq!(flag(&argv, "--setting-sources="), Some("project,local"), "{argv:?}");
    let settings = argv.iter().skip_while(|arg| *arg != "--settings").nth(1).expect("--settings");
    assert!(settings.contains("claudeMdExcludes") && settings.contains("CLAUDE.md"), "{settings}");
}
