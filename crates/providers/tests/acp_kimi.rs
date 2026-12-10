mod support;

use std::time::Duration;

use codebot_providers::acp_facade::FacadeOptions;
use codebot_providers::acp_flavor::custom_agent_flavor;
use serde_json::{Value, json};
use support::{Gate, Run, Setup};

const TS_REPLAY_FAILURE: &str = "ACP background replay failed: ProviderClientOperationError";
const REPLAY_FAILURE: &str = "ACP background replay failed: RequestError: Internal error: disk busy";

fn unprompted_started(event: &Value) -> bool {
    event["event"] == "notification" && event["method"] == "turn/started" && event["params"]["unprompted"] == true
}

fn options() -> FacadeOptions {
    FacadeOptions {
        label: "fake".into(),
        discovery_cwd: "/w/disc".into(),
        allow_no_models: true,
        sign_in_message: "sign in".into(),
        background_poll: Duration::from_millis(50),
        background_quiet: Duration::from_secs(3),
        ..FacadeOptions::default()
    }
}

fn scenario(name: &'static str, updated_at: &'static [&'static str], allowed: usize) -> (Run, Gate) {
    let mut setup = Setup::new(name, custom_agent_flavor("kimi"), options());
    setup.updated_at = updated_at;
    setup.allowed = allowed;
    support::scenario(setup)
}

async fn finish(name: &str, run: Run, gate: Gate) {
    support::finish(name, run, gate, &[(TS_REPLAY_FAILURE, REPLAY_FAILURE)]).await;
}

#[tokio::test]
async fn a_background_task_that_ends_later_shows_as_an_unprompted_turn() {
    let (mut run, gate) = scenario("background-task", &["u1", "u2", "u3"], usize::MAX);
    let thread = run.start().await;
    run.prompt(&thread, "start task").await;
    run.turns_completed(1).await;
    run.wait(unprompted_started).await;
    run.prompt(&thread, "while it works").await;
    run.turns_completed(2).await;
    finish("background-task", run, gate).await;
}

#[tokio::test]
async fn an_interrupted_unprompted_turn_ends_and_late_output_is_skipped() {
    let (mut run, mut gate) = scenario("background-interrupt", &["u1", "u2", "u3"], 2);
    let thread = run.start().await;
    run.prompt(&thread, "start task").await;
    run.turns_completed(1).await;
    let begun = run.wait(unprompted_started).await;
    run.wait(|event| event["method"] == "item/started" && event["params"]["item"]["id"] == "4:long").await;
    let turn = begun["params"]["turn"]["id"].clone();
    run.call("turn/interrupt", json!({"threadId": thread, "turnId": turn})).await;
    run.turns_completed(2).await;
    gate.allow(3);
    gate.until(|served| served.loads >= 3 && served.lists_since_load >= 1).await;
    run.call("turn/interrupt", json!({"threadId": thread, "turnId": turn})).await;
    run.call("turn/interrupt", json!({"threadId": thread})).await;
    run.call("turn/interrupt", json!({"threadId": "missing", "turnId": "t"})).await;
    finish("background-interrupt", run, gate).await;
}

#[tokio::test]
async fn a_failed_background_replay_is_reported_and_tried_again() {
    let (mut run, gate) = scenario("background-replay-error", &["u1", "u2"], usize::MAX);
    let thread = run.start().await;
    run.prompt(&thread, "start server").await;
    run.turns_completed(2).await;
    finish("background-replay-error", run, gate).await;
}

async fn stale(name: &'static str) {
    let (mut run, gate) = scenario(name, &["u1"], usize::MAX);
    let thread = run.start().await;
    run.prompt(&thread, "hi").await;
    run.turns_completed(1).await;
    finish(name, run, gate).await;
}

#[tokio::test]
async fn a_stale_session_is_closed_resumed_and_prompted_again() {
    stale("stale-session-reopened").await;
}

#[tokio::test]
async fn a_session_that_stays_stale_fails_the_turn_with_the_stale_text() {
    stale("stale-session-again").await;
}

#[tokio::test]
async fn a_stale_session_that_cannot_be_resumed_fails_the_turn() {
    stale("stale-session-resume-fails").await;
}

#[tokio::test]
async fn without_session_resume_the_stale_error_ends_the_turn() {
    stale("stale-session-no-resume").await;
}

#[tokio::test]
async fn an_opencode_background_shell_shows_as_an_unprompted_turn() {
    let name = "opencode-background-shell";
    let mut setup = Setup::new(name, codebot_providers::acp_flavor::Flavor::OpenCode, options());
    setup.updated_at = &["u1", "u2"];
    setup.allowed = usize::MAX;
    let (mut run, gate) = support::scenario(setup);
    let thread = run.start().await;
    run.prompt(&thread, "start server").await;
    run.turns_completed(2).await;
    finish(name, run, gate).await;
}
