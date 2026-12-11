//! The answer to the routine scheduler's events inside the app (owner WF-B; wired by CORE3-INT into `lifecycle` as
//! the "routine scheduler" step, behind `ROUTINE_SCHEDULER_CONSUMER`).
//!
//! In Electron the scheduler and the mailbox are one object (`RoutineScheduler.enqueueRun` in
//! src/backend/agent/routine-scheduler.ts). In this app the timer is `routine_scheduler::RoutineScheduler` and sends
//! its effects as events; this module answers them:
//! - `workflows:scheduler.enqueue` `{ run }`: `AgentService::enqueue_routine_run(run)` (the agent host puts the run in
//!   the agent's mailbox), then the scheduler gets the answer (`answer_enqueue(runId, error)`).
//! - `workflows:scheduler.changed` `{ agentId }`: the agent event `{ type: "routines-changed", agentId }`
//!   (`stateChanged`).
//! - `workflows:scheduler.error` `{ code, error, agentId? }`: logged (`logger.warn` of the TS timer).
//!
//! Not-ready rule: with the not-ready agent service every enqueue would fail and mark runs failed, so the lifecycle
//! step stays off until the agent host installs `enqueue_routine_run` (REV-BD / RT-WIRE3 confirm).
//!
//! Needs (CORE3, not in this module): `codebot_bridge::server::EventSink::channel(capacity)` (an event sink whose
//! events this module reads) and a public `RoutineScheduler::answer_enqueue(run_id, error) -> bool` (today the
//! `workflows:scheduler.enqueued` method does it through the private `with_running`).
use crate::channels::Context;
use codebot_app_services::AppServices;
use codebot_bridge::protocol::Outgoing;
use codebot_bridge::server::EventSink;
use serde_json::{Value, json};
use std::sync::Arc;

/// How many scheduler events may wait for this module.
const EVENTS: usize = 64;

/// Starts the routine scheduler with this module as the receiver of its events. `Ok(false)`: it already runs.
pub fn start(context: &Context) -> Result<bool, String> {
    let (sink, mut events) = EventSink::channel(EVENTS);
    let routines = Arc::clone(&context.core.routines);
    let state_services = context.services.clone();
    let state: crate::routine_scheduler::StateSource = Arc::new(move || {
        let services = state_services.clone();
        Box::pin(async move { services.agents().routine_scheduler_state().await.ok() })
    });
    let started = routines.start_with_state(sink, Some(state))?;
    if !started {
        return Ok(false);
    }
    context.services.agents().set_routine_timer(Arc::new(TimerControl(Arc::clone(&routines))));
    let services = context.services.clone();
    tokio::spawn(async move {
        while let Some(message) = events.recv().await {
            let Outgoing::Event { event, payload } = message else { continue };
            answer(&services, &routines, &event, payload);
        }
    });
    Ok(true)
}

/// What the agent service asks of the timer (`armRoutines`, `holdRoutines`, `releaseRoutines`).
struct TimerControl(Arc<crate::routine_scheduler::RoutineScheduler>);

impl codebot_app_services::RoutineTimerControl for TimerControl {
    fn arm(&self) {
        self.0.arm();
    }
    fn hold(&self) {
        self.0.hold();
    }
    fn release(&self) {
        self.0.release();
    }
}

/// Answers one scheduler event.
fn answer(
    services: &AppServices,
    routines: &Arc<crate::routine_scheduler::RoutineScheduler>,
    event: &str,
    payload: Value,
) {
    match event {
        "workflows:scheduler.enqueue" => {
            let run = payload["run"].clone();
            let channel = payload["ownerKind"] == "channel";
            let run_id = run["id"].as_str().unwrap_or_default().to_owned();
            let services = services.clone();
            let routines = Arc::clone(routines);
            // Each enqueue on its own task: the scheduler waits for the answer (30 s) while the next events come.
            tokio::spawn(async move {
                let agents = services.agents();
                let delivered = if channel { agents.enqueue_channel_routine_run(run).await } else { agents.enqueue_routine_run(run).await };
                let error = delivered.err().map(|failure| failure.message);
                if !routines.answer_enqueue(&run_id, error) {
                    tracing::warn!(run_id, "A routine run was enqueued after the scheduler stopped waiting.");
                }
            });
        }
        "workflows:scheduler.changed" if payload["ownerKind"] == "channel" => {
            let channel_id = payload["channelId"].clone();
            services.agents().emit_event(json!({ "type": "channel-routines-changed", "channelId": channel_id }), None);
        }
        "workflows:scheduler.changed" => {
            let agent_id = payload["agentId"].clone();
            services.agents().emit_event(json!({ "type": "routines-changed", "agentId": agent_id }), None);
        }
        "workflows:scheduler.error" => {
            let code = payload["code"].as_str().unwrap_or_default();
            let error = payload["error"].as_str().unwrap_or_default();
            tracing::warn!(code, error, owner_id = ?payload["agentId"].as_str().or(payload["channelId"].as_str()), "The routine scheduler failed.");
        }
        _ => {}
    }
}
