//! The routine timing of the Electron app (`RoutineScheduler.processDue`, `skipMissed`, `RoutineTimer`, `RoutineWake`) on
//! the Rust side: a real database file and the real timer, with a test that plays the agent host (answers each enqueue
//! event). The routine of the report: a daily one at 09:00 in `America/Chicago`.
//!
//! - Due while the app runs: it fires once and the trigger moves to the next 09:00.
//! - Missed while the app was closed: `skipMissed` at the start keeps the last missed time for a `run-once` routine
//!   (it fires once, at once) and drops all of them for a `skip` routine.
//! - Missed while the Mac slept: the timer stops at the sleep and, at the wake, runs the overdue routine once.
//! - No double runs: a run that is still open skips the next time; a fired time never fires again.
use codebot_bridge::protocol::Outgoing;
use codebot_bridge::server::EventSink;
use codebot_core::routine_scheduler::RoutineScheduler;
use codebot_db::endpoints::MainDb;
use codebot_db::routines::RoutineStore;
use codebot_workflows::schedule::{parse_js_date, to_iso};
use codebot_workflows::timer::system_clock;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

const HOUR: i64 = 3_600_000;

/// A database in a temp folder, a daily 09:00 Chicago routine `r1` of agent `a1`, and the scheduler's events.
struct Setup {
    _dir: tempfile::TempDir,
    db: Arc<MainDb>,
    scheduler: Arc<RoutineScheduler>,
    events: mpsc::Receiver<Outgoing>,
    sink: EventSink,
    enqueued: Arc<Mutex<Vec<Value>>>,
}

fn store<T>(db: &MainDb, work: impl FnOnce(&RoutineStore<'_>) -> T) -> T {
    db.with_db(|db| work(&RoutineStore::new(db, "agent").unwrap())).expect("the database is open")
}

fn setup(missed_policy: &str) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(MainDb::new(Some(dir.path().to_path_buf())));
    assert!(db.call("db:init", &json!({})).is_ok());
    let schedule = json!({ "kind": "daily", "time": "09:00" });
    let now = to_iso(system_clock());
    store(&db, |routines| {
        routines
            .create(&json!({
                "ownerId": "a1", "routineId": "r1", "triggerId": "t1", "now": now,
                "name": "Cloud Sync: daily new-version check", "instruction": "Check for a new version",
                "active": true, "timezone": "America/Chicago", "schedule": schedule,
                "limitPolicy": "wait", "missedPolicy": missed_policy, "runIn": "chat",
                "payload": { "name": "Cloud Sync: daily new-version check", "instruction": "Check for a new version",
                    "active": true, "timezone": "America/Chicago", "schedule": schedule, "ownerId": "a1" }
            }))
            .expect("the routine is saved");
    });
    let (sink, events) = EventSink::channel(64);
    Setup { _dir: dir, scheduler: RoutineScheduler::new(Arc::clone(&db)), db, events, sink, enqueued: Arc::default() }
}

impl Setup {
    /// Moves the trigger's next time (the app was closed, the Mac slept, or the time is near).
    fn set_next(&self, at_ms: i64) {
        store(&self.db, |routines| routines.advance_trigger("r1", "t1", &to_iso(at_ms), &to_iso(system_clock())).unwrap());
    }

    fn next_run_ms(&self) -> i64 {
        let routine = store(&self.db, |routines| routines.get("a1", "r1").unwrap().unwrap());
        parse_js_date(routine["trigger"]["nextRunAt"].as_str().unwrap()).unwrap()
    }

    fn runs(&self) -> Vec<Value> {
        store(&self.db, |routines| routines.list_runs("a1", "r1", 50, true).unwrap())
    }

    /// Plays the agent host: answers every enqueue event with `error` (none: delivered) and records the runs.
    fn answer_enqueues(&mut self, error: Option<String>) {
        let (enqueued, scheduler) = (Arc::clone(&self.enqueued), Arc::clone(&self.scheduler));
        let mut events = std::mem::replace(&mut self.events, mpsc::channel(1).1);
        tokio::spawn(async move {
            while let Some(Outgoing::Event { event, payload }) = events.recv().await {
                if event == "workflows:scheduler.enqueue" {
                    let run = payload["run"].clone();
                    let id = run["id"].as_str().unwrap().to_owned();
                    enqueued.lock().unwrap().push(run);
                    scheduler.answer_enqueue(&id, error.clone());
                }
            }
        });
    }

