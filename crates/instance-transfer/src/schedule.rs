//! `isRoutineSchedule` of `@codebot/contracts/ipc` (`ipc-routines.ts`), for the routines in a transfer file.
use serde_json::Value;

const ROUTINE_CRON: usize = 255;

fn integer_in_range(value: Option<&Value>, minimum: f64, maximum: f64) -> bool {
    value.and_then(Value::as_f64).is_some_and(|number| number.fract() == 0.0 && number >= minimum && number <= maximum)
}

fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

/// `isRoutineTime`: `HH:MM`, 00:00 to 23:59.
fn is_time(value: Option<&Value>) -> bool {
    let Some(text) = string(value) else { return false };
    let bytes = text.as_bytes();
    bytes.len() == 5
        && bytes[2] == b':'
        && matches!((bytes[0], bytes[1]), (b'0' | b'1', b'0'..=b'9') | (b'2', b'0'..=b'3'))
        && (b'0'..=b'5').contains(&bytes[3])
        && bytes[4].is_ascii_digit()
}

/// `isRoutineDate`: `YYYY-MM-DD` of a real day (year 100 or later).
pub fn is_routine_date(value: Option<&Value>) -> bool {
    let Some(text) = string(value) else { return false };
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| {
        bytes[range.clone()].iter().all(u8::is_ascii_digit).then(|| text[range].parse::<u32>().ok()).flatten()
    };
    let (Some(year), Some(month), Some(day)) = (digits(0..4), digits(5..7), digits(8..10)) else { return false };
    // `Date.UTC` reads the years 0 to 99 as 1900 to 1999, so their date never matches.
    if year < 100 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}

fn is_day_selection(value: Option<&Value>) -> bool {
    let Some(kind) = value.and_then(|value| value.as_object()?.get("kind")?.as_str()) else { return false };
    if kind == "every-day" {
        return true;
    }
    let Some(days) = value.and_then(|value| value.get("days")?.as_array()).filter(|days| !days.is_empty()) else {
        return false;
    };
    match kind {
        "days-of-week" => days.iter().all(|day| integer_in_range(Some(day), 0.0, 6.0)),
        "days-of-month" => days.iter().all(|day| integer_in_range(Some(day), 1.0, 31.0)),
        _ => false,
    }
}

fn is_time_selection(value: Option<&Value>) -> bool {
    let Some(record) = value.and_then(Value::as_object) else { return false };
    match string(record.get("kind")) {
        Some("at-time") => is_time(record.get("time")),
        Some("every") => {
            integer_in_range(record.get("amount"), 1.0, 100_000.0)
                && matches!(string(record.get("unit")), Some("minutes" | "hours"))
        }
        _ => false,
    }
}

/// `isRoutineSchedule(value)`.
pub fn is_routine_schedule(value: &Value) -> bool {
    let Some(record) = value.as_object() else { return false };
    let field = |key: &str| record.get(key);
    match string(field("kind")) {
        Some("hourly") => integer_in_range(field("minute"), 0.0, 59.0),
        Some("daily" | "weekdays") => is_time(field("time")),
        Some("weekly") => integer_in_range(field("weekday"), 0.0, 6.0) && is_time(field("time")),
        Some("monthly") => integer_in_range(field("day"), 1.0, 31.0) && is_time(field("time")),
        Some("interval") => {
            integer_in_range(field("amount"), 1.0, 100_000.0)
                && matches!(string(field("unit")), Some("minutes" | "hours" | "days"))
                && string(field("anchorAt")).is_some_and(|anchor| codebot_cloud_sync::dates::parse(anchor).is_some())
        }
        Some("advanced") => {
            field("months")
                .and_then(Value::as_array)
                .is_some_and(|months| !months.is_empty() && months.iter().all(|month| integer_in_range(Some(month), 1.0, 12.0)))
                && is_day_selection(field("days"))
                && is_time_selection(field("time"))
        }
        Some("custom") => string(field("expression"))
            .is_some_and(|expression| !expression.is_empty() && expression.encode_utf16().count() <= ROUTINE_CRON),
        Some("once") => is_routine_date(field("date")) && is_time(field("time")),
        _ => false,
    }
}
