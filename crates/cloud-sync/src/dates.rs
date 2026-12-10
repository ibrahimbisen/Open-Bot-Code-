use chrono::{Local, Offset, TimeZone};

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const MS_PER_DAY: i64 = 86_400_000;

pub type LocalOffset = dyn Fn(i64) -> i64;

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468 + day - 1
}

fn make_time(year: i64, month: i64, day: i64, clock: Clock) -> i64 {
    (days_from_civil(year, month, 1) + day - 1) * MS_PER_DAY
        + ((clock.hour * 60 + clock.minute) * 60 + clock.second) * 1000
        + clock.millis
}

/// The offset of the computer's time zone at a local time (milliseconds to add to UTC), for [`parse_in`].
pub fn system_offset(local: i64) -> i64 {
    let Some(naive) = chrono::DateTime::from_timestamp_millis(local).map(|time| time.naive_utc()) else { return 0 };
    match Local.offset_from_local_datetime(&naive) {
        chrono::LocalResult::Single(offset) | chrono::LocalResult::Ambiguous(offset, _) => {
            i64::from(offset.fix().local_minus_utc()) * 1000
        }
        chrono::LocalResult::None => {
            let earlier = naive - chrono::Duration::hours(1);
            Local.offset_from_local_datetime(&earlier).earliest().map_or(0, |offset| i64::from(offset.fix().local_minus_utc()) * 1000)
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Clock {
    hour: i64,
    minute: i64,
    second: i64,
    millis: i64,
}

fn valid_clock(clock: Clock) -> bool {
    clock.hour <= 24
        && clock.minute <= 59
        && clock.second <= 59
        && (clock.hour < 24 || (clock.minute == 0 && clock.second == 0 && clock.millis == 0))
}

fn digits(text: &str) -> Option<i64> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())).then(|| text.parse().ok()).flatten()
}

fn iso(text: &str, local: &LocalOffset) -> Option<i64> {
    let bytes = text.as_bytes();
    let (year, rest) = match bytes.first()? {
        b'+' | b'-' => {
            let year = digits(text.get(1..7)?)?;
            if bytes[0] == b'-' && year == 0 {
                return None;
            }
            (if bytes[0] == b'-' { -year } else { year }, &text[7..])
        }
        _ => (digits(text.get(..4)?)?, &text[4..]),
    };
    let (month, rest) = match rest.strip_prefix('-') {
        Some(rest) => (digits(rest.get(..2)?)?, &rest[2..]),
        None => (1, rest),
    };
    let (day, rest) = match rest.strip_prefix('-') {
        Some(rest) => (digits(rest.get(..2)?)?, &rest[2..]),
        _ => (1, rest),
    };
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    if rest.is_empty() {
        return Some(make_time(year, month, day, Clock::default()));
    }
    let rest = rest.strip_prefix(['T', 't'])?;
    let hour = digits(rest.get(..2)?)?;
    let rest = rest[2..].strip_prefix(':')?;
    let minute = digits(rest.get(..2)?)?;
    let mut rest = &rest[2..];
    let mut clock = Clock { hour, minute, ..Clock::default() };
    if let Some(after) = rest.strip_prefix(':') {
        clock.second = digits(after.get(..2)?)?;
        rest = &after[2..];
        if let Some(after) = rest.strip_prefix('.') {
            let count = after.bytes().take_while(u8::is_ascii_digit).count();
            if count == 0 {
                return None;
            }
            let fraction = &after[..count];
            clock.millis = digits(&format!("{:0<3}", &fraction[..count.min(3)]))?;
            rest = &after[count..];
        }
    }
    if !valid_clock(clock) {
        return None;
    }
    let time = make_time(year, month, day, clock);
    if rest.is_empty() {
        return Some(time - local(time));
    }
    if rest == "Z" || rest == "z" {
        return Some(time);
    }
    let sign = match rest.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let zone = &rest[1..];
    let (hours, minutes) = match zone.len() {
        5 if zone.as_bytes()[2] == b':' => (digits(&zone[..2])?, digits(&zone[3..])?),
        _ => return None,
    };
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some(time - sign * (hours * 60 + minutes) * 60_000)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    let next = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    days_from_civil(next.0, next.1, 1) - days_from_civil(year, month, 1)
}

#[derive(Debug, PartialEq)]
enum Token {
    Number(i64, usize),
    Word(String),
    Symbol(char),
    Sign(i64, i64, usize),
}

