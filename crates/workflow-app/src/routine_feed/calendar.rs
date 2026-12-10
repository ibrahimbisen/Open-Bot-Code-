//! The routine calendar of the feed: `buildRoutineCalendar` (packages/team-client/src/routine-calendar.ts) and
//! `localRoutineFeedDocument` (src/main/local-routine-calendar.ts).
use super::ics::{FeedText, routine_feed_ics};
use crate::fail::{Failure, Outcome};
use crate::js;
use crate::text::{text, text_with};
use codebot_workflows::schedule::{MINIMUM_INTERVAL_MINUTES, Schedule, next_valid_occurrence, parse_js_date, validate_stored_schedule};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// `FEED_DAYS`.
pub const FEED_DAYS: i64 = 30;
/// `INPUT_LIMITS.routineRunsPage`.
const ROUTINE_RUNS_PAGE: usize = 100;
const DAY_MS: i64 = 86_400_000;

/// `RoutineCalendarOwner`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    Agent(String),
    Channel(String),
}

impl Owner {
    fn to_json(&self) -> Value {
        match self {
            Owner::Agent(agent_id) => json!({ "kind": "agent", "agentId": agent_id }),
            Owner::Channel(channel_id) => json!({ "kind": "channel", "channelId": channel_id }),
        }
    }
}

/// `RoutineCalendarSource`.
pub trait CalendarSource {
    fn owners(&self) -> Outcome<Vec<Owner>>;
    /// `RoutineFields[]` of an owner.
    fn routines(&self, owner: &Owner) -> Outcome<Vec<Value>>;
    /// `RoutineRunFields[]`, newest first, at most `limit`.
    fn runs(&self, owner: &Owner, routine_id: &str, limit: usize) -> Outcome<Vec<Value>>;
}

/// `buildRoutineCalendar(range, now, source)`: `RoutineCalendar` (`{ routines, runs }`).
pub fn build_routine_calendar(from: i64, to: i64, now: i64, source: &dyn CalendarSource) -> Outcome<Value> {
    let mut routines = Vec::new();
    for owner in source.owners()? {
        for routine in source.routines(&owner)? {
            routines.push((owner.clone(), routine));
        }
    }
    let mut runs = Vec::new();
    for (owner, routine) in &routines {
        let id = routine["id"].as_str().unwrap_or_default();
        let history = if from < now { source.runs(owner, id, ROUTINE_RUNS_PAGE)? } else { Vec::new() };
        runs.extend(routine_runs(routine, &history, from, to, now));
    }
    Ok(json!({
        "routines": routines
            .iter()
            .map(|(owner, routine)| {
                let mut entry = serde_json::Map::new();
                entry.insert("id".to_owned(), routine["id"].clone());
                entry.insert("name".to_owned(), routine["name"].clone());
                entry.insert("owner".to_owned(), owner.to_json());
                entry.insert("active".to_owned(), routine["active"].clone());
                entry.insert("timezone".to_owned(), routine["timezone"].clone());
                entry.insert("schedule".to_owned(), routine["trigger"]["schedule"].clone());
                Value::Object(entry)
            })
            .collect::<Vec<_>>(),
        "runs": runs,
    }))
}

/// `routineRuns(routine, history, range, now)`: the runs in the range, then the scheduled runs not yet made.
fn routine_runs(routine: &Value, history: &[Value], from: i64, to: i64, now: i64) -> Vec<Value> {
    let routine_id = routine["id"].as_str().unwrap_or_default();
    let mut runs = Vec::new();
    let mut made = HashSet::new();
    for run in history {
        let Some(at) = run["scheduledFor"].as_str().and_then(parse_js_date) else { continue };
        if !(at >= from && at < to) {
            continue;
        }
        made.insert(at);
        runs.push(json!({ "id": run["id"], "routineId": routine_id, "at": js::iso(at), "status": run["status"] }));
    }
    let schedule_value = &routine["trigger"]["schedule"];
    let timezone = routine["timezone"].as_str().unwrap_or_default();
    if validate_stored_schedule(schedule_value, timezone).is_err() {
        return runs;
    }
    let Some(schedule) = Schedule::from_value(schedule_value) else { return runs };
    let step = MINIMUM_INTERVAL_MINUTES * 60_000;
    let max_runs = (to - from + step - 1).div_euclid(step) + 1;
    let mut cursor = (from - 1).max(now);
    for _ in 0..max_runs {
        let Ok(next) = next_valid_occurrence(&schedule, timezone, cursor) else { break };
        if next >= to {
            break;
        }
        if !made.contains(&next) {
            let at = js::iso(next);
            runs.push(json!({
                "id": format!("{routine_id}@{at}"),
                "routineId": routine_id,
                "at": at,
                "status": "scheduled",
            }));
        }
        cursor = next;
    }
    runs
}

