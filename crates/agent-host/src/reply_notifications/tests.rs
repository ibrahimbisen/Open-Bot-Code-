use super::*;
use async_trait::async_trait;
use codebot_app_services::{AgentService, RemoteServers, ServiceError};
use serde_json::json;
use std::sync::Mutex;

/// `plainPreview` of the TypeScript on the same texts (recorded with `bun`, `packages/team-client`).
#[test]
fn the_plain_preview_is_the_one_of_the_typescript() {
    let cases: [(String, Option<&str>); 9] = [
        ("Done. I fixed the bug in `src/app.ts` and ran the tests. Everything passes.".into(), Some("Done. I fixed the bug in src/app.ts and ran the tests. Everything passes.")),
        ("# Report\n\nThe build is green. See e.g. the log. Then deploy.\n\n- first item\n- second item\n\nMore text here that goes on and on and on and on and on and on and on and on and on.".into(), Some("The build is green. See e.g. the log. Then deploy. first item second item")),
        ("I ran `functions.read_file` and mcp__fs__list_dir_entries for you. The key is [redacted-token] ok.".into(), Some("I ran read file and list dir entries for you. The key is ••• ok.")),
        ("```\nnpm test\n```".into(), Some("npm test")),
        ("Fait. 日本語のテスト。次の文です。".into(), Some("Fait. 日本語のテスト。次の文です。")),
        ("Title\n=====\n\nBody **bold** and _it_ [link](http://a.b) text.".into(), Some("Body bold and it link text.")),
        ("   ".into(), None),
        ("Dr. Smith said hello. Then left.".into(), Some("Dr. Smith said hello. Then left.")),
        ("x".repeat(300), None),
    ];
    for (input, expected) in &cases[..8] {
        assert_eq!(plain_preview(input).as_deref(), *expected, "{input:?}");
    }
    let long = plain_preview(&cases[8].0).unwrap();
    assert_eq!(long, format!("{}…", "x".repeat(199)));
}

fn turn(status: &str) -> Value {
    json!({ "type": "turn-completed", "agentId": "a1", "threadId": "t1", "turnId": "u1", "status": status })
}

#[test]
fn only_a_finished_or_failed_turn_that_goes_no_further_is_considered() {
    assert!(consider(&turn("completed")).is_some());
    assert!(consider(&turn("failed")).is_some());
    assert!(consider(&turn("interrupted")).is_none());
    let with = |key: &str, value: Value| {
        let mut event = turn("completed");
        event[key] = value;
        event
    };
    assert!(consider(&with("quiet", json!(true))).is_none());
    assert!(consider(&with("continues", json!(true))).is_none());
    // A teammate's completed turn (`origin: "agent"`); a failed one still notifies.
    assert!(consider(&with("origin", json!("agent"))).is_none());
    assert!(consider(&with("origin", json!("user"))).is_some());
    let mut failed = turn("failed");
    failed["origin"] = json!("agent");
    assert!(consider(&failed).is_some());
    assert!(consider(&json!({ "type": "prompt", "agentId": "a1" })).is_none());
}

#[test]
fn a_routine_turn_comes_wrapped_and_a_plain_wrapper_is_ignored() {
    let wrapped = |routine: bool| json!({ "type": "thread-turn-completed", "taskId": "k", "routine": routine, "turn": turn("completed") });
    let routine = wrapped(true);
    let (event, from_routine) = consider(&routine).unwrap();
    assert_eq!(event["turnId"], "u1");
    assert!(from_routine);
    assert!(consider(&wrapped(false)).is_none());
}

