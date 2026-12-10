mod support;

use std::path::PathBuf;
use std::time::Duration;

use codebot_providers::acp_facade::{FacadeOptions, RunCommand};
use codebot_providers::acp_flavor::custom_agent_flavor;
use serde_json::{Value, json};
use support::{Hold, Run, Setup, finish, scenario};

const GRACE: Duration = Duration::from_millis(600);
const FAKE_ACP: &str = env!("CARGO_BIN_EXE_fake-acp");

fn options() -> FacadeOptions {
    FacadeOptions {
        label: "fake".into(),
        discovery_cwd: "/w/disc".into(),
        allow_no_models: true,
        sign_in_message: "sign in".into(),
        stop_grace: GRACE,
        ..FacadeOptions::default()
    }
}

fn setup(name: &'static str) -> Setup {
    Setup::new(name, custom_agent_flavor("fake"), options())
}

fn item_started(id: &'static str) -> impl Fn(&Value) -> bool {
    move |event| event["method"] == "item/started" && event["params"]["item"]["id"] == id
}

async fn stop_slow(run: &mut Run) -> (String, Value) {
    let thread = run.start().await;
    let slow = run.prompt(&thread, "slow").await;
    run.wait(item_started("t1")).await;
    let turn = slow["result"]["turn"]["id"].clone();
    run.call("turn/interrupt", json!({"threadId": thread, "turnId": turn})).await;
    (thread, turn)
}

#[tokio::test]
async fn a_stopped_turn_the_agent_never_ends_is_abandoned_after_the_grace_and_the_session_is_resumed() {
    let (mut run, gate) = scenario(setup("stop-grace-abandon"));
    let (thread, turn) = stop_slow(&mut run).await;
    run.prompt(&thread, "next").await;
    run.call("turn/interrupt", json!({"threadId": thread, "turnId": turn})).await;
    run.turns_completed(1).await;
    run.call("turn/interrupt", json!({"threadId": thread, "turnId": turn})).await;
    run.prompt(&thread, "next").await;
    run.turns_completed(2).await;
    finish("stop-grace-abandon", run, gate, &[]).await;
}

#[tokio::test]
async fn the_grace_timer_of_an_answered_stop_leaves_the_next_turn_alone() {
    let mut setup = setup("stop-grace-answered");
    setup.holds.push(Hold::answer_to_prompt("next", GRACE + Duration::from_millis(500)));
    let (mut run, gate) = scenario(setup);
    let (thread, _) = stop_slow(&mut run).await;
    run.turns_completed(1).await;
    run.prompt(&thread, "next").await;
    run.turns_completed(2).await;
    finish("stop-grace-answered", run, gate, &[]).await;
}

#[tokio::test]
async fn an_agent_that_only_loads_gets_the_abandoned_session_closed_and_loaded() {
    let (mut run, gate) = scenario(setup("stop-grace-load"));
    let (thread, _) = stop_slow(&mut run).await;
    run.turns_completed(1).await;
    run.prompt(&thread, "next").await;
    run.turns_completed(2).await;
    finish("stop-grace-load", run, gate, &[]).await;
}

async fn stop_then_next(name: &'static str) {
    let (mut run, gate) = scenario(setup(name));
    let (thread, _) = stop_slow(&mut run).await;
    run.turns_completed(1).await;
    let next = run.prompt(&thread, "next").await;
    if next["ok"] == true {
        run.turns_completed(2).await;
    }
    finish(name, run, gate, &[]).await;
}

#[tokio::test]
async fn a_session_still_active_after_the_abandon_is_cancelled_closed_and_resumed_again() {
    stop_then_next("stop-grace-still-active").await;
}

#[tokio::test]
async fn a_session_still_running_the_stopped_prompt_refuses_the_next_turn_as_busy() {
    stop_then_next("stop-grace-still-busy").await;
}

#[tokio::test]
async fn a_session_still_active_with_no_open_prompt_is_kept() {
    stop_then_next("stop-grace-still-kept").await;
}

#[tokio::test]
async fn a_permission_request_after_the_abandon_is_cancelled() {
    let mut setup = setup("stop-grace-asks-after");
    setup.holds.push(Hold::request("session/request_permission", GRACE + Duration::from_millis(500)));
    let (mut run, gate) = scenario(setup);
    stop_slow(&mut run).await;
    run.turns_completed(1).await;
    finish("stop-grace-asks-after", run, gate, &[]).await;
}

#[tokio::test]
async fn five_identical_tool_failures_abandon_the_turn_and_the_next_turn_resumes() {
    let (mut run, gate) = scenario(setup("tool-loop-abandon"));
    let thread = run.start().await;
    run.prompt(&thread, "loop").await;
    run.turns_completed(1).await;
    run.prompt(&thread, "next").await;
    run.turns_completed(2).await;
    finish("tool-loop-abandon", run, gate, &[]).await;
}

async fn one_turn(setup: Setup) {
    let name = setup.name;
    let (mut run, gate) = scenario(setup);
    let thread = run.start().await;
    run.prompt(&thread, "hi").await;
    run.turns_completed(1).await;
    finish(name, run, gate, &[]).await;
}

