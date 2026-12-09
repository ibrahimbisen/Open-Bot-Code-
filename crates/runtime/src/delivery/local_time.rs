//! `routineLocalTime(scheduledFor, timeZone)` of `delivery-content.ts`: the line that tells a routine run its local
//! time, written like `Intl.DateTimeFormat("en-US", { weekday: "long", year, month, day, hour, minute: "2-digit",
//! hourCycle: "h23", timeZoneName: "longOffset" })` does (V8 and JavaScriptCore agree on every case of the fixture).
//!
//! Time zones: IANA names and links in any letter case, and the ECMA-402 offset zones `±HH`, `±HHMM`, `±HH:MM`. The
//! names resolve through jiff, which reads the system time zone database (macOS, Linux) and falls back to its bundled
//! copy (Windows). That keeps the rules as current as the JS engine's ICU data; a database compiled into the binary goes
//! stale (Morocco left its permanent +01:00 in 2026, for example). Dates: the ISO forms of `Date.parse` (`YYYY`, `YYYY-MM`, `YYYY-MM-DD`, then `T`, `t` or a
//! space and `HH:MM[:SS[.fff…]]`, then `Z` or `±HH:MM`), with JS day rollover (`2026-02-30` is March 2). A date-time
//! without an offset is local time in JS; the app always writes `toISOString()`, so it is read as UTC here.
//! Replayed by `tests/turn_context.rs` (`localTimes` of `tests/fixtures/turn-context.json`).
use jiff::Timestamp;
use jiff::civil::{DateTime, Weekday};
use jiff::tz::{Offset, TimeZone};

const DAY_MS: i64 = 86_400_000;
/// `±8.64e15` ms: the range of a JS `Date`.
const MAX_DATE_MS: i64 = 8_640_000_000_000_000;

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `Date.parse(text)` for the ISO forms (see the module notes); `None` is NaN.
pub fn parse_date(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let digits = |from: usize, len: usize| -> Option<i64> {
        let part = text.get(from..from + len)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let (year, mut at) = match b.first() {
        Some(b'+' | b'-') => {
            let year = digits(1, 6)?;
            if b[0] == b'-' && year == 0 {
                return None;
            }
            (if b[0] == b'-' { -year } else { year }, 7)
        }
        _ => (digits(0, 4)?, 4),
    };
    let (mut month, mut day) = (1, 1);
    if b.get(at) == Some(&b'-') {
        month = digits(at + 1, 2)?;
        at += 3;
        if b.get(at) == Some(&b'-') {
            day = digits(at + 1, 2)?;
            at += 3;
        }
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut ms = days_from_civil(year, month, day) * DAY_MS;
    if at < b.len() {
        if !matches!(b[at], b'T' | b't' | b' ') {
            return None;
        }
        let hour = digits(at + 1, 2)?;
        if b.get(at + 3) != Some(&b':') {
            return None;
        }
        let minute = digits(at + 4, 2)?;
        at += 6;
        let (mut second, mut millis) = (0, 0);
        if b.get(at) == Some(&b':') {
            second = digits(at + 1, 2)?;
            at += 3;
            if b.get(at) == Some(&b'.') {
                let start = at + 1;
                let mut end = start;
                while end < b.len() && b[end].is_ascii_digit() {
                    end += 1;
                }
                if end == start {
                    return None;
                }
                let kept = &text[start..end.min(start + 3)];
                millis = kept.parse::<i64>().ok()? * 10_i64.pow(3 - kept.len() as u32);
                at = end;
            }
        }
        if hour > 24
            || minute > 59
            || second > 59
            || (hour == 24 && (minute, second, millis) != (0, 0, 0))
        {
            return None;
        }
        let offset = match &text[at..] {
            "" | "Z" | "z" => 0,
            rest if rest.len() == 6
                && matches!(rest.as_bytes()[0], b'+' | b'-')
                && rest.as_bytes()[3] == b':' =>
            {
                let hours = digits(at + 1, 2)?;
                let minutes = digits(at + 4, 2)?;
                if hours > 23 || minutes > 59 {
                    return None;
                }
                let sign = if rest.as_bytes()[0] == b'-' { -1 } else { 1 };
                sign * (hours * 3_600_000 + minutes * 60_000)
            }
            _ => return None,
        };
        ms += hour * 3_600_000 + minute * 60_000 + second * 1000 + millis - offset;
    }
    (ms.abs() <= MAX_DATE_MS).then_some(ms)
}

/// An ECMA-402 offset time zone (`±HH`, `±HHMM`, `±HH:MM`), in seconds.
fn offset_zone(zone: &str) -> Option<i32> {
    let b = zone.as_bytes();
    let sign = match b.first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let two = |from: usize| -> Option<i32> {
        let part = zone.get(from..from + 2)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let hours = two(1)?;
    let minutes = match b.len() {
        3 => 0,
        5 => two(3)?,
        6 if b[3] == b':' => two(4)?,
        _ => return None,
    };
    (hours <= 23 && minutes <= 59).then_some(sign * (hours * 3600 + minutes * 60))
}

/// The local wall time and the UTC offset (seconds) of `ms` in `zone`, or `None` for a zone that Intl rejects.
fn local_parts(ms: i64, zone: &str) -> Option<(DateTime, i32)> {
    let tz = match offset_zone(zone) {
        Some(seconds) => TimeZone::fixed(Offset::from_seconds(seconds).ok()?),
        // jiff answers `Etc/Unknown` with its "unknown" zone; Intl rejects the name.
        None if zone.eq_ignore_ascii_case("etc/unknown") => return None,
        None => TimeZone::get(zone).ok()?,
    };
    let zoned = Timestamp::from_millisecond(ms).ok()?.to_zoned_datetime(tz);
    Some((zoned.datetime(), zoned.offset().seconds()))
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

fn weekday_name(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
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
    let text = format!(
        "{}, {}-{:02}-{:02} {:02}:{:02}",
        weekday_name(local.weekday()),
        local.year(),
        local.month(),
        local.day(),
        local.hour(),
        local.minute()
    );
    vec![format!(
        "Local time of this run: {text} in {zone} ({}). Read dates such as today on this clock.",
        long_offset(offset)
    )]
}