#[test]
fn the_level_follows_the_server_the_agent_and_the_hidden_list() {
    let server = |level: &str, muted: bool| json!({ "id": "local", "notificationLevel": level, "notificationsMuted": muted });
    let none = Levels::new();
    let nobody = HashSet::new();
    assert_eq!(reply_level(&server("all", false), true, "a1", &none, &nobody), Some("all"));
    assert_eq!(reply_level(&server("all", false), false, "a1", &none, &nobody), None, "desktop notifications off");
    assert_eq!(reply_level(&server("all", true), true, "a1", &none, &nobody), None, "muted");
    assert_eq!(reply_level(&server("nothing", false), true, "a1", &none, &nobody), None);
    assert_eq!(reply_level(&server("needs-me", false), true, "a1", &none, &nobody), None, "a reply needs nobody");
    // The agent's own level wins either way.
    let own = |level: &str| Levels::from([("a1".to_owned(), level.to_owned())]);
    assert_eq!(reply_level(&server("needs-me", false), true, "a1", &own("all"), &nobody), Some("all"));
    assert_eq!(reply_level(&server("all", false), true, "a1", &own("needs-me"), &nobody), None);
    // A hidden agent under `all` counts `needs-me`, unless it has a level of its own.
    let hidden = HashSet::from(["a1".to_owned()]);
    assert_eq!(reply_level(&server("all", false), true, "a1", &none, &hidden), None);
    assert_eq!(reply_level(&server("all", false), true, "a1", &own("all"), &hidden), Some("all"));
}

#[test]
fn the_click_payload_is_the_opened_event() {
    let reply = Reply { title: "A".into(), body: "b".into(), agent_id: "a1".into(), thread_id: Some("t1".into()) };
    assert_eq!(reply.opened_payload(), json!({ "serverId": "local", "agentId": "a1", "threadId": "t1" }));
}

#[test]
fn the_catalog_texts_and_limits_are_the_typescript_ones() {
    let catalog = include_str!("../../../../packages/i18n/src/messages/en/notification.ts");
    assert!(catalog.contains(&format!("\"notification.finished\": \"{}\"", text::FINISHED)));
    assert!(catalog.contains(&format!("\"notification.failed\": \"{}\"", text::FAILED)));
    let source = include_str!("../../../../packages/team-client/src/agent-notifications.ts");
    assert!(source.contains(&format!("const PREVIEW_LIMIT = {PREVIEW_LIMIT};")));
    assert!(source.contains(&format!("const SUMMARY_LIMIT = {SUMMARY_LIMIT};")));
    assert!(source.contains("const REPLY_READ_LIMIT = 2_000;"));
    let forwarders = include_str!("../../../../src/main/renderer-forwarders.ts");
    assert!(forwarders.contains(&format!("const ANSWER_LOOKUP_LIMIT = {ANSWER_LOOKUP_LIMIT};")));
}

// ---- the whole pipeline, with fake services (no notification is shown) ----

#[derive(Clone)]
struct World {
    level: &'static str,
    muted: bool,
    notifications: bool,
    answer: &'static str,
}

struct Agents(World);
struct Servers(World);

#[async_trait]
impl AgentService for Agents {
    async fn list_agents(&self) -> Result<Vec<Value>, ServiceError> {
        Ok(vec![json!({ "id": "a1", "name": "Ada", "threadId": "t0", "notifications": self.0.notifications })])
    }
    async fn list_hidden_agents(&self) -> Result<Value, ServiceError> {
        Ok(json!({ "agents": [] }))
    }
}

#[async_trait]
impl RemoteServers for Servers {
    async fn list(&self) -> Vec<Value> {
        vec![json!({ "id": "local", "notificationLevel": self.0.level, "notificationsMuted": self.0.muted })]
    }
    async fn notification_levels(&self, _server_id: &str) -> Result<Value, ServiceError> {
        Ok(json!({ "server": null, "agents": [] }))
    }
    async fn read_agent_conversation_page(&self, _agent_id: &str, anchor: Value, limit: u32, server_id: &str) -> Result<Value, ServiceError> {
        assert_eq!((anchor, limit, server_id), (json!({ "type": "latest" }), 20, "local"));
        Ok(json!({ "messages": [
            { "turnId": "u1", "author": "assistant", "itemType": "commentary", "text": "thinking" },
            { "turnId": "u1", "author": "assistant", "text": self.0.answer },
            { "turnId": "u0", "author": "assistant", "text": "old" },
        ] }))
    }
}