/// The reads of the feed document: the agent service and the channel store of the app.
pub trait FeedSource {
    /// `service.listAgents()`.
    fn agents(&self) -> Outcome<Vec<Value>>;
    /// `channels.store.ids()`, without `channels.store.archivedIds()`.
    fn open_channel_ids(&self) -> Outcome<Vec<String>>;
    /// `channelName(service, channelId)`: the trimmed title, else the name.
    fn channel_name(&self, channel_id: &str) -> Outcome<String>;
    /// `service.listRoutines(agentId)`.
    fn agent_routines(&self, agent_id: &str) -> Outcome<Vec<Value>>;
    /// `service.listChannelRoutines(channelId)`.
    fn channel_routines(&self, channel_id: &str) -> Outcome<Vec<Value>>;
}

/// The failures of a feed document (`RoutineFeedAgentNotFound | RoutineFeedFailed`).
#[derive(Debug, Clone, PartialEq)]
pub enum DocumentFailure {
    AgentNotFound,
    Failed(Failure),
}

impl From<Failure> for DocumentFailure {
    fn from(failure: Failure) -> Self {
        DocumentFailure::Failed(failure)
    }
}

struct Active<'a> {
    source: &'a dyn FeedSource,
    agent_id: Option<&'a str>,
    agent_ids: Vec<String>,
}

impl CalendarSource for Active<'_> {
    fn owners(&self) -> Outcome<Vec<Owner>> {
        if let Some(agent_id) = self.agent_id {
            return Ok(vec![Owner::Agent(agent_id.to_owned())]);
        }
        let mut owners: Vec<Owner> = self.agent_ids.iter().cloned().map(Owner::Agent).collect();
        owners.extend(self.source.open_channel_ids()?.into_iter().map(Owner::Channel));
        Ok(owners)
    }

    fn routines(&self, owner: &Owner) -> Outcome<Vec<Value>> {
        let routines = match owner {
            Owner::Agent(agent_id) => self.source.agent_routines(agent_id)?,
            Owner::Channel(channel_id) => self.source.channel_routines(channel_id)?,
        };
        Ok(routines.into_iter().filter(|routine| routine["active"] == true).collect())
    }

    fn runs(&self, _owner: &Owner, _routine_id: &str, _limit: usize) -> Outcome<Vec<Value>> {
        Ok(Vec::new())
    }
}

