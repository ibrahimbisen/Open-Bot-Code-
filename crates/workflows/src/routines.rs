//! Routine scheduling decisions from `routine-store.ts` (`skipMissed`, `missedOccurrences`, policies) and
//! `routine-timer.ts` (delay before the next tick). The SQL/event-log side is the `MissedStore` trait;
//! `MemoryRoutines` is the in-memory fake. Decisions are replayed against a mirror of the TS code recorded by
//! `tests/ts/record-workflows.ts` (the TS methods are private and tied to SQLite, so the recorder copies their logic
//! and calls the real schedule functions).
use crate::schedule::{self, Schedule, ScheduleError, parse_js_date, to_iso};
use serde_json::{Value, json};

/// `ROUTINE_MISSED_COUNT_LIMIT + 1`.
pub const MISSED_WALK_LIMIT: i64 = 1000;
const HOUR_MS: i64 = 3_600_000;
/// `MISSED_WINDOWS_MS`; `None` is infinity.
const MISSED_WINDOWS_MS: [Option<i64>; 5] =
    [Some(HOUR_MS), Some(24 * HOUR_MS), Some(32 * 24 * HOUR_MS), Some(400 * 24 * HOUR_MS), None];
pub const MAX_DELAY_MS: i64 = 60_000;
pub const MIN_REFIRE_GAP_MS: i64 = 2_000;

type Result<T> = std::result::Result<T, ScheduleError>;

#[derive(Debug, Clone, PartialEq)]
pub struct Missed {
    pub count: i64,
    pub truncated: bool,
    pub last: i64,
    pub previous: Option<i64>,
    pub next: i64,
}

/// `missedOccurrences`: walks at most 1000 occurrences, then jumps by windows to the newest two before `now`.
pub fn missed_occurrences(schedule_json: &Value, timezone: &str, first: i64, now: i64) -> Result<Missed> {
    schedule::validate_stored_schedule(schedule_json, timezone)?;
    let parsed = Schedule::from_value(schedule_json).ok_or(ScheduleError::Invalid)?;
    let step = |after: i64| schedule::next_valid_occurrence(&parsed, timezone, after);
    let mut previous = None;
    let mut last = first;
    let mut count = 1;
    let mut next = step(last)?;
    while next <= now && count < MISSED_WALK_LIMIT {
        previous = Some(last);
        last = next;
        count += 1;
        next = step(last)?;
    }
    if next > now {
        return Ok(Missed { count, truncated: false, last, previous, next });
    }
    for window in MISSED_WINDOWS_MS {
        let start = window.map_or(last, |w| last.max(now - w));
        let mut newest = (start == last).then_some(last);
        let mut before = if start == last { previous } else { None };
        let mut cursor = step(start)?;
        while cursor <= now {
            before = newest;
            newest = Some(cursor);
            cursor = step(cursor)?;
        }
        if let (Some(newest), Some(before)) = (newest, before) {
            return Ok(Missed { count, truncated: true, last: newest, previous: Some(before), next: cursor });
        }
    }
    Err(ScheduleError::Literal("The missed routine occurrences could not be found.".into()))
}

/// `limitPolicyFor`.
pub fn limit_policy_for(schedule_kind: &str, requested: Option<&str>) -> String {
    if schedule_kind == "once" { "wait".into() } else { requested.unwrap_or("wait").into() }
}

/// `defaultMissedPolicy`.
pub fn default_missed_policy(schedule_kind: &str) -> &'static str {
    if schedule_kind == "once" { "run-once" } else { "skip" }
}

/// `RoutineTimer.arm`: how long to wait before the next tick. `refire_gap_ms` is
/// `lastFiredAt + 2000 - now` (negative or zero when the gap has passed).
pub fn timer_delay_ms(due_at_ms: i64, now_ms: i64, refire_gap_ms: i64) -> i64 {
    0.max((due_at_ms - now_ms).min(MAX_DELAY_MS)).max(refire_gap_ms)
}

