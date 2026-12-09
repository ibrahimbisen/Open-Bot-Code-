//! Helpers that make Rust strings behave like the JavaScript strings the TypeScript code used.
//! JavaScript counts UTF-16 code units (`length`, `slice`), and its `\s` and `trim()` use a fixed
//! white-space list that differs a little from Rust's `char::is_whitespace`.

/// `true` for the characters JavaScript `\s` matches (and `String.prototype.trim` removes).
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{000B}' | '\u{000C}' | '\r' | ' ' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// JavaScript `text.trim()`.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// JavaScript `text.trimStart()`.
pub fn js_trim_start(text: &str) -> &str {
    text.trim_start_matches(is_js_space)
}

/// JavaScript `text.length`: the number of UTF-16 code units.
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// JavaScript `text.slice(start, end)` on UTF-16 offsets. Returns `None` when an offset falls
/// inside a surrogate pair (JavaScript would make a lone surrogate, which Rust cannot hold).
pub fn slice_utf16(text: &str, start: usize, end: usize) -> Option<&str> {
    let end = end.min(utf16_len(text));
    if start > end {
        return Some("");
    }
    let (mut units, mut from, mut to) = (0usize, None, None);
    for (index, c) in text.char_indices() {
        if units == start {
            from = Some(index);
        }
        if units == end {
            to = Some(index);
        }
        units += c.len_utf16();
    }
    if units == start {
        from = Some(text.len());
    }
    if units == end {
        to = Some(text.len());
    }
    Some(&text[from?..to?])
}

/// JavaScript `text.slice(0, count)` that never splits a surrogate pair (drops the half pair).
pub fn prefix_utf16(text: &str, count: usize) -> String {
    let mut units = 0usize;
    let mut out = String::new();
    for c in text.chars() {
        if units + c.len_utf16() > count {
            break;
        }
        units += c.len_utf16();
        out.push(c);
    }
    out
}

/// JavaScript `Date.parse` for the ISO forms the messaging code stores. `None` is NaN.
pub fn parse_iso_ms(text: &str) -> Option<i64> {
    let text = text.trim();
    let (date, rest) = text
        .split_once('T')
        .map_or((text, None), |(d, r)| (d, Some(r)));
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next().map_or(Some(1), |m| m.parse().ok())?;
    let day: i64 = parts.next().map_or(Some(1), |d| d.parse().ok())?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (mut hour, mut minute, mut second, mut millis, mut offset_minutes) =
        (0i64, 0i64, 0i64, 0i64, 0i64);
    if let Some(rest) = rest {
        let (clock, zone) = match rest.find(['Z', 'z', '+', '-']) {
            Some(index) => (&rest[..index], &rest[index..]),
            None => (rest, "Z"),
        };
        let mut clock_parts = clock.split(':');
        hour = clock_parts.next()?.parse().ok()?;
        minute = clock_parts.next().map_or(Some(0), |m| m.parse().ok())?;
        if let Some(sec) = clock_parts.next() {
            let (whole, fraction) = sec.split_once('.').map_or((sec, ""), |(w, f)| (w, f));
            second = whole.parse().ok()?;
            if !fraction.is_empty() {
                let digits: String = fraction.chars().take(3).collect();
                millis = format!("{digits:0<3}").parse().ok()?;
            }
        }
        if zone.len() > 1 {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let body = &zone[1..];
            let (h, m) = body.split_once(':').unwrap_or((body, "0"));
            offset_minutes = sign * (h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?);
        }
    }
    let days = days_from_civil(year, month, day);
    Some(((days * 24 + hour) * 60 + minute - offset_minutes) * 60_000 + second * 1000 + millis)
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `new Date(ms).toISOString()` for a valid range.
pub fn iso_from_ms(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000
    )
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// Milliseconds since the epoch now.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// `new Date().toISOString()`.
pub fn now_iso() -> String {
    iso_from_ms(now_ms())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_counts() {
        assert_eq!(utf16_len("a\u{1F600}b"), 4);
        assert_eq!(slice_utf16("a\u{1F600}b", 1, 3), Some("\u{1F600}"));
        assert_eq!(slice_utf16("a\u{1F600}b", 1, 2), None);
        assert_eq!(prefix_utf16("a\u{1F600}b", 2), "a");
    }

    #[test]
    fn trim_matches_js() {
        assert_eq!(js_trim("\u{FEFF} a \u{85}"), "a \u{85}");
    }

    #[test]
    fn iso_round_trip() {
        let ms = parse_iso_ms("2026-12-09T10:20:30.123Z").unwrap();
        assert_eq!(iso_from_ms(ms), "2026-12-09T10:20:30.123Z");
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso_ms("2026-01-01T01:00:00+01:00"),
            parse_iso_ms("2026-01-01T00:00:00Z")
        );
    }
}
