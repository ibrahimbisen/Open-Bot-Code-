//! Time zones the way `new Intl.DateTimeFormat("en-US", { timeZone })` reads them in the app's JavaScript engine
//! (Electron 45: V8 15.6, ICU 78.2, tzdata 2026e).
//!
//! Names: the set ICU accepts, in any letter case (`data/v8-time-zones.txt`, recorded from the engine by
//! `tests/ts/record-zone-names.cjs`: IANA names and links, ICU's legacy ids such as `US/Pacific-New`, `ACT` and the 13
//! `SystemV/` zones), plus the ECMA-402 offset zones `±HH`, `±HHMM` and `±HH:MM` (the sign may be U+2212).
//!
//! Rules: jiff, which reads the system time zone database (macOS, Linux; `TZDIR` is honoured) and uses its bundled copy
//! on Windows, so they stay as current as the operating system. The chrono-tz rules this crate used before were compiled
//! in and went stale (tzdata 2025b: Casablanca, Vancouver, Edmonton, Winnipeg and Chisinau came out an hour off in
//! 2026). A listed name the database does not know is looked up again by the name ICU resolves it to (`ACT` is
//! `Australia/Darwin`). The `SystemV/` zones are not in tzdata: they get ICU's rule (daylight time from the last Sunday
//! of April to the last Sunday of October at 02:00, the rule ICU uses from 1976 on).
//!
//! jiff covers the years -9999 to 9999; a JS `Date` reaches ±275,760. Past jiff's range an instant is moved by whole
//! 400-year Gregorian cycles (the calendar and the tzdata rules for the far future repeat with that period; the far
//! past is local mean time, a fixed offset), so every instant a JS `Date` can hold gets an offset.
use std::collections::HashMap;
use std::sync::OnceLock;

use jiff::Timestamp;
use jiff::tz::{Offset, TimeZone};

const DAY_MS: i64 = 86_400_000;
/// One Gregorian cycle: 146,097 days.
const CYCLE_MS: i64 = 146_097 * DAY_MS;
/// Instants inside ±(1970 + 7,000 years) need no move; jiff reaches ±9999.
const SAFE_MS: i64 = 7_000 * 365 * DAY_MS;
/// `±8.64e15` ms: the range of a JS `Date`.
pub const MAX_DATE_MS: i64 = 8_640_000_000_000_000;

/// Names ICU accepts but that Node's ICU (and the QA reference) refuses. Electron 45 accepts `Factory` (UTC, "-00");
/// node 24 does not. Kept refused until QA settles which engine is the reference for it (see
/// docs/rust-migration/status/qa-workflows-team-services.md, notes from REV-WT).
const REFUSED: &[&str] = &["factory"];

/// The `SystemV/` zones of ICU as POSIX TZ rules.
const SYSTEM_V: &[(&str, &str)] = &[
    ("systemv/ast4", "AST4"),
    ("systemv/ast4adt", "AST4ADT,M4.5.0,M10.5.0"),
    ("systemv/cst6", "CST6"),
    ("systemv/cst6cdt", "CST6CDT,M4.5.0,M10.5.0"),
    ("systemv/est5", "EST5"),
    ("systemv/est5edt", "EST5EDT,M4.5.0,M10.5.0"),
    ("systemv/hst10", "HST10"),
    ("systemv/mst7", "MST7"),
    ("systemv/mst7mdt", "MST7MDT,M4.5.0,M10.5.0"),
    ("systemv/pst8", "PST8"),
    ("systemv/pst8pdt", "PST8PDT,M4.5.0,M10.5.0"),
    ("systemv/yst9", "YST9"),
    ("systemv/yst9ydt", "YST9YDT,M4.5.0,M10.5.0"),
];

/// Lower-case name -> (name as ICU spells it, the name it resolves to).
fn names() -> &'static HashMap<String, (&'static str, &'static str)> {
    static NAMES: OnceLock<HashMap<String, (&'static str, &'static str)>> = OnceLock::new();
    NAMES.get_or_init(|| {
        include_str!("../data/v8-time-zones.txt")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
            .filter_map(|line| line.split_once(' '))
            .filter(|(name, _)| !REFUSED.contains(&name.to_ascii_lowercase().as_str()))
            .map(|(name, canonical)| (name.to_ascii_lowercase(), (name, canonical)))
            .collect()
    })
}