fn services(world: &World) -> AppServices {
    let services = AppServices::not_ready();
    services.install_agents(Arc::new(Agents(world.clone())));
    services.install_servers(Arc::new(Servers(world.clone())));
    services
}

fn ports(desktop: bool, preview: bool, focused: bool) -> Ports {
    Ports {
        preference: Arc::new(move || Box::pin(async move { Preference { desktop_notifications: desktop, message_preview: preview } })),
        app_focused: Arc::new(move || focused),
        show: Arc::new(|_| unreachable!("the tests call `notify`, which shows nothing")),
    }
}

const WORLD: World = World { level: "all", muted: false, notifications: true, answer: "All done. The report is ready." };

async fn run(world: &World, event: &Value, ports: &Ports) -> Option<Reply> {
    notify(&services(world), event, ports).await
}

#[tokio::test]
async fn a_reply_notifies_with_the_agent_name_and_the_preview_of_the_answer() {
    let reply = run(&WORLD, &turn("completed"), &ports(true, true, false)).await.unwrap();
    assert_eq!(
        reply,
        Reply { title: "Ada".into(), body: "All done. The report is ready.".into(), agent_id: "a1".into(), thread_id: Some("t1".into()) }
    );
    // The click goes to the turn's thread, not the agent's own thread.
    assert_eq!(reply.opened_payload()["threadId"], "t1");
}

#[tokio::test]
async fn without_a_preview_or_an_answer_the_catalog_text_says_it() {
    let no_preview = run(&WORLD, &turn("completed"), &ports(true, false, false)).await.unwrap();
    assert_eq!(no_preview.body, text::FINISHED);
    let failed = run(&WORLD, &turn("failed"), &ports(true, true, false)).await.unwrap();
    assert_eq!(failed.body, text::FAILED);
    let silent = World { answer: "[[no-update]]", ..WORLD };
    assert_eq!(run(&silent, &turn("completed"), &ports(true, true, false)).await.unwrap().body, text::FINISHED);
}

#[tokio::test]
async fn the_answer_is_redacted_before_it_is_shown() {
    let secret = World { answer: "The token is sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789 ok", ..WORLD };
    let reply = run(&secret, &turn("completed"), &ports(true, true, false)).await.unwrap();
    assert!(!reply.body.contains("abcdefghijklmnop"), "{}", reply.body);
}

#[tokio::test]
async fn nothing_is_shown_while_the_app_is_focused_or_the_settings_say_no() {
    let event = turn("completed");
    assert_eq!(run(&WORLD, &event, &ports(true, true, true)).await, None, "the app has the focus");
    assert_eq!(run(&WORLD, &event, &ports(false, true, false)).await, None, "desktop notifications off");
    assert_eq!(run(&World { muted: true, ..WORLD }, &event, &ports(true, true, false)).await, None);
    assert_eq!(run(&World { level: "needs-me", ..WORLD }, &event, &ports(true, true, false)).await, None);
    assert_eq!(run(&World { notifications: false, ..WORLD }, &event, &ports(true, true, false)).await, None);
}

#[tokio::test]
async fn the_observer_shows_what_notify_returns() {
    // `install` needs a host; the closure of the shell receives the reply through `Ports::show`.
    let shown: Arc<Mutex<Vec<Reply>>> = Arc::default();
    let sink = Arc::clone(&shown);
    let mut ports = ports(true, true, false);
    ports.show = Arc::new(move |reply| sink.lock().unwrap().push(reply));
    let reply = run(&WORLD, &turn("completed"), &ports).await.unwrap();
    (ports.show)(reply.clone());
    assert_eq!(shown.lock().unwrap().as_slice(), [reply]);
}