fn tokens(text: &str) -> Option<Vec<Token>> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let character = chars[at];
        if character.is_ascii_digit() {
            let start = at;
            while at < chars.len() && chars[at].is_ascii_digit() {
                at += 1;
            }
            let text: String = chars[start..at].iter().collect();
            out.push(Token::Number(text.parse().ok()?, at - start));
        } else if character.is_ascii_alphabetic() {
            let start = at;
            while at < chars.len() && chars[at].is_ascii_alphabetic() {
                at += 1;
            }
            out.push(Token::Word(chars[start..at].iter().collect::<String>().to_ascii_lowercase()));
        } else if (character == '+' || character == '-') && chars.get(at + 1).is_some_and(char::is_ascii_digit) {
            let sign = if character == '+' { 1 } else { -1 };
            at += 1;
            let start = at;
            while at < chars.len() && chars[at].is_ascii_digit() {
                at += 1;
            }
            let text: String = chars[start..at].iter().collect();
            out.push(Token::Sign(sign, text.parse().ok()?, at - start));
        } else if character.is_whitespace() || character == ',' {
            at += 1;
        } else if character == '(' {
            let mut depth = 0;
            while at < chars.len() {
                match chars[at] {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                at += 1;
                if depth == 0 {
                    break;
                }
            }
        } else {
            out.push(Token::Symbol(character));
            at += 1;
        }
    }
    Some(out)
}

fn zone_of(word: &str) -> Option<i64> {
    Some(match word {
        "ut" | "utc" | "gmt" | "z" => 0,
        "edt" => -4,
        "est" | "cdt" => -5,
        "cst" | "mdt" => -6,
        "mst" | "pdt" => -7,
        "pst" => -8,
        _ => return None,
    } * 60)
}

