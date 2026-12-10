//! Quiet runs of the turn loop: `requestNoUpdate`, `#quietAfterNoUpdate`, the quiet-end timer (`#armQuietEnd`,
//! `#clearQuietEnd`), `quietChannelTurn`, `channelNote`, `keepChannelTurnAnswers` and `reportRoutineFailure`.
use super::complete::{Answered, delivery_of, sender_kind};
use super::{Res, TimerKind, TurnLifecycle, TurnPorts, call_bool};
use crate::quiet_runs::teammate_request;
use serde_json::{Value, json};

const QUIET_END_MS: i64 = 30_000;
const QUIET_END_MAX_MS: i64 = 2 * 60_000;
const QUIET_REPEAT_POLL_MS: i64 = 1_000;

impl TurnLifecycle {
    /// `requestNoUpdate(agentId, threadId, turnId, channelRun)`: `quiet`, `shown`, `unanswered` or `None`.
    pub fn request_no_update(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, thread_id: &str, turn_id: &str, channel_run: bool, now: i64) -> Res<Option<&'static str>> {
        self.now = now;
        if channel_run {
            self.quiet_channel_turns.insert(turn_id.to_string());
            if self.reported_failures.has(turn_id) {
                return Ok(Some("shown"));
            }
            self.arm_quiet_end(ports, agent_id, turn_id)?;
            return Ok(Some("quiet"));
        }
        let deliveries = self.deliveries_of_turn(ports, agent_id, turn_id)?;
        let running = self.running_turns.get(turn_id).cloned();
        if self.continues_quiet_turns(running.as_ref().map(|r| r.continues.as_slice()), &deliveries) {
            self.no_update_turns.insert(turn_id.to_string());
            if self.reported_failures.has(turn_id) {
                return Ok(Some("shown"));
            }
            self.arm_quiet_end(ports, agent_id, turn_id)?;
            return Ok(Some("quiet"));
        }
        if deliveries.is_empty() && running.as_ref().is_some_and(|r| r.unprompted && !r.continues.is_empty()) {
            return Ok(Some("shown"));
        }
        let mut any = false;
        for context in &deliveries {
            let delivery = delivery_of(context);
            if sender_kind(delivery) == "routine" || self.quiet_teammate_delivery(ports, delivery)? || teammate_request(delivery) || self.continues_quiet_run(ports, delivery)? {
                any = true;
                break;
            }
        }
        if !any {
            return Ok(None);
        }
        self.no_update_turns.insert(turn_id.to_string());
        if self.reported_failures.has(turn_id) {
            return Ok(Some("shown"));
        }
        if self.quiet_routine_turn(ports, agent_id, Some(thread_id), &deliveries, true, Answered::No)? {
            self.arm_quiet_end(ports, agent_id, turn_id)?;
            return Ok(Some("quiet"));
        }
        Ok(Some(if self.quiet_routine_turn(ports, agent_id, Some(thread_id), &deliveries, true, Answered::Always)? { "unanswered" } else { "shown" }))
    }

    /// `#quietAfterNoUpdate(agentId, threadId, turnId)`.
    pub(crate) fn quiet_after_no_update(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, thread_id: &str, turn_id: &str) -> Res<bool> {
        let Some(running) = self.running_turns.get(turn_id).cloned() else { return Ok(false) };
        if self.reported_failures.has(turn_id) {
            return Ok(false);
        }
        if self.quiet_channel_turns.contains(turn_id) {
            return Ok(true);
        }
        if !self.no_update_turns.contains(turn_id) {
            return Ok(false);
        }
        let deliveries = self.deliveries_of_turn(ports, agent_id, turn_id)?;
        if self.continues_quiet_turns(Some(&running.continues), &deliveries) {
            return Ok(true);
        }
        self.quiet_routine_turn(ports, agent_id, Some(thread_id), &deliveries, true, Answered::No)
    }

    /// `#armQuietEnd(agentId, turnId)`.
    pub(crate) fn arm_quiet_end(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, turn_id: &str) -> Res<()> {
        let armed = self.quiet_end_timers.get(turn_id).cloned();
        if let Some(handle) = &armed {
            if self.quiet_repeats.contains(turn_id) {
                return Ok(());
            }
            self.quiet_repeats.insert(turn_id.to_string());
            self.clear_timer(ports, handle)?;
        }
        let repeated = armed.is_some();
        let quiet_for = if repeated { 0 } else { QUIET_END_MS };
        let called_at = self.now;
        self.quiet_wait(ports, agent_id, turn_id, called_at, quiet_for, repeated, quiet_for)
    }

    #[allow(clippy::too_many_arguments)]
    fn quiet_wait(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, turn_id: &str, called_at: i64, quiet_for: i64, repeated: bool, ms: i64) -> Res<()> {
        let kind = TimerKind::QuietEnd { agent_id: agent_id.to_string(), turn_id: turn_id.to_string(), called_at, quiet_for, repeated };
        let handle = self.set_timer(ports, ms, kind)?;
        self.quiet_end_timers.set(turn_id, handle);
        Ok(())
    }

    /// The `check` callback of `#armQuietEnd`.
    pub(crate) fn quiet_end_check(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, turn_id: &str, called_at: i64, quiet_for: i64, repeated: bool) -> Res<()> {
        self.quiet_end_timers.delete(turn_id);
        let Some(running) = self.running_turns.get(turn_id).cloned() else { return Ok(()) };
        if self.quiet_stops.contains(turn_id) {
            return Ok(());
        }
        let thread_id = running.thread_id.clone();
        if !self.quiet_after_no_update(ports, agent_id, &thread_id, turn_id)? {
            return Ok(());
        }
        let task = self.task_for_thread(ports, agent_id, &thread_id)?;
        if call_bool(ports, "hooks.turnStopped", &[json!(agent_id), task.map_or(Value::Null, |t| json!(t)), json!(turn_id)])? {
            return Ok(());
        }
        // `#stopKillsBackgroundWork`: a stop would kill the background work of a Claude thread, so wait on.
        if running.client.provider == "claude" && self.waiting_threads.get(&thread_id).is_some_and(|waiting| waiting.client.id == running.client.id) {
            return self.quiet_wait(ports, agent_id, turn_id, self.now, quiet_for, repeated, QUIET_END_MS);
        }
        let last = self.running_turns.get(turn_id).map_or(running.last_event_at, |r| r.last_event_at);
        let silent_for = self.now - called_at.max(last);
        let open_tools = self.running_turns.get(turn_id).is_some_and(|r| !r.open_tools.is_empty());
        if open_tools || call_bool(ports, "attention.hasAttentionForTurn", &[json!(thread_id), json!(turn_id)])? {
            let ms = if repeated { QUIET_REPEAT_POLL_MS } else { QUIET_END_MS };
            return self.quiet_wait(ports, agent_id, turn_id, called_at, quiet_for, repeated, ms);
        }
        let since_call = self.now - called_at;
        if silent_for < quiet_for && since_call < QUIET_END_MAX_MS {
            let ms = (quiet_for - silent_for).min(QUIET_END_MAX_MS - since_call);
            return self.quiet_wait(ports, agent_id, turn_id, called_at, quiet_for, repeated, ms);
        }
        self.quiet_stops.insert(turn_id.to_string());
        let client = running.client.clone();
        self.interrupt_quietly(ports, &client, &thread_id, turn_id)
    }

    /// `#clearQuietEnd(turnId)`.
    pub(crate) fn clear_quiet_end(&mut self, ports: &mut dyn TurnPorts, turn_id: &str) -> Res<()> {
        if let Some(handle) = self.quiet_end_timers.get(turn_id).cloned() {
            self.clear_timer(ports, &handle)?;
        }
        self.quiet_end_timers.delete(turn_id);
        self.quiet_stops.remove(turn_id);
        self.quiet_repeats.remove(turn_id);
        Ok(())
    }

    /// `quietChannelTurn(turnId)`.
    pub fn quiet_channel_turn(&self, turn_id: &str) -> bool {
        self.quiet_channel_turns.contains(turn_id) && !self.reported_failures.has(turn_id)
    }

    /// `channelNote(turnId, messageId)`: `result`, `pending`, `running` or `None`.
    pub fn channel_note(&self, turn_id: &str, message_id: &str) -> Option<&'static str> {
        if self.channel_result_notes.get(turn_id).is_some_and(|notes| notes.iter().any(|n| n == message_id)) {
            return Some("result");
        }
        let running = self.running_turns.get(turn_id)?;
        Some(if running.narration.as_deref() == Some(message_id) && !running.narration_step_known { "pending" } else { "running" })
    }

    /// `keepChannelTurnAnswers(turnId)`.
    pub fn keep_channel_turn_answers(&mut self, turn_id: &str) {
        self.quiet_channel_turns.remove(turn_id);
    }

    /// `reportRoutineFailure(agentId, turnId, reason, channelRun)`.
    pub fn report_routine_failure(&mut self, ports: &mut dyn TurnPorts, agent_id: &str, turn_id: &str, reason: &str, channel_run: bool) -> Res<bool> {
        let deliveries = self.deliveries_of_turn(ports, agent_id, turn_id)?;
        if !channel_run && !deliveries.iter().any(|d| sender_kind(delivery_of(d)) == "routine") {
            return Ok(false);
        }
        self.reported_failures.set(turn_id, reason.to_string());
        Ok(true)
    }
}