/// `RoutineTimer.nextDueAt`: the earliest due text across sources. An empty text counts as none (TS `dueAt &&`).
///
/// TS compares the texts. That is the time order for `toISOString` texts of years 0 to 9999, which is what the
/// sources give; outside that range (`+010000-…`, `-000001-…`) the sign sorts first, and TS then waits for a far year
/// and starves the other sources. So two texts that both parse are compared by time here; otherwise by text, as TS.
pub fn earliest_due(sources: &[Option<String>]) -> Option<String> {
    let mut earliest: Option<(&String, Option<i64>)> = None;
    for due in sources.iter().flatten().filter(|due| !due.is_empty()) {
        let at = crate::schedule::parse_js_date(due);
        let sooner = earliest.is_none_or(|(current, current_at)| match (at, current_at) {
            (Some(at), Some(current_at)) => at < current_at,
            _ => due < current,
        });
        if sooner {
            earliest = Some((due, at));
        }
    }
    earliest.map(|(due, _)| due.clone())
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoutineView {
    pub id: String,
    pub trigger_id: String,
    pub schedule: Value,
    pub timezone: String,
    pub next_run_at: String,
    pub missed_policy: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Advance { routine_id: String, trigger_id: String, next_run_at: String },
    Complete { routine_id: String, trigger_id: String },
    Missed { routine_id: String, trigger_id: String, first: String, until: Option<String>, count: i64, next: Option<String> },
}

impl Action {
    pub fn to_json(&self) -> Value {
        match self {
            Self::Advance { routine_id, trigger_id, next_run_at } => {
                json!({"type":"advance","routineId":routine_id,"triggerId":trigger_id,"nextRunAt":next_run_at})
            }
            Self::Complete { routine_id, trigger_id } => json!({"type":"complete","routineId":routine_id,"triggerId":trigger_id}),
            Self::Missed { routine_id, trigger_id, first, until, count, next } => json!({
                "type":"missed","routineId":routine_id,"triggerId":trigger_id,"first":first,"until":until,"count":count,"next":next
            }),
        }
    }
}

/// The database seam: reads and the writes `skipMissed` makes.
pub trait MissedStore {
    fn active(&self) -> Vec<RoutineView>;
    /// `MAX(scheduled_for)` of scheduled runs of the trigger at or after `from` (ISO text).
    fn latest_scheduled_run(&self, trigger_id: &str, from: &str) -> Option<String>;
    fn apply(&mut self, action: Action);
}

fn iso(ms: i64) -> String {
    to_iso(ms)
}

/// `RoutineStore.skipMissed`. `held` is the inclusive window `[since, until]` of ms whose due times are left alone.
pub fn skip_missed<S: MissedStore>(store: &mut S, now: i64, held: Option<(i64, i64)>) -> Result<()> {
    for routine in store.active() {
        let due = parse_js_date(&routine.next_run_at).unwrap_or(i64::MIN);
        if let Some((since, until)) = held
            && due >= since
            && due <= until
        {
            continue;
        }
        let advance = |store: &mut S, to: String| {
            if to != routine.next_run_at {
                store.apply(Action::Advance { routine_id: routine.id.clone(), trigger_id: routine.trigger_id.clone(), next_run_at: to });
            }
        };
        let record = |store: &mut S, first: i64, until: i64, count: i64, next: Option<i64>| {
            store.apply(Action::Missed {
                routine_id: routine.id.clone(),
                trigger_id: routine.trigger_id.clone(),
                first: iso(first),
                until: (count > 1).then(|| iso(until)),
                count,
                next: next.map(iso),
            });
        };
        let kind = routine.schedule.get("kind").and_then(Value::as_str).unwrap_or("");
        let ran = store.latest_scheduled_run(&routine.trigger_id, &routine.next_run_at);
        if kind == "once" {
            if due <= now {
                if ran.is_some() {
                    store.apply(Action::Complete { routine_id: routine.id.clone(), trigger_id: routine.trigger_id.clone() });
                } else if routine.missed_policy.as_deref() != Some("run-once") {
                    record(store, due, due, 1, None);
                }
            }
            continue;
        }
        if due > now {
            let next = schedule::next_occurrence(&routine.schedule, &routine.timezone, now)?;
            advance(store, iso(next));
            continue;
        }
        let first = match &ran {
            Some(ran) => {
                schedule::next_occurrence(&routine.schedule, &routine.timezone, parse_js_date(ran).unwrap_or(i64::MIN))?
            }
            None => due,
        };
        if first > now {
            advance(store, iso(first));
            continue;
        }
        let missed = missed_occurrences(&routine.schedule, &routine.timezone, first, now)?;
        if routine.missed_policy.as_deref() == Some("run-once") {
            let Some(previous) = missed.previous else { continue };
            let count = if missed.truncated { missed.count } else { missed.count - 1 };
            record(store, first, previous, count, Some(missed.last));
        } else {
            record(store, first, missed.last, missed.count, Some(missed.next));
        }
    }
    Ok(())
}

/// In-memory fake: routines, scheduled runs per trigger, and the actions applied.
#[derive(Default)]
pub struct MemoryRoutines {
    pub routines: Vec<RoutineView>,
    pub runs: std::collections::BTreeMap<String, Vec<String>>,
    pub actions: Vec<Action>,
}

impl MissedStore for MemoryRoutines {
    fn active(&self) -> Vec<RoutineView> {
        self.routines.clone()
    }
    fn latest_scheduled_run(&self, trigger_id: &str, from: &str) -> Option<String> {
        self.runs.get(trigger_id)?.iter().filter(|r| r.as_str() >= from).max().cloned()
    }
    fn apply(&mut self, action: Action) {
        self.actions.push(action.clone());
        match action {
            Action::Advance { trigger_id, next_run_at, .. } => {
                for r in self.routines.iter_mut().filter(|r| r.trigger_id == trigger_id) {
                    r.next_run_at = next_run_at.clone();
                }
            }
            Action::Complete { trigger_id, .. } => self.routines.retain(|r| r.trigger_id != trigger_id),
            Action::Missed { trigger_id, next, .. } => match next {
                Some(next) => {
                    for r in self.routines.iter_mut().filter(|r| r.trigger_id == trigger_id) {
                        r.next_run_at = next.clone();
                    }
                }
                None => self.routines.retain(|r| r.trigger_id != trigger_id),
            },
        }
    }
}

/// JSON scenario entry for `workflows:routine.skipMissed`.
pub fn run_scenario(params: &Value) -> std::result::Result<Value, ScheduleError> {
    let now = params["nowMs"].as_i64().unwrap_or(0);
    let held = params.get("held").filter(|h| !h.is_null()).map(|h| (h["sinceMs"].as_i64().unwrap_or(0), h["untilMs"].as_i64().unwrap_or(0)));
    let mut store = MemoryRoutines::default();
    for r in params["routines"].as_array().into_iter().flatten() {
        let text = |k: &str| r[k].as_str().unwrap_or("").to_owned();
        store.routines.push(RoutineView {
            id: text("id"),
            trigger_id: text("triggerId"),
            schedule: r["schedule"].clone(),
            timezone: text("timezone"),
            next_run_at: text("nextRunAt"),
            missed_policy: r["missedPolicy"].as_str().map(str::to_owned),
        });
        let runs: Vec<String> = r["runs"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
        store.runs.insert(text("triggerId"), runs);
    }
    skip_missed(&mut store, now, held)?;
    Ok(Value::Array(store.actions.iter().map(Action::to_json).collect()))
}

/// State after `skipMissed` (`workflows:routine.skipMissedState`): the routines with their active flag and next run,
/// and the cancelled "missed" run rows, as read back from SQLite in the recording.
pub fn run_scenario_state(params: &Value) -> std::result::Result<Value, ScheduleError> {
    let actions = run_scenario(params)?;
    let mut routines: Vec<(String, bool, String)> = params["routines"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| (r["id"].as_str().unwrap_or("").to_owned(), true, r["nextRunAt"].as_str().unwrap_or("").to_owned()))
        .collect();
    let trigger_of = |id: &str| -> Option<usize> {
        params["routines"].as_array()?.iter().position(|r| r["id"].as_str() == Some(id))
    };
    let mut runs: Vec<(String, String, i64, Value)> = Vec::new();
    for a in actions.as_array().into_iter().flatten() {
        let Some(i) = trigger_of(a["routineId"].as_str().unwrap_or("")) else { continue };
        match a["type"].as_str() {
            Some("advance") => routines[i].2 = a["nextRunAt"].as_str().unwrap_or("").to_owned(),
            Some("complete") => routines[i].1 = false,
            _ => {
                runs.push((
                    routines[i].0.clone(),
                    a["first"].as_str().unwrap_or("").to_owned(),
                    a["count"].as_i64().unwrap_or(0),
                    a["until"].clone(),
                ));
                match a["next"].as_str() {
                    Some(next) => routines[i].2 = next.to_owned(),
                    None => routines[i].1 = false,
                }
            }
        }
    }
    routines.sort_by(|a, b| a.0.cmp(&b.0));
    runs.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    Ok(json!({
        "routines": routines.iter().map(|(id, active, next)| json!({"id": id, "active": active, "nextRunAt": next})).collect::<Vec<_>>(),
        "runs": runs.iter().map(|(id, first, count, until)| json!({"id": id, "scheduledFor": first, "missedCount": count, "missedUntil": until})).collect::<Vec<_>>(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_delay_rules() {
        assert_eq!(timer_delay_ms(10_000, 0, -5), 10_000);
        assert_eq!(timer_delay_ms(1_000_000, 0, -5), 60_000);
        assert_eq!(timer_delay_ms(0, 5_000, 1_500), 1_500);
        assert_eq!(earliest_due(&[None, Some("b".into()), Some("a".into())]), Some("a".into()));
        assert_eq!(earliest_due(&[Some(String::new()), Some("b".into())]), Some("b".into()), "TS `dueAt &&`");
        assert_eq!(earliest_due(&[Some(String::new())]), None);
        let late = "2027-01-01T00:00:00.000Z".to_string();
        let far = "+010000-01-01T00:00:00.000Z".to_string();
        assert_eq!(earliest_due(&[Some(far.clone()), Some(late.clone())]), Some(late.clone()), "by time");
        assert_eq!(earliest_due(&[Some(late), Some("2026-12-31T23:59:59.999Z".into())]).unwrap(), "2026-12-31T23:59:59.999Z");
    }

    #[test]
    fn policies() {
        assert_eq!(limit_policy_for("once", Some("skip")), "wait");
        assert_eq!(limit_policy_for("daily", None), "wait");
        assert_eq!(default_missed_policy("once"), "run-once");
    }
}