#[tokio::test]
async fn a_prompt_cancelled_before_it_started_is_sent_again() {
    one_turn(setup("cancelled-unstarted")).await;
}

#[tokio::test]
async fn a_prompt_cancelled_twice_before_it_started_fails_the_turn() {
    one_turn(setup("cancelled-unstarted-twice")).await;
}

#[tokio::test]
async fn a_stalled_turn_is_abandoned_and_the_next_turn_resumes() {
    let mut setup = setup("stall-abandon");
    setup.options.turn_stall = Some(Duration::from_millis(1500));
    let (mut run, gate) = scenario(setup);
    let thread = run.start().await;
    run.prompt(&thread, "slow").await;
    run.turns_completed(1).await;
    run.prompt(&thread, "next").await;
    run.turns_completed(2).await;
    finish("stall-abandon", run, gate, &[]).await;
}

fn hermes(name: &'static str, exit: &str) -> (Setup, tempfile_path::TempLog) {
    let log = tempfile_path::TempLog::new(name);
    let mut options = options();
    options.lost_turns_command = Some(RunCommand {
        executable: FAKE_ACP.into(),
        args: ["sessions", "discard", "{sessionId}", "--yes"].iter().map(|s| (*s).to_string()).collect(),
        windows_verbatim: false,
    });
    let mut setup = Setup::new(name, custom_agent_flavor("hermes"), options);
    setup.run_log = Some(log.path.clone());
    setup.env = vec![("FAKE_RUN_LOG".into(), log.path.display().to_string()), ("FAKE_RUN_EXIT".into(), exit.into())];
    (setup, log)
}

mod tempfile_path {
    use super::PathBuf;

    pub struct TempLog {
        pub path: PathBuf,
    }

    impl TempLog {
        pub fn new(name: &str) -> TempLog {
            let path = std::env::temp_dir().join(format!("codebot-run-{name}-{}.jsonl", uuid::Uuid::new_v4()));
            TempLog { path }
        }
    }

    impl Drop for TempLog {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[tokio::test]
async fn a_turn_lost_across_a_provider_restart_is_discarded_and_sent_again() {
    let (setup, _log) = hermes("lost-turn-resent", "0");
    one_turn(setup).await;
}

#[tokio::test]
async fn a_lost_turn_that_reached_the_agent_is_discarded_and_fails() {
    let (setup, _log) = hermes("lost-turn-submitted", "0");
    one_turn(setup).await;
}

#[tokio::test]
async fn a_lost_turn_whose_discard_fails_is_not_sent_again() {
    let (setup, _log) = hermes("lost-turn-discard-fails", "3");
    one_turn(setup).await;
}

#[tokio::test]
async fn a_turn_lost_again_after_the_resend_fails() {
    let (setup, _log) = hermes("lost-turn-twice", "0");
    one_turn(setup).await;
}

#[tokio::test]
async fn a_session_the_agent_closes_only_when_forced_is_closed_before_it_is_loaded() {
    let (mut run, gate) = scenario(setup("resume-forced-close"));
    run.call("initialize", serde_json::from_str(support::INIT).unwrap()).await;
    let resumed = run.call("thread/resume", json!({"threadId": "old-1", "cwd": "/w", "runtimeWorkspaceRoots": ["/w"]})).await;
    let thread = resumed["result"]["thread"]["id"].as_str().unwrap().to_string();
    run.prompt(&thread, "next").await;
    run.turns_completed(1).await;
    finish("resume-forced-close", run, gate, &[]).await;
}

#[tokio::test]
async fn two_resumes_of_one_session_at_once_open_it_once() {
    let (mut run, gate) = scenario(setup("resume-twice-at-once"));
    run.call("initialize", serde_json::from_str(support::INIT).unwrap()).await;
    let open = json!({"threadId": "old-1", "cwd": "/w", "runtimeWorkspaceRoots": ["/w"]});
    let (first, second) = tokio::join!(run.facade.request("thread/resume", &open), run.facade.request("thread/resume", &open));
    for answer in [first, second] {
        run.results.push(json!({"method": "thread/resume", "ok": true, "result": answer.unwrap()}));
    }
    finish("resume-twice-at-once", run, gate, &[]).await;
}

#[test]
fn the_discard_command_gets_the_session_id_quoted_for_its_launcher() {
    let args = |list: &[&str]| list.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    let direct = RunCommand { executable: "/opt/hermes".into(), args: args(&["sessions", "discard", "{sessionId}", "--yes"]), windows_verbatim: false };
    assert_eq!(direct.for_session("s 1").args, args(&["sessions", "discard", "s 1", "--yes"]));
    let launcher = RunCommand {
        executable: "cmd.exe".into(),
        args: args(&["/d", "/s", "/c", "\"\"C:\\h\\hermes.cmd\" sessions discard \"{sessionId}\" --yes\""]),
        windows_verbatim: true,
    };
    assert_eq!(launcher.for_session("s-2").args[3], "\"\"C:\\h\\hermes.cmd\" sessions discard s-2 --yes\"");
    assert_eq!(launcher.for_session("a %b%").args[3], "\"\"C:\\h\\hermes.cmd\" sessions discard \"a %%cd:~,%b%%cd:~,%\" --yes\"");
}