/// An ECMA-402 offset time zone (`±HH`, `±HHMM`, `±HH:MM`; `-`, `+` or U+2212), in seconds.
pub fn offset_zone(zone: &str) -> Option<i32> {
    let (sign, rest) = if let Some(rest) = zone.strip_prefix('+') {
        (1, rest)
    } else if let Some(rest) = zone.strip_prefix('-').or_else(|| zone.strip_prefix('\u{2212}')) {
        (-1, rest)
    } else {
        return None;
    };
    let b = rest.as_bytes();
    if !b.iter().enumerate().all(|(i, c)| c.is_ascii_digit() || (i == 2 && *c == b':' && b.len() == 5)) {
        return None;
    }
    let two = |from: usize| i32::from(b[from] - b'0') * 10 + i32::from(b[from + 1] - b'0');
    let (hours, minutes) = match b.len() {
        2 => (two(0), 0),
        4 => (two(0), two(2)),
        5 if b[2] == b':' => (two(0), two(3)),
        _ => return None,
    };
    (hours <= 23 && minutes <= 59).then_some(sign * (hours * 3600 + minutes * 60))
}

/// Whether `Intl.DateTimeFormat` accepts the name (no rules are loaded).
pub fn is_valid(name: &str) -> bool {
    offset_zone(name).is_some() || names().contains_key(&name.to_ascii_lowercase())
}

/// The name `resolvedOptions().timeZone` gives (`Europe/Kyiv` -> `Europe/Kiev`, `+0100` -> `+01:00`).
pub fn resolved_name(name: &str) -> Option<String> {
    if let Some(seconds) = offset_zone(name) {
        let sign = if seconds < 0 { '-' } else { '+' };
        let abs = seconds.abs();
        return Some(format!("{sign}{:02}:{:02}", abs / 3600, abs / 60 % 60));
    }
    names().get(&name.to_ascii_lowercase()).map(|(_, canonical)| (*canonical).to_string())
}

fn database_zone(name: &str) -> Option<TimeZone> {
    // jiff names `Etc/Unknown` its unknown zone; ICU refuses that name, so it never reaches here from the list.
    TimeZone::get(name).ok().or_else(|| jiff::tz::TimeZoneDatabase::bundled().get(name).ok())
}

/// A time zone with the rules of the system database.
#[derive(Clone, Debug)]
pub struct Zone {
    tz: TimeZone,
}

impl Zone {
    /// The zone `Intl.DateTimeFormat` would use for `name`, or `None` when the engine refuses the name (or, rarely, when
    /// the system database lacks a zone the engine knows).
    pub fn resolve(name: &str) -> Option<Zone> {
        if let Some(seconds) = offset_zone(name) {
            return Some(Zone { tz: TimeZone::fixed(Offset::from_seconds(seconds).ok()?) });
        }
        let key = name.to_ascii_lowercase();
        let (spelled, canonical) = *names().get(&key)?;
        if let Some((_, rule)) = SYSTEM_V.iter().find(|(id, _)| *id == key) {
            return Some(Zone { tz: TimeZone::posix(rule).ok()? });
        }
        if canonical.eq_ignore_ascii_case("utc") {
            return Some(Zone::utc());
        }
        let tz = database_zone(spelled).or_else(|| database_zone(canonical))?;
        Some(Zone { tz })
    }

    pub fn utc() -> Zone {
        Zone { tz: TimeZone::UTC }
    }

    /// The zone of this computer, as a JS engine started now would use it (`TZ`, else the system setting).
    pub fn system() -> Zone {
        Zone { tz: TimeZone::system() }
    }

    /// The UTC offset in seconds at the instant `ms` (any instant a JS `Date` can hold).
    pub fn offset_seconds(&self, ms: i64) -> i32 {
        let (inside, _) = into_jiff_range(ms);
        let Ok(at) = Timestamp::from_millisecond(inside) else { return 0 };
        self.tz.to_offset(at).seconds()
    }

    /// The local wall time of `ms`, as milliseconds since 1970-01-01T00:00 of that wall clock.
    pub fn local_ms(&self, ms: i64) -> i64 {
        ms + i64::from(self.offset_seconds(ms)) * 1000
    }

