//! `channel_compact.rs` (AGENT-ROWS-2): the provider decisions replay the REAL TypeScript functions
//! (`tests/fixtures/channel_compact.json`, recorded by `tools/record-channel-compact.ts`), the refusal texts are the
//! real source texts, and the flow runs on scripted ports in the order of `compactChannelContext`.
use async_trait::async_trait;
use codebot_agent_host::channel_compact::{self, CompactPorts, compact_channel_context, fixed_context_compaction};
use codebot_agent_host::error::AgentResult;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashSet;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/channel_compact.json")).expect("fixture")
}

#[test]
fn the_provider_decisions_match_the_typescript_functions() {
    let fixture = fixture();
    for (provider, mode) in fixture["fixed"].as_object().unwrap() {
        assert_eq!(fixed_context_compaction(provider), mode.as_str(), "fixed mode of {provider}");
    }
    for row in fixture["rows"].as_array().unwrap() {
        let (provider, last) = (row["provider"].as_str().unwrap(), row["last"].as_str());
        assert_eq!(channel_compact::may_compact_on_request(last, provider), row["mayCompactOnRequest"], "{provider} {last:?}");
    }
}

#[test]
fn the_refusal_texts_are_the_source_texts() {
    for (key, text) in fixture()["texts"].as_object().unwrap() {
        assert_eq!(codebot_agent_host::texts::text(key), text.as_str().unwrap(), "{key}");
    }
}

#[derive(Default)]
struct Scripted {
    agents: Vec<(String, String)>,
    members: Vec<String>,
    targets: Vec<(String, String)>,
    blocked: bool,
    sessions: Vec<(String, String)>,
    busy: bool,
    modes: Vec<(String, String)>,
    running: HashSet<String>,
    refuse_reserve: bool,
    steps: RefCell<Vec<String>>,
}

impl Scripted {
    fn step(&self, text: String) {
        self.steps.borrow_mut().push(text);
    }
}

#[async_trait(?Send)]
impl CompactPorts for Scripted {
    fn agents(&self) -> Vec<(String, String)> {
        self.agents.clone()
    }
    fn channel_members(&self, _: &str) -> AgentResult<Vec<String>> {
        Ok(self.members.clone())
    }
    fn compact_targets(&self, _: &str) -> AgentResult<Vec<(String, String)>> {
        Ok(self.targets.clone())
    }
    fn compaction_blocked(&self, _: &str) -> AgentResult<bool> {
        Ok(self.blocked)
    }
    fn active_session(&self, agent_id: &str, thread_id: &str) -> AgentResult<Option<String>> {
        Ok(self.sessions.iter().find(|(thread, _)| thread == thread_id).map(|(_, session)| format!("{session}@{agent_id}")))
    }
    fn session_busy(&self, _: &str, _: &str) -> AgentResult<bool> {
        Ok(self.busy)
    }
    fn last_compaction_mode(&self, agent_id: &str) -> Option<String> {
        self.modes.iter().find(|(id, _)| id == agent_id).map(|(_, mode)| mode.clone())
    }
    fn client_running(&self, agent_id: &str) -> bool {
        self.running.contains(agent_id)
    }
    fn client_current(&self, _: &str) -> bool {
        true
    }
    async fn ensure_client(&self, agent_id: &str) -> Result<(), String> {
        self.step(format!("ensure {agent_id}"));
        Ok(())
    }
    fn reserve(&self, agent_id: &str, session: &str) -> bool {
        self.step(format!("reserve {agent_id} {session}"));
        !self.refuse_reserve
    }
    async fn request(&self, agent_id: &str, session: &str) {
        self.step(format!("request {agent_id} {session}"));
    }
}

fn two_members() -> Scripted {
    Scripted {
        agents: vec![("a1".into(), "codex".into()), ("a2".into(), "claude".into())],
        members: vec!["a1".into(), "a2".into()],
        targets: vec![("a1".into(), "t1".into()), ("a2".into(), "t2".into())],
        sessions: vec![("t1".into(), "s1".into()), ("t2".into(), "s2".into())],
        ..Scripted::default()
    }
}

fn run(ports: &Scripted) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    runtime.block_on(compact_channel_context(ports, "c1")).map_err(|error| error.message)
}

fn text(key: &str) -> String {
    codebot_agent_host::texts::text(key)
}

#[test]
fn availability_needs_a_member_that_compacts_on_request() {
    let mut ports = two_members();
    assert!(channel_compact::channel_compact_available(&ports, "c1").unwrap(), "codex has no fixed mode");
    ports.members = vec!["a2".into()];
    assert!(!channel_compact::channel_compact_available(&ports, "c1").unwrap(), "claude is native");
    ports.modes = vec![("a2".into(), "request".into())];
    assert!(channel_compact::channel_compact_available(&ports, "c1").unwrap());
    ports.members.clear();
    assert!(!channel_compact::channel_compact_available(&ports, "c1").unwrap());
}

#[test]
fn a_stopped_provider_starts_and_every_session_compacts() {
    let ports = two_members();
    run(&ports).unwrap();
    assert_eq!(
        *ports.steps.borrow(),
        ["ensure a1", "reserve a1 s1@a1", "reserve a2 s2@a2", "request a1 s1@a1", "request a2 s2@a2"]
    );
}

#[test]
fn a_running_provider_is_not_started_again() {
    let mut ports = two_members();
    ports.running.insert("a1".into());
    run(&ports).unwrap();
    assert!(!ports.steps.borrow().iter().any(|step| step.starts_with("ensure")));
}

#[test]
fn the_refusals_are_the_ones_of_typescript() {
    let mut ports = two_members();
    ports.busy = true;
    assert_eq!(run(&ports).unwrap_err(), text("error.backend.channelWaitBeforeCompact"));
    let mut ports = two_members();
    ports.blocked = true;
    assert_eq!(run(&ports).unwrap_err(), text("error.backend.channelWaitBeforeCompact"));
    let mut ports = two_members();
    ports.sessions.clear();
    assert_eq!(run(&ports).unwrap_err(), text("error.backend.channelCompactNoSession"));
    let mut ports = two_members();
    ports.agents = vec![("a1".into(), "claude".into()), ("a2".into(), "claude".into())];
    ports.refuse_reserve = true; // the runner reserves nothing for a native provider
    assert_eq!(run(&ports).unwrap_err(), text("error.backend.channelCompactNotSupported"));
    let mut ports = two_members();
    ports.refuse_reserve = true;
    assert_eq!(run(&ports).unwrap_err(), text("error.backend.channelCompactProviderUnavailable"));
    ports.running = ["a1".to_string(), "a2".to_string()].into();
    assert_eq!(run(&ports).unwrap_err(), text("error.backend.channelCompactUnavailable"));
}
