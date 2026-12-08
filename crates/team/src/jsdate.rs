//! `Date.parse(text)` as V8 does it (the ISO 8601 form first, then the legacy fallback parser), only to answer
//! "is the result NaN or a time value". Ported from V8's `dateparser-inl.h`. Texts that name no time zone are read as
//! UTC here (V8 reads them in the local zone): that only changes the result within hours of the +-8.64e15 ms limit.

const NONE: i32 = i32::MAX;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kw {
    Invalid,
    Month(i32),
    AmPm(i32),
    Zone(i32),
    TimeSep,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tok {
    Invalid,
    Unknown,
    White,
    Number { value: i32, length: usize },
    Symbol(char),
    End,
    Keyword { kind: Kw, length: usize },
}

impl Tok {
    fn is_fixed(&self, n: usize) -> bool {
        matches!(self, Tok::Number { length, .. } if *length == n)
    }
    fn number(&self) -> i32 {
        if let Tok::Number { value, .. } = self { *value } else { 0 }
    }
    fn is_sign(&self) -> bool {
        matches!(self, Tok::Symbol('+') | Tok::Symbol('-'))
    }
    fn sign(&self) -> i32 {
        if matches!(self, Tok::Symbol('-')) { -1 } else { 1 }
    }
    fn is_z(&self) -> bool {
        matches!(self, Tok::Keyword { kind: Kw::Zone(_), length: 1 })
    }
}

const TABLE: &[(&str, Kw)] = &[
    ("jan", Kw::Month(1)),
    ("feb", Kw::Month(2)),
    ("mar", Kw::Month(3)),
    ("apr", Kw::Month(4)),
    ("may", Kw::Month(5)),
    ("jun", Kw::Month(6)),
    ("jul", Kw::Month(7)),
    ("aug", Kw::Month(8)),
    ("sep", Kw::Month(9)),
    ("oct", Kw::Month(10)),
    ("nov", Kw::Month(11)),
    ("dec", Kw::Month(12)),
    ("am", Kw::AmPm(0)),
    ("pm", Kw::AmPm(12)),
    ("ut", Kw::Zone(0)),
    ("utc", Kw::Zone(0)),
    ("z", Kw::Zone(0)),
    ("gmt", Kw::Zone(0)),
    ("cdt", Kw::Zone(-5)),
    ("cst", Kw::Zone(-6)),
    ("edt", Kw::Zone(-4)),
    ("est", Kw::Zone(-5)),
    ("mdt", Kw::Zone(-6)),
    ("mst", Kw::Zone(-7)),
    ("pdt", Kw::Zone(-7)),
    ("pst", Kw::Zone(-8)),
    ("t", Kw::TimeSep),
];

fn lookup(word: &[u8], len: usize) -> Kw {
    let mut pre = [0u8; 3];
    for (slot, byte) in pre.iter_mut().zip(word.iter()) {
        *slot = *byte;
    }
    for (name, kind) in TABLE {
        let mut padded = [0u8; 3];
        for (slot, byte) in padded.iter_mut().zip(name.bytes()) {
            *slot = byte;
        }
        if padded == pre && (len <= 3 || matches!(kind, Kw::Month(_))) {
            return *kind;
        }
    }
    Kw::Invalid
}

fn is_space(c: u16) -> bool {
    matches!(c, 9..=13 | 32 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}

/// `IsWhiteSpaceChar`: white space without the line terminators (U+2028 and U+2029 start a word).
fn is_ws_char(c: u16) -> bool {
    is_space(c) && !matches!(c, 10 | 13 | 0x2028 | 0x2029)
}

struct Scanner {
    text: Vec<u16>,
    pos: usize,
    peeked: Tok,
}

impl Scanner {
    fn new(text: &str) -> Scanner {
        let mut s = Scanner { text: text.encode_utf16().collect(), pos: 0, peeked: Tok::End };
        s.peeked = s.scan();
        s
    }
    fn ch(&self) -> Option<u16> {
        self.text.get(self.pos).copied()
    }
    fn scan(&mut self) -> Tok {
        let start = self.pos;
        let Some(c) = self.ch() else { return Tok::End };
        if (b'0' as u16..=b'9' as u16).contains(&c) {
            let mut n: i32 = 0;
            while self.ch() == Some(b'0' as u16) {
                self.pos += 1;
            }
            let mut digits = 0;
            while let Some(d) = self.ch().filter(|d| (b'0' as u16..=b'9' as u16).contains(d)) {
                if digits < 9 {
                    n = n * 10 + (d - b'0' as u16) as i32;
                }
                digits += 1;
                self.pos += 1;
            }
            return Tok::Number { value: n, length: self.pos - start };
        }
        if let Some(symbol) = [':', '-', '+', '.', ')'].into_iter().find(|s| *s as u16 == c) {
            self.pos += 1;
            return Tok::Symbol(symbol);
        }
        if c >= b'A' as u16 && !is_ws_char(c) {
            let mut word = Vec::new();
            let mut length = 0;
            while let Some(w) = self.ch().filter(|w| *w >= b'A' as u16 && !is_ws_char(*w)) {
                if word.len() < 3 {
                    word.push(if (b'A' as u16..=b'Z' as u16).contains(&w) { (w + 32) as u8 } else if w < 128 { w as u8 } else { 0xff });
                }
                length += 1;
                self.pos += 1;
            }
            return Tok::Keyword { kind: lookup(&word, length), length };
        }
        if is_space(c) {
            self.pos += 1;
            return Tok::White;
        }
        if c == b'(' as u16 {
            let mut balance = 0;
            loop {
                match self.ch() {
                    Some(x) if x == b')' as u16 => balance -= 1,
                    Some(x) if x == b'(' as u16 => balance += 1,
                    _ => {}
                }
                self.pos += 1;
                if balance <= 0 || self.ch().is_none() {
                    break;
                }
            }
            return Tok::Unknown;
        }
        self.pos += 1;
        Tok::Unknown
    }
    fn peek(&self) -> Tok {
        self.peeked
    }
    fn next(&mut self) -> Tok {
        let current = self.peeked;
        self.peeked = self.scan();
        current
    }
    fn skip_symbol(&mut self, c: char) -> bool {
        if self.peeked == Tok::Symbol(c) {
            self.next();
            true
        } else {
            false
        }
    }
}

fn between(x: i32, lo: i32, hi: i32) -> bool {
    x >= lo && x <= hi
}

#[derive(Default)]
struct Day {
    comp: [i32; 3],
    index: usize,
    named_month: Option<i32>,
    iso: bool,
}

impl Day {
    fn add(&mut self, n: i32) -> bool {
        if self.index < 3 {
            self.comp[self.index] = n;
            self.index += 1;
            true
        } else {
            false
        }
    }
    fn write(&mut self) -> Option<(i64, i64, i64)> {
        if self.index < 1 {
            return None;
        }
        while self.index < 3 {
            self.comp[self.index] = 1;
            self.index += 1;
        }
        let c = self.comp;
        let is_day = |x: i32| between(x, 1, 31);
        let (mut year, month, day);
        match self.named_month {
            None => {
                if self.iso || !is_day(c[0]) {
                    year = c[0];
                    month = c[1];
                    day = c[2];
                } else {
                    month = c[0];
                    day = c[1];
                    year = c[2];
                }
            }
            Some(m) => {
                month = m;
                if !is_day(c[0]) {
                    year = c[0];
                    day = c[1];
                } else {
                    day = c[0];
                    year = c[1];
                }
            }
        }
        if !self.iso {
            if between(year, 0, 49) {
                year += 2000;
            } else if between(year, 50, 99) {
                year += 1900;
            }
        }
        if !between(month, 1, 12) || !is_day(day) {
            return None;
        }
        Some((year as i64, month as i64, day as i64))
    }
}

struct Time {
    comp: [i32; 4],
    index: usize,
    hour_offset: Option<i32>,
}

impl Time {
    fn expecting(&self, n: i32) -> bool {
        (self.index == 1 && between(n, 0, 59)) || (self.index == 2 && between(n, 0, 59)) || (self.index == 3 && between(n, 0, 999))
    }
    fn add(&mut self, n: i32) -> bool {
        if self.index < 4 {
            self.comp[self.index] = n;
            self.index += 1;
            true
        } else {
            false
        }
    }
    fn add_final(&mut self, n: i32) -> bool {
        if !self.add(n) {
            return false;
        }
        while self.index < 4 {
            self.comp[self.index] = 0;
            self.index += 1;
        }
        true
    }
    fn write(&mut self) -> Option<i64> {
        while self.index < 4 {
            self.comp[self.index] = 0;
            self.index += 1;
        }
        let [mut hour, minute, second, ms] = self.comp;
        if let Some(offset) = self.hour_offset {
            if !between(hour, 0, 12) {
                return None;
            }
            hour %= 12;
            hour += offset;
        }
        if !(between(hour, 0, 23) && between(minute, 0, 59) && between(second, 0, 59) && between(ms, 0, 999)) && (hour != 24 || minute != 0 || second != 0 || ms != 0) {
            return None;
        }
        Some(((hour as i64 * 60 + minute as i64) * 60 + second as i64) * 1000 + ms as i64)
    }
}

struct Zone {
    sign: i32,
    hour: i32,
    minute: i32,
}

impl Zone {
    fn set(&mut self, hours: i32) {
        self.sign = if hours < 0 { -1 } else { 1 };
        self.hour = hours * self.sign;
        self.minute = 0;
    }
    fn expecting(&self, n: i32) -> bool {
        self.hour != NONE && self.minute == NONE && between(n, 0, 59)
    }
    fn is_utc(&self) -> bool {
        self.hour == 0 && self.minute == 0
    }
    fn offset_ms(&self) -> i64 {
        if self.sign == NONE {
            return 0;
        }
        let hour = if self.hour == NONE { 0 } else { self.hour };
        let minute = if self.minute == NONE { 0 } else { self.minute };
        self.sign as i64 * (hour as i64 * 3600 + minute as i64 * 60) * 1000
    }
}

fn read_milliseconds(token: Tok) -> i32 {
    let Tok::Number { value, length } = token else { return 0 };
    let mut number = value;
    let mut length = length;
    if length < 3 {
        if length == 1 {
            number *= 100;
        } else if length == 2 {
            number *= 10;
        }
    } else if length > 3 {
        length = length.min(9);
        let mut factor = 1;
        loop {
            factor *= 10;
            length -= 1;
            if length <= 3 {
                break;
            }
        }
        number /= factor;
    }
    number
}

/// Days from 1970-01-01 to a proleptic Gregorian date (month 1..12).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468 + (day - 1)
}

/// The time value in milliseconds, or `None` for NaN.
pub fn parse(text: &str) -> Option<f64> {
    let mut s = Scanner::new(text);
    let mut day = Day::default();
    let mut time = Time { comp: [0; 4], index: 0, hour_offset: None };
    let mut tz = Zone { sign: NONE, hour: NONE, minute: NONE };
    let first = es5(&mut s, &mut day, &mut time, &mut tz);
    if first == Tok::Invalid {
        return None;
    }
    let mut has_number = day.index > 0;
    let mut token = first;
    while token != Tok::End {
        match token {
            Tok::Number { value: n, .. } => {
                has_number = true;
                if s.skip_symbol(':') {
                    if s.skip_symbol(':') {
                        if time.index != 0 {
                            return None;
                        }
                        time.add(n);
                        time.add(0);
                    } else {
                        if !time.add(n) {
                            return None;
                        }
                        if s.peek() == Tok::Symbol('.') {
                            s.next();
                        }
                    }
                } else if s.peek() == Tok::Symbol('.') && time.expecting(n) {
                    s.next();
                    time.add(n);
                    if !matches!(s.peek(), Tok::Number { .. }) {
                        return None;
                    }
                    let ms = read_milliseconds(s.next());
                    time.add_final(ms);
                } else if tz.expecting(n) {
                    tz.minute = n;
                } else if time.expecting(n) {
                    time.add_final(n);
                    let peek = s.peek();
                    if !(peek == Tok::End || peek == Tok::White || peek.is_z() || peek.is_sign()) {
                        return None;
                    }
                } else {
                    if !day.add(n) {
                        return None;
                    }
                    s.skip_symbol('-');
                }
            }
            Tok::Keyword { kind, .. } => match kind {
                Kw::AmPm(v) if time.index != 0 => time.hour_offset = Some(v),
                Kw::Month(v) => {
                    day.named_month = Some(v);
                    s.skip_symbol('-');
                }
                Kw::Zone(v) if has_number => tz.set(v),
                _ => {
                    if has_number {
                        return None;
                    }
                    if matches!(s.peek(), Tok::Number { .. }) {
                        return None;
                    }
                }
            },
            t if t.is_sign() && (tz.is_utc() || time.index != 0) => {
                tz.sign = t.sign();
                let (mut n, mut length) = (0, 0);
                if let Tok::Number { value, length: l } = s.peek() {
                    s.next();
                    n = value;
                    length = l;
                }
                has_number = true;
                if s.peek() == Tok::Symbol(':') {
                    tz.hour = n;
                    tz.minute = NONE;
                } else if length == 1 || length == 2 {
                    tz.hour = n;
                    tz.minute = 0;
                } else if length == 3 || length == 4 {
                    tz.hour = n / 100;
                    tz.minute = n % 100;
                } else {
                    return None;
                }
            }
            t if (t.is_sign() || t == Tok::Symbol(')')) && has_number => return None,
            _ => {}
        }
        token = s.next();
    }
    let (year, month, d) = day.write()?;
    let t = time.write()?;
    let ms = days_from_civil(year, month, d) as i128 * 86_400_000 + t as i128 - tz.offset_ms() as i128;
    (ms.abs() <= 8_640_000_000_000_000).then_some(ms as f64)
}

fn es5(s: &mut Scanner, day: &mut Day, time: &mut Time, tz: &mut Zone) -> Tok {
    if s.peek().is_sign() {
        let sign_token = s.next();
        if !s.peek().is_fixed(6) {
            return sign_token;
        }
        let year = s.next().number();
        if sign_token.sign() < 0 && year == 0 {
            return sign_token;
        }
        day.add(sign_token.sign() * year);
    } else if s.peek().is_fixed(4) {
        day.add(s.next().number());
    } else {
        return s.next();
    }
    if s.skip_symbol('-') {
        if !s.peek().is_fixed(2) || !between(s.peek().number(), 1, 12) {
            return s.next();
        }
        day.add(s.next().number());
        if s.skip_symbol('-') {
            if !s.peek().is_fixed(2) || !between(s.peek().number(), 1, 31) {
                return s.next();
            }
            day.add(s.next().number());
        }
    }
    if s.peek() != (Tok::Keyword { kind: Kw::TimeSep, length: 1 }) {
        if s.peek() != Tok::End {
            return s.next();
        }
    } else {
        s.next();
        if !s.peek().is_fixed(2) || !between(s.peek().number(), 0, 24) {
            return Tok::Invalid;
        }
        let hour_is_24 = s.peek().number() == 24;
        time.add(s.next().number());
        if !s.skip_symbol(':') {
            return Tok::Invalid;
        }
        if !s.peek().is_fixed(2) || !between(s.peek().number(), 0, 59) || (hour_is_24 && s.peek().number() > 0) {
            return Tok::Invalid;
        }
        time.add(s.next().number());
        if s.skip_symbol(':') {
            if !s.peek().is_fixed(2) || !between(s.peek().number(), 0, 59) || (hour_is_24 && s.peek().number() > 0) {
                return Tok::Invalid;
            }
            time.add(s.next().number());
            if s.skip_symbol('.') {
                if !matches!(s.peek(), Tok::Number { .. }) || (hour_is_24 && s.peek().number() > 0) {
                    return Tok::Invalid;
                }
                let ms = read_milliseconds(s.next());
                time.add(ms);
            }
        }
        if s.peek().is_z() {
            s.next();
            tz.set(0);
        } else if s.peek().is_sign() {
            tz.sign = s.next().sign();
            if s.peek().is_fixed(4) {
                let hourmin = s.next().number();
                let (hour, min) = (hourmin / 100, hourmin % 100);
                if !between(hour, 0, 23) || !between(min, 0, 59) {
                    return Tok::Invalid;
                }
                tz.hour = hour;
                tz.minute = min;
            } else {
                if !s.peek().is_fixed(2) || !between(s.peek().number(), 0, 23) {
                    return Tok::Invalid;
                }
                tz.hour = s.next().number();
                if !s.skip_symbol(':') {
                    return Tok::Invalid;
                }
                if !s.peek().is_fixed(2) || !between(s.peek().number(), 0, 59) {
                    return Tok::Invalid;
                }
                tz.minute = s.next().number();
            }
        }
        if s.peek() != Tok::End {
            return Tok::Invalid;
        }
    }
    if tz.hour == NONE && time.index == 0 {
        tz.set(0);
    }
    day.iso = true;
    Tok::End
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn common_forms() {
        assert_eq!(parse("2020-01-01"), Some(1_577_836_800_000.0));
        assert_eq!(parse("2020-01-01T00:00:00Z"), Some(1_577_836_800_000.0));
        assert!(parse("").is_none());
        assert!(parse("not a date").is_none());
        assert!(parse("2020-13-01").is_none());
        assert!(parse("Jan 5").is_some());
    }
}