    /// The instant of a local wall time (milliseconds of the wall clock), the way V8 converts a date without an offset
    /// (`getOffsetFromLocal(UCAL_TZ_LOCAL_FORMER, UCAL_TZ_LOCAL_FORMER)`): a time skipped by a forward change uses the
    /// offset from before the change (02:30 on a spring-forward day becomes 03:30), a repeated time takes its first
    /// instant. This is jiff's "compatible" choice.
    pub fn utc_from_local(&self, local_ms: i64) -> i64 {
        let (inside, moved) = into_jiff_range(local_ms);
        let days = inside.div_euclid(DAY_MS);
        let rest = inside.rem_euclid(DAY_MS);
        let (year, month, day) = civil_from_days(days);
        let civil = (|| {
            let date = jiff::civil::Date::new(i16::try_from(year).ok()?, month as i8, day as i8).ok()?;
            let time = jiff::civil::Time::new(
                (rest / 3_600_000) as i8,
                (rest / 60_000 % 60) as i8,
                (rest / 1000 % 60) as i8,
                (rest % 1000 * 1_000_000) as i32,
            )
            .ok()?;
            let instant = self.tz.to_ambiguous_timestamp(date.to_datetime(time)).compatible().ok()?;
            Some(instant.as_millisecond())
        })();
        match civil {
            Some(utc) => utc + moved,
            // Not reachable inside the moved range; fall back to the offset at the wall time read as UTC.
            None => local_ms - i64::from(self.offset_seconds(local_ms)) * 1000,
        }
    }
}

/// `ms` moved by whole 400-year cycles into the range jiff covers, and the amount it was moved by (add it back).
fn into_jiff_range(ms: i64) -> (i64, i64) {
    if ms > SAFE_MS {
        let cycles = (ms - SAFE_MS) / CYCLE_MS + 1;
        (ms - cycles * CYCLE_MS, cycles * CYCLE_MS)
    } else if ms < -SAFE_MS {
        let cycles = (-SAFE_MS - ms) / CYCLE_MS + 1;
        (ms + cycles * CYCLE_MS, -cycles * CYCLE_MS)
    } else {
        (ms, 0)
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_zones_like_ecma_402() {
        for (zone, seconds) in [("+01", 3600), ("+0100", 3600), ("+01:00", 3600), ("-05:30", -19_800), ("\u{2212}01:00", -3600)] {
            assert_eq!(offset_zone(zone), Some(seconds), "{zone}");
        }
        assert_eq!(offset_zone("-00:00"), Some(0));
        assert_eq!(offset_zone("+2359"), Some(86_340));
        for zone in ["+24:00", "+1:00", "UTC+1", "+01:00:00", "+23:60", "+01:0", "+0:100", "+", "", "01:00", "+１２"] {
            assert_eq!(offset_zone(zone), None, "{zone}");
        }
        assert_eq!(resolved_name("+0100").as_deref(), Some("+01:00"));
        assert_eq!(resolved_name("\u{2212}0530").as_deref(), Some("-05:30"));
    }

    #[test]
    fn names_in_any_case_links_and_icu_ids() {
        for name in ["America/New_York", "america/new_york", "UTC", "utc", "Etc/GMT+5", "SystemV/EST5", "US/Pacific-New", "ACT"] {
            assert!(is_valid(name), "{name}");
            assert!(Zone::resolve(name).is_some(), "{name}");
        }
        for name in ["", "Local", "Etc/Unknown", "posixrules", "localtime", "posix/America/New_York", "Mars/Base", "Factory"] {
            assert!(!is_valid(name), "{name}");
            assert!(Zone::resolve(name).is_none(), "{name}");
        }
        assert_eq!(resolved_name("europe/kyiv").as_deref(), Some("Europe/Kiev"));
    }

    #[test]
    fn local_time_both_ways() {
        let new_york = Zone::resolve("America/New_York").unwrap();
        // 2026-03-08 02:30 does not exist: the offset from before the change (-05:00) gives 07:30Z.
        assert_eq!(new_york.utc_from_local(1_772_937_000_000), 1_772_955_000_000);
        // 2026-11-01 01:30 happens twice: the first (EDT) is 05:30Z.
        assert_eq!(new_york.utc_from_local(1_793_496_600_000), 1_793_511_000_000);
        assert_eq!(new_york.offset_seconds(1_793_511_000_000), -4 * 3600);
        // SystemV/EST5EDT keeps the pre-2007 rule: still standard time on 2026-04-20.
        let system_v = Zone::resolve("SystemV/EST5EDT").unwrap();
        assert_eq!(system_v.offset_seconds(1_776_686_400_000), -5 * 3600);
        assert_eq!(system_v.offset_seconds(1_782_907_200_000), -4 * 3600);
    }

    #[test]
    fn instants_past_year_9999_get_an_offset() {
        let new_york = Zone::resolve("America/New_York").unwrap();
        // +275760-07-01: summer, daylight time by the far-future rule.
        let summer = 8_634_000_000_000_000;
        assert_eq!(new_york.offset_seconds(summer), -4 * 3600);
        assert_eq!(new_york.utc_from_local(new_york.local_ms(summer)), summer);
        // -271821-04-20: before standard time, local mean time of New York (-4:56:02).
        assert_eq!(new_york.offset_seconds(-MAX_DATE_MS), -(4 * 3600 + 56 * 60 + 2));
    }
}
