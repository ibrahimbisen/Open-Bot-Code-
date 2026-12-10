//! `routineLocalTime(scheduledFor, timeZone)` of `delivery-content.ts` (the TS `workflowScheduleOutput` calls it too):
//! the line that tells a run its local time, written like `Intl.DateTimeFormat("en-US", { weekday: "long", year, month,
//! day, hour, minute: "2-digit", hourCycle: "h23", timeZoneName: "longOffset" })` does.
//!
//! `codebot_runtime::delivery::local_time` re-exports this one (the runtime depends on this crate). It replaced a
//! `chrono-tz` version: `chrono-tz` 0.10.4 compiles its rules into the binary, and they went stale (Casablanca after
//! 2026 came out +01:00, where V8, JavaScriptCore and the system tzdata 2026f give +00:00).
//!
//! Time zones and dates come from the shared readers of this crate: `zone::Zone` (the names the app's ICU accepts, in any
//! letter case, the ECMA-402 offset zones and the `SystemV/` zones, with the rules of the system time zone database
//! through jiff) and `jsdate::parse_local` (`new Date(text)`: the ISO and legacy forms, a text without a zone is local
//! time of this computer, day rollover such as `2026-02-30` = March 2). Replayed by `tests/local_time.rs` against the
//! cases recorded from the TypeScript for the runtime (`crates/runtime/tests/fixtures/turn-context.json`, `localTimes`).
use crate::zone::Zone;

const DAY_MS: i64 = 86_400_000;

/// `new Date(text).getTime()`; `None` is NaN.
pub fn parse_date(text: &str) -> Option<i64> {
    crate::jsdate::parse_local(text)
}

struct LocalParts {
    year: i64,
    month: i64,
    day: i64,
    weekday: i64,
    hour: i64,
    minute: i64,
}

/// The local wall time and the UTC offset (seconds) of `ms` in `zone`, or `None` for a zone that Intl rejects.
fn local_parts(ms: i64, zone: &str) -> Option<(LocalParts, i32)> {
    let zone = Zone::resolve(zone)?;
    let offset = zone.offset_seconds(ms);
    let local = ms + i64::from(offset) * 1000;
    let days = local.div_euclid(DAY_MS);
    let rest = local.rem_euclid(DAY_MS);
    let (year, month, day) = civil_from_days(days);
    let parts = LocalParts {
        year,
        month,
        day,
        weekday: (days + 4).rem_euclid(7),
        hour: rest / 3_600_000,
        minute: rest / 60_000 % 60,
    };
    Some((parts, offset))
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// `GMT±HH:MM`, with `:SS` when the offset has seconds (local mean time before standard zones).
fn long_offset(seconds: i32) -> String {
    let sign = if seconds < 0 { '-' } else { '+' };
    let abs = seconds.abs();
    let (h, m, s) = (abs / 3600, abs / 60 % 60, abs % 60);
    if s == 0 {
        format!("GMT{sign}{h:02}:{m:02}")
    } else {
        format!("GMT{sign}{h:02}:{m:02}:{s:02}")
    }
}

/// Sunday is 0, like `Date.prototype.getDay`.
fn weekday_name(day: i64) -> &'static str {
    ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"][day.rem_euclid(7) as usize]
}

/// `routineLocalTime(scheduledFor, timeZone)`: one line, or none for a missing or bad zone or date.
pub fn routine_local_time(scheduled_for: &str, time_zone: Option<&str>) -> Vec<String> {
    let Some(zone) = time_zone.filter(|zone| !zone.is_empty()) else {
        return Vec::new();
    };
    let Some(ms) = parse_date(scheduled_for) else {
        return Vec::new();
    };
    let Some((local, offset)) = local_parts(ms, zone) else {
        return Vec::new();
    };
    // `year: "numeric"` prints the year of the era: 1 BC (year 0) is `1`, 2 BC (year -1) is `2`, and no era is named.
    let year = if local.year < 1 { 1 - local.year } else { local.year };
    let text = format!(
        "{}, {}-{:02}-{:02} {:02}:{:02}",
        weekday_name(local.weekday),
        year,
        local.month,
        local.day,
        local.hour,
        local.minute
    );
    vec![format!(
        "Local time of this run: {text} in {zone} ({}). Read dates such as today on this clock.",
        long_offset(offset)
    )]
}
