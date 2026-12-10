const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn time_value(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64, millis: i64, offset_minutes: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 24 || minute > 59 || second > 59 {
        return None;
    }
    if hour == 24 && (minute != 0 || second != 0 || millis != 0) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(((days * 24 + hour) * 60 + minute - offset_minutes) * 60_000 + second * 1000 + millis)
}

fn number(text: &str) -> Option<i64> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())).then(|| text.parse().ok()).flatten()
}

fn clock(text: &str) -> Option<(i64, i64, i64)> {
    let mut parts = text.split(':');
    let hour = number(parts.next()?)?;
    let minute = number(parts.next()?)?;
    let second = parts.next().map_or(Some(0), number)?;
    parts.next().is_none().then_some((hour, minute, second))
}

fn zone(text: &str) -> Option<i64> {
    match text.to_ascii_lowercase().as_str() {
        "gmt" | "ut" | "utc" | "z" => return Some(0),
        _ => {}
    }
    let (sign, rest) = match text.as_bytes().first()? {
        b'+' => (1, &text[1..]),
        b'-' => (-1, &text[1..]),
        _ => return None,
    };
    let digits: String = rest.chars().filter(|character| *character != ':').collect();
    if digits.len() != 4 {
        return None;
    }
    Some(sign * (number(&digits[..2])? * 60 + number(&digits[2..])?))
}

fn rfc_date(text: &str) -> Option<i64> {
    let text = match text.find(',') {
        Some(comma) => &text[comma + 1..],
        None => text,
    };
    let words: Vec<&str> = text.split(|character: char| character == ' ' || character == '-').filter(|word| !word.is_empty()).collect();
    let day = number(words.first()?)?;
    let month = MONTHS.iter().position(|month| words.get(1).is_some_and(|word| word.to_ascii_lowercase().starts_with(month)))?;
    let mut year = number(words.get(2)?)?;
    if words[2].len() == 2 {
        year += if year < 50 { 2000 } else { 1900 };
    }
    let (hour, minute, second) = words.get(3).map_or(Some((0, 0, 0)), |time| clock(time))?;
    let offset = words.get(4).map_or(Some(0), |name| zone(name))?;
    if words.len() > 5 {
        return None;
    }
    time_value(year, i64::try_from(month).ok()? + 1, day, hour, minute, second, 0, offset)
}

fn iso_date(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = number(&text[..4])?;
    let month = number(&text[5..7])?;
    let day = number(&text[8..10])?;
    let rest = &text[10..];
    if rest.is_empty() {
        return time_value(year, month, day, 0, 0, 0, 0, 0);
    }
    let rest = rest.strip_prefix(['T', 't', ' '])?;
    let zone_at = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let (time, zone_text) = rest.split_at(zone_at);
    let (time, millis) = match time.split_once('.') {
        Some((time, fraction)) => {
            let digits: String = fraction.chars().take(3).collect();
            let padded = format!("{digits:0<3}");
            (time, number(fraction).and(number(&padded))?)
        }
        None => (time, 0),
    };
    let (hour, minute, second) = clock(time)?;
    let offset = if zone_text.is_empty() { 0 } else { zone(zone_text)? };
    time_value(year, month, day, hour, minute, second, millis, offset)
}

pub fn parse(text: &str) -> Option<i64> {
    let text = crate::js::trim(text);
    iso_date(text).or_else(|| rfc_date(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_read_like_date_parse() {
        assert_eq!(parse("Tue, 10 Dec 2024 01:02:03 GMT"), Some(1_733_792_523_000));
        assert_eq!(parse("10 Dec 2024 01:02:03 +0100"), Some(1_733_788_923_000));
        assert_eq!(parse("2024-12-10T01:02:03.5Z"), Some(1_733_792_523_500));
        assert_eq!(parse("1970-01-01"), Some(0));
        assert_eq!(parse("nonsense"), None);
        assert_eq!(parse(""), None);
    }
}