    async fn wait_for_enqueues(&self, count: usize, within: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + within;
        while tokio::time::Instant::now() < deadline {
            if self.enqueued.lock().unwrap().len() >= count {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.enqueued.lock().unwrap().len() >= count
    }

    fn count(&self) -> usize {
        self.enqueued.lock().unwrap().len()
    }
}

/// 09:00 in Chicago is 15:00 UTC in winter and 14:00 UTC in summer.
fn is_nine_in_chicago(iso: &str) -> bool {
    iso.ends_with("T15:00:00.000Z") || iso.ends_with("T14:00:00.000Z")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_routine_due_while_the_app_runs_fires_once_and_moves_to_the_next_nine() {
    let mut test = setup("skip");
    test.set_next(system_clock() + 4_000);
    test.answer_enqueues(None);
    assert!(test.scheduler.start(test.sink.clone()).unwrap());
    assert!(!test.wait_for_enqueues(1, Duration::from_millis(1_000)).await, "not before its time");
    assert!(test.wait_for_enqueues(1, Duration::from_secs(8)).await, "it fires when due");
    // Past the timer's 2 s gap between passes: still one run, and the next time is a later 09:00 Chicago.
    tokio::time::sleep(Duration::from_millis(3_000)).await;
    assert_eq!(test.count(), 1, "no double run");
    assert_eq!(test.runs().len(), 1);
    let run = test.enqueued.lock().unwrap()[0].clone();
    assert_eq!((run["agentId"].as_str(), run["routineId"].as_str()), (Some("a1"), Some("r1")));
    let next = test.next_run_ms();
    assert!(next > system_clock() && is_nine_in_chicago(&to_iso(next)), "next: {}", to_iso(next));
    test.scheduler.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_once_routine_missed_while_the_app_was_closed_runs_once_at_the_start() {
    let mut test = setup("run-once");
    // Closed for three mornings: the first missed 09:00 is three days and a bit ago.
    test.set_next(system_clock() - 74 * HOUR);
    // The agent service's start (`skipMissed(now)`), then the scheduler's.
    store(&test.db, |routines| routines.skip_missed(&to_iso(system_clock()), None, &(0..8).map(|n| format!("skip-{n}")).collect::<Vec<_>>()).unwrap());
    test.answer_enqueues(None);
    assert!(test.scheduler.start(test.sink.clone()).unwrap());
    assert!(test.wait_for_enqueues(1, Duration::from_secs(8)).await, "the catch-up run");
    tokio::time::sleep(Duration::from_millis(3_000)).await;
    assert_eq!(test.count(), 1, "one catch-up run, not one for each missed morning");
    let runs = test.runs();
    let scheduled: Vec<&Value> = runs.iter().filter(|run| run["missed"].is_null()).collect();
    assert_eq!(scheduled.len(), 1, "{runs:?}");
    let when = scheduled[0]["scheduledFor"].as_str().unwrap();
    assert!(is_nine_in_chicago(when), "the run is for a 09:00 Chicago time: {when}");
    let age = system_clock() - parse_js_date(when).unwrap();
    assert!((0..=25 * HOUR).contains(&age), "it is the latest missed morning: {when}");
    assert!(runs.iter().any(|run| !run["missed"].is_null()), "the earlier mornings are recorded as skipped: {runs:?}");
    let next = test.next_run_ms();
    assert!(next > system_clock() && is_nine_in_chicago(&to_iso(next)));
    test.scheduler.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skip_routine_missed_while_the_app_was_closed_does_not_run_at_the_start() {
    // As in Electron: a daily routine has the `skip` policy unless it was set otherwise, so a restart after the missed
    // 09:00 records it as skipped and waits for the next one.
    let mut test = setup("skip");
    test.set_next(system_clock() - 26 * HOUR);
    store(&test.db, |routines| routines.skip_missed(&to_iso(system_clock()), None, &["skip-1".to_owned()]).unwrap());
    test.answer_enqueues(None);
    assert!(test.scheduler.start(test.sink.clone()).unwrap());
    assert!(!test.wait_for_enqueues(1, Duration::from_millis(2_500)).await);
    let runs = test.runs();
    assert!(runs.iter().all(|run| !run["missed"].is_null()), "only a skipped record: {runs:?}");
    assert!(test.next_run_ms() > system_clock());
    test.scheduler.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_routine_missed_during_sleep_runs_once_at_the_wake() {
    let mut test = setup("skip");
    test.set_next(system_clock() + 3 * HOUR);
    test.answer_enqueues(None);
    assert!(test.scheduler.start(test.sink.clone()).unwrap());
    // The Mac goes to sleep (`NSWorkspace` sleep: `suspend`); the clock passes 09:00 meanwhile.
    assert!(test.scheduler.suspend());
    test.set_next(system_clock() - 2 * HOUR);
    test.scheduler.arm();
    assert!(!test.wait_for_enqueues(1, Duration::from_millis(2_500)).await, "nothing runs while the timer sleeps");
    // The wake (`resume`): the routine is overdue and runs once, and only once.
    assert!(test.scheduler.resume());
    assert!(test.wait_for_enqueues(1, Duration::from_secs(8)).await, "the catch-up at the wake");
    tokio::time::sleep(Duration::from_millis(3_000)).await;
    assert_eq!(test.count(), 1, "no double run");
    assert_eq!(test.runs().len(), 1);
    assert!(test.next_run_ms() > system_clock());
    test.scheduler.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_delivery_does_not_fire_the_same_time_again() {
    let mut test = setup("skip");
    test.set_next(system_clock() + 1_000);
    test.answer_enqueues(Some("The agent is gone.".to_owned()));
    assert!(test.scheduler.start(test.sink.clone()).unwrap());
    assert!(test.wait_for_enqueues(1, Duration::from_secs(8)).await);
    tokio::time::sleep(Duration::from_millis(3_000)).await;
    assert_eq!(test.count(), 1, "the trigger moved on at the first pass");
    test.scheduler.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_time_that_comes_while_the_last_run_is_open_is_skipped_not_doubled() {
    let mut test = setup("skip");
    test.set_next(system_clock() + 1_000);
    test.answer_enqueues(None);
    // The agent host says that the routine's last run has not finished (`#hasLiveRun`), before each pass.
    let state: codebot_core::routine_scheduler::StateSource =
        Arc::new(|| Box::pin(async { Some(json!({ "liveRuns": [{ "agentId": "a1", "routineId": "r1" }] })) }));
    assert!(test.scheduler.start_with_state(test.sink.clone(), Some(state)).unwrap());
    tokio::time::sleep(Duration::from_millis(4_000)).await;
    assert_eq!(test.count(), 0, "no second run while the first is open");
    let runs = test.runs();
    assert!(
        runs.iter().any(|run| run["error"].as_str() == Some("Skipped: the last run had not finished")),
        "the skipped time is recorded: {runs:?}"
    );
    assert!(test.next_run_ms() > system_clock(), "the trigger moved on");
    test.scheduler.stop().await;
}