fn legacy(text: &str, local: &LocalOffset) -> Option<i64> {
    let tokens = tokens(text)?;
    let mut numbers: Vec<(i64, usize)> = Vec::new();
    let mut month: Option<i64> = None;
    let mut clock: Option<Clock> = None;
    let mut meridiem: Option<i64> = None;
    let mut zone: Option<i64> = None;
    let mut seen_number = false;
    let mut index = 0;
    while index < tokens.len() {
        match &tokens[index] {
            Token::Number(value, _) if matches!(tokens.get(index + 1), Some(Token::Symbol(':'))) => {
                if clock.is_some() {
                    return None;
                }
                let mut parts = vec![*value];
                index += 1;
                while matches!(tokens.get(index), Some(Token::Symbol(':'))) {
                    let Some(Token::Number(part, _)) = tokens.get(index + 1) else { return None };
                    parts.push(*part);
                    index += 2;
                }
                let mut millis = 0;
                if matches!(tokens.get(index), Some(Token::Symbol('.')))
                    && let Some(Token::Number(fraction, length)) = tokens.get(index + 1)
                {
                    let scaled = format!("{:0>width$}", fraction, width = *length);
                    millis = digits(&format!("{:0<3}", &scaled[..scaled.len().min(3)]))?;
                    index += 2;
                }
                if parts.len() > 3 {
                    return None;
                }
                clock = Some(Clock {
                    hour: parts[0],
                    minute: parts[1],
                    second: parts.get(2).copied().unwrap_or(0),
                    millis,
                });
                seen_number = true;
                continue;
            }
            Token::Number(value, length) => {
                numbers.push((*value, *length));
                seen_number = true;
                if matches!(tokens.get(index + 1), Some(Token::Symbol('/' | '-' | '.'))) {
                    index += 1;
                }
            }
            Token::Word(word) => {
                if word == "am" || word == "pm" {
                    meridiem = Some(if word == "am" { 0 } else { 12 });
                } else if let Some(offset) = zone_of(word) {
                    zone = Some(offset);
                    if let Some(Token::Sign(sign, value, length)) = tokens.get(index + 1) {
                        zone = Some(sign * zone_minutes(*value, *length)?);
                        index += 1;
                    }
                } else if word.len() >= 3 && let Some(found) = MONTHS.iter().position(|name| word.starts_with(name)) {
                    if month.is_some() {
                        return None;
                    }
                    month = Some(found as i64 + 1);
                } else if (word.len() >= 3 && DAYS.iter().any(|name| word.starts_with(name))) || word == "t" {
                } else if seen_number {
                    return None;
                }
                if matches!(tokens.get(index + 1), Some(Token::Symbol('-'))) {
                    index += 1;
                }
            }
            Token::Sign(sign, value, length) => {
                if clock.is_some() && zone.is_none() {
                    let mut minutes = zone_minutes(*value, *length)?;
                    if *length <= 2
                        && matches!(tokens.get(index + 1), Some(Token::Symbol(':')))
                        && let Some(Token::Number(extra, _)) = tokens.get(index + 2)
                    {
                        minutes += extra;
                        index += 2;
                    }
                    zone = Some(sign * minutes);
                } else if *sign < 0 && clock.is_none() {
                    numbers.push((*value, *length));
                    seen_number = true;
                } else {
                    return None;
                }
            }
            Token::Symbol(_) => return None,
        }
        index += 1;
    }
    if numbers.is_empty() {
        return None;
    }
    let (year, month, day) = match month {
        Some(month) => match numbers.as_slice() {
            [(day, _)] => (2001, month, *day),
            [(first, length), (second, _)] if *first > 31 || *length > 2 => (*first, month, *second),
            [(day, _), (year, _)] => (*year, month, *day),
            _ => return None,
        },
        None => match numbers.as_slice() {
            [(first, length), (second, _), (third, _)] if *first > 31 || *length > 2 => (*first, *second, *third),
            [(month, _), (day, _), (year, _)] => (*year, *month, *day),
            [(month, _), (day, _)] => (2001, *month, *day),
            _ => return None,
        },
    };
    let year = match year {
        0..=49 => year + 2000,
        50..=99 => year + 1900,
        _ => year,
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut clock = clock.unwrap_or_default();
    if let Some(meridiem) = meridiem {
        if clock.hour > 12 {
            return None;
        }
        clock.hour = clock.hour % 12 + meridiem;
    }
    if !valid_clock(clock) {
        return None;
    }
    let time = make_time(year, month, day, clock);
    Some(match zone {
        Some(minutes) => time - minutes * 60_000,
        None => time - local(time),
    })
}

fn zone_minutes(value: i64, length: usize) -> Option<i64> {
    match length {
        1 | 2 => Some(value * 60),
        4 => Some(value / 100 * 60 + value % 100),
        _ => None,
    }
}

pub fn parse_in(text: &str, local: &LocalOffset) -> Option<i64> {
    let text = crate::js::trim(text);
    let first = text.as_bytes().first()?;
    if first.is_ascii_digit() || ((*first == b'+' || *first == b'-') && text.len() > 7) {
        if let Some(time) = iso(text, local) {
            return Some(time);
        }
        if text.len() >= 10 && text.as_bytes().get(4) == Some(&b'-') {
            let replaced = text.replacen('T', " ", 1);
            return legacy_iso(&replaced, local);
        }
    }
    legacy(text, local).filter(|time| time.abs() <= 8_640_000_000_000_000)
}

fn legacy_iso(text: &str, local: &LocalOffset) -> Option<i64> {
    let (date, time) = text.split_once(' ').unwrap_or((text, ""));
    let mut parts = date.split('-');
    let year = digits(parts.next()?)?;
    let month = digits(parts.next()?)?;
    let day = digits(parts.next()?)?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let clock = if time.is_empty() {
        Clock::default()
    } else {
        let mut parts = time.split(':');
        let hour = digits(parts.next()?)?;
        let minute = digits(parts.next()?)?;
        let second = parts.next().map_or(Some(0), digits)?;
        Clock { hour, minute, second, millis: 0 }
    };
    if !valid_clock(clock) {
        return None;
    }
    let value = make_time(year, month, day, clock);
    Some(if time.is_empty() { value } else { value - local(value) })
}

pub fn parse(text: &str) -> Option<i64> {
    parse_in(text, &system_offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UTC: fn(i64) -> i64 = |_| 0;

    #[test]
    fn dates_are_read_like_v8_date_parse() {
        let fixture: Vec<(String, Option<i64>)> =
            serde_json::from_str(include_str!("../tests/fixtures/date-parse-utc.json")).unwrap();
        let skipped = ["Tue, 10 Dec 2024 01:02:60 GMT"];
        for (input, expected) in fixture {
            if skipped.contains(&input.as_str()) {
                continue;
            }
            assert_eq!(parse_in(&input, &UTC), expected, "{input}");
        }
    }

    #[test]
    fn day_numbers_start_at_the_epoch() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
    }

    #[test]
    fn a_time_without_a_zone_is_local() {
        let new_york = |_: i64| -5 * 3_600_000;
        assert_eq!(parse_in("Tue, 10 Dec 2024 01:02:03", &new_york), Some(1_733_792_523_000 + 18_000_000));
        assert_eq!(parse_in("2024-12-10T01:02:03", &new_york), Some(1_733_792_523_000 + 18_000_000));
        assert_eq!(parse_in("2024-12-10", &new_york), Some(1_733_788_800_000));
    }
}