/// `localRoutineFeedDocument(service, translate)(agentId)`: the active routines of one agent, or of every agent and
/// open channel, for the next [`FEED_DAYS`] days. The feed starts now, so no run history is read.
pub fn feed_document(source: &dyn FeedSource, agent_id: Option<&str>, now: i64) -> Result<String, DocumentFailure> {
    let agents = source.agents()?;
    let agent_ids: Vec<String> =
        agents.iter().map(|agent| agent["id"].as_str().unwrap_or_default().to_owned()).collect();
    if let Some(agent_id) = agent_id
        && !agent_ids.iter().any(|id| id == agent_id)
    {
        return Err(DocumentFailure::AgentNotFound);
    }
    let active = Active { source, agent_id, agent_ids };
    let calendar = build_routine_calendar(now, now + FEED_DAYS * DAY_MS, now, &active)?;
    let mut names: HashMap<&str, &str> = HashMap::new();
    for agent in &agents {
        names.insert(agent["id"].as_str().unwrap_or_default(), agent["name"].as_str().unwrap_or_default());
    }
    let mut descriptions: HashMap<String, String> = HashMap::new();
    for routine in calendar["routines"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let owner = &routine["owner"];
        let line = if owner["kind"] == "agent" {
            let name = names.get(owner["agentId"].as_str().unwrap_or_default()).copied().unwrap_or_default();
            text_with("routine.feed.eventAgent", &[("name", name)])
        } else {
            let name = source.channel_name(owner["channelId"].as_str().unwrap_or_default())?;
            text_with("routine.feed.eventChannel", &[("name", &name)])
        };
        let timezone = routine["timezone"].as_str().unwrap_or_default();
        let zone = text_with("routine.feed.eventTimezone", &[("timezone", timezone)]);
        descriptions.insert(routine["id"].as_str().unwrap_or_default().to_owned(), format!("{line}\n{zone}"));
    }
    let describe = |routine_id: &str| descriptions.get(routine_id).cloned().unwrap_or_default();
    let feed_text = FeedText { calendar_name: text("routine.feed.calendarName"), description: &describe };
    Ok(routine_feed_ics(&calendar, &feed_text, now))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;

    impl FeedSource for Fixed {
        fn agents(&self) -> Outcome<Vec<Value>> {
            Ok(vec![json!({ "id": "a1", "name": "Ann" }), json!({ "id": "a2", "name": "Bob" })])
        }
        fn open_channel_ids(&self) -> Outcome<Vec<String>> {
            Ok(vec!["c1".to_owned()])
        }
        fn channel_name(&self, _channel_id: &str) -> Outcome<String> {
            Ok("general".to_owned())
        }
        fn agent_routines(&self, agent_id: &str) -> Outcome<Vec<Value>> {
            Ok(match agent_id {
                "a1" => vec![
                    json!({ "id": "r1", "name": "Morning", "active": true, "timezone": "UTC",
                        "trigger": { "kind": "schedule", "schedule": { "kind": "interval", "amount": 1, "unit": "days",
                            "anchorAt": "2026-05-01T09:00:00.000Z" } } }),
                    json!({ "id": "r2", "name": "Off", "active": false, "timezone": "UTC",
                        "trigger": { "kind": "schedule", "schedule": { "kind": "interval", "amount": 1, "unit": "days",
                            "anchorAt": "2026-05-01T09:00:00.000Z" } } }),
                ],
                _ => Vec::new(),
            })
        }
        fn channel_routines(&self, _channel_id: &str) -> Outcome<Vec<Value>> {
            Ok(vec![json!({ "id": "r3", "name": "Weekly", "active": true, "timezone": "Europe/Istanbul",
                "trigger": { "kind": "schedule", "schedule": { "kind": "once", "date": "2026-05-03", "time": "10:00" } } })])
        }
    }

    #[test]
    fn the_feed_lists_the_active_routines_for_thirty_days() {
        let now = codebot_db::schema::parse_iso_millis("2026-05-01T10:00:00.000Z").unwrap();
        let document = feed_document(&Fixed, None, now).unwrap();
        assert_eq!(document.matches("BEGIN:VEVENT").count(), 31);
        assert!(document.contains("UID:r1-20260502T090000Z@routines.codebot.invalid\r\n"));
        assert!(!document.contains("UID:r1-20260501T090000Z"));
        assert!(!document.contains("SUMMARY:Off"));
        assert!(document.contains("UID:r3-20260503T070000Z@routines.codebot.invalid\r\n"));
        assert!(document.contains("DESCRIPTION:Channel: general\\nTime zone: Europe/Istanbul\r\n"));
        assert!(document.contains("DESCRIPTION:Agent: Ann\\nTime zone: UTC\r\n"));
        let one = feed_document(&Fixed, Some("a2"), now).unwrap();
        assert_eq!(one.matches("BEGIN:VEVENT").count(), 0);
        assert_eq!(feed_document(&Fixed, Some("nobody"), now), Err(DocumentFailure::AgentNotFound));
    }

    #[test]
    fn a_run_in_the_history_replaces_its_scheduled_run() {
        let routine = json!({ "id": "r1", "timezone": "UTC", "trigger": { "schedule": {
            "kind": "interval", "amount": 1, "unit": "days", "anchorAt": "2026-05-01T09:00:00.000Z" } } });
        let from = codebot_db::schema::parse_iso_millis("2026-05-01T00:00:00.000Z").unwrap();
        let now = from + 12 * 3_600_000;
        let history = [json!({ "id": "run-1", "scheduledFor": "2026-05-01T09:00:00.000Z", "status": "succeeded" })];
        let runs = routine_runs(&routine, &history, from, from + 3 * DAY_MS, now);
        let ids: Vec<&str> = runs.iter().map(|run| run["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["run-1", "r1@2026-05-02T09:00:00.000Z", "r1@2026-05-03T09:00:00.000Z"]);
        assert_eq!(runs[0]["at"], "2026-05-01T09:00:00.000Z");
        let broken = json!({ "id": "r9", "timezone": "Nowhere/Zone", "trigger": { "schedule": { "kind": "interval" } } });
        assert!(routine_runs(&broken, &[], from, from + DAY_MS, now).is_empty());
    }
}
