//! `RoutineTimer` of `src/backend/routine-timer.ts` as a state machine. The clock is injected (`set_now` / `advance_to`,
//! ms; `performance.now()` is `now + perf_offset`), the single timer is a field, and the sources of due routines are a
//! host trait ([`RoutineHost`]) that the storage owners fill: the db/workflows side answers `next_due_at` and runs
//! `process_due`; the tests use a scripted fake. Replayed against fake-clock traces of the real TS class
//! (`tests/routine_timer.rs`).

const MAX_DELAY_MS: f64 = 60_000.0;
const MIN_REFIRE_GAP_MS: f64 = 2_000.0;

/// Pause flags that a source can change while it processes (`active()` in TS, plus the timer methods it may call).
#[derive(Debug, Default, Clone, Copy)]
pub struct Control {
    suspended: bool,
    held: bool,
}

impl Control {
    /// `() => !this.#paused()`.
    pub fn active(&self) -> bool {
        !(self.suspended || self.held)
    }
    pub fn suspend(&mut self) {
        self.suspended = true;
    }
    /// Inside a fire, `resume` only clears the flag (`arm` returns early while firing).
    pub fn resume(&mut self) {
        self.suspended = false;
    }
    pub fn hold(&mut self) {
        self.held = true;
    }
    pub fn release(&mut self) {
        self.held = false;
    }
}

/// What the timer needs from the routine storage and the application (the `sources`, `isRunning` and `onError`
/// arguments of the TS constructor).
pub trait RoutineHost {
    /// Number of `RoutineDueSource`s now (`sources()` is read again at each arm and fire).
    fn source_count(&self) -> usize;
    /// `source.nextDueAt()`: an ISO timestamp or none.
    fn next_due_at(&self, source: usize) -> Option<String>;
    /// `isRunning()`.
    fn is_running(&self) -> bool;
    /// `source.processDue(now, active)`; the error is the `cause` text for `onError`.
    fn process_due(&mut self, source: usize, now_ms: f64, control: &mut Control) -> Result<(), String>;
    /// `onError(code, error)`.
    fn on_error(&mut self, code: &str, error: &str);
}

#[derive(Debug, Clone, Copy)]
struct Armed {
    /// When the JS timer fires.
    at: f64,
    /// `dueAt` captured by `arm`.
    due_at: f64,
}

#[derive(Debug)]
pub struct RoutineTimer {
    now: f64,
    perf_offset: f64,
    timer: Option<Armed>,
    firing: bool,
    control: Control,
    last_fired_at: f64,
}

/// `new Date(iso).getTime()` for the ISO forms the stores write; NaN otherwise.
pub fn parse_iso(s: &str) -> f64 {
    let b = s.as_bytes();
    let num = |from: usize, to: usize| -> Option<i64> {
        let part = s.get(from..to)?;
        if part.bytes().all(|c| c.is_ascii_digit()) { part.parse().ok() } else { None }
    };
    let parsed = (|| {
        if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
            return None;
        }
        let (y, mo, d, h, mi, sec) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
        let (ms, end) = if b[19] == b'.' { (num(20, 23)?, 23) } else { (0, 19) };
        if s.get(end..)? != "Z" || !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 59 {
            return None;
        }
        let y2 = if mo <= 2 { y - 1 } else { y };
        let era = y2.div_euclid(400);
        let yoe = y2.rem_euclid(400);
        let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        Some(((days * 24 + h) * 60 + mi) * 60_000 + sec * 1000 + ms)
    })();
    parsed.map_or(f64::NAN, |v| v as f64)
}

/// `new Date(ms).toISOString()` for years 0000 to 9999.
pub fn iso_ms(ms: f64) -> String {
    let ms = ms as i64;
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let (y, m, d) = crate::memory_review::civil(days);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60, rest % 1000)
}

fn js_max(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::NEG_INFINITY, |a, b| if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) })
}

fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.min(b) }
}

impl RoutineTimer {
    pub fn new(perf_offset: f64) -> Self {
        Self { now: 0.0, perf_offset, timer: None, firing: false, control: Control::default(), last_fired_at: f64::NEG_INFINITY }
    }

    pub fn set_now(&mut self, ms: f64) {
        self.now = ms;
    }

    pub fn now(&self) -> f64 {
        self.now
    }

    /// When the armed timer fires, if one is armed.
    pub fn pending(&self) -> Option<f64> {
        self.timer.map(|t| t.at)
    }

    pub fn held(&self) -> bool {
        self.control.held
    }

    fn paused(&self) -> bool {
        !self.control.active()
    }

    pub fn next_due_at(&self, host: &dyn RoutineHost) -> Option<String> {
        let mut earliest: Option<String> = None;
        for i in 0..host.source_count() {
            if let Some(due) = host.next_due_at(i).filter(|d| !d.is_empty())
                && earliest.as_ref().is_none_or(|e| due < *e)
            {
                earliest = Some(due);
            }
        }
        earliest
    }

    pub fn arm(&mut self, host: &dyn RoutineHost) {
        if self.firing {
            return;
        }
        self.timer = None;
        if self.paused() || !host.is_running() {
            return;
        }
        let Some(earliest) = self.next_due_at(host) else { return };
        let due_at = parse_iso(&earliest);
        let refire_gap = self.last_fired_at + MIN_REFIRE_GAP_MS - (self.now + self.perf_offset);
        let delay = js_max(&[0.0, js_min(due_at - self.now, MAX_DELAY_MS), refire_gap]);
        // setTimeout turns anything outside 1..=2^31-1 (and NaN) into 1 ms.
        let delay = if delay >= 1.0 && delay <= 2_147_483_647.0 { delay } else { 1.0 };
        self.timer = Some(Armed { at: self.now + delay, due_at });
    }

    pub fn suspend(&mut self) {
        self.control.suspended = true;
        self.timer = None;
    }

    pub fn resume(&mut self, host: &dyn RoutineHost) {
        self.control.suspended = false;
        self.arm(host);
    }

    pub fn hold(&mut self) {
        self.control.held = true;
        self.timer = None;
    }

    pub fn release(&mut self, host: &dyn RoutineHost) {
        self.control.held = false;
        self.arm(host);
    }

    pub fn dispose(&mut self) {
        self.timer = None;
    }

    /// Moves the clock to `target`, running the timer when it is due (in TS the timer callback, then `fire`).
    pub fn advance_to(&mut self, host: &mut dyn RoutineHost, target: f64) {
        while let Some(t) = self.timer {
            if t.at > target {
                break;
            }
            self.now = self.now.max(t.at);
            self.timer = None;
            if self.now < t.due_at {
                self.arm(host);
            } else {
                self.fire(host);
            }
        }
        self.now = target;
    }

    fn fire(&mut self, host: &mut dyn RoutineHost) {
        let now = self.now;
        self.firing = true;
        for i in 0..host.source_count() {
            if self.paused() {
                break;
            }
            if let Err(cause) = host.process_due(i, now, &mut self.control) {
                host.on_error("routine_scheduler_failed", &cause);
            }
        }
        self.firing = false;
        self.last_fired_at = self.now + self.perf_offset;
        self.arm(host);
    }
}
