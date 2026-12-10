use indexmap::IndexMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Integer(i128),
    Double(f64),
    Decimal { negative: bool, magnitude: u128, exponent: i64 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Number {
    pub source: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    String(String),
    Number(Number),
    Array(Vec<Json>),
    Object(IndexMap<String, Json>),
}

const INT64_MIN: i128 = i64::MIN as i128;
const INT64_MAX: i128 = i64::MAX as i128;
const UINT64_MAX: i128 = u64::MAX as i128;
const MAX_INTEGER_LENGTH: usize = 20;
const MAX_EXPONENT_LENGTH: usize = 4;
const DOUBLE_DIGITS: usize = 17;
const MAX_JSON_DEPTH: usize = 513;

fn read_number(source: &str, negative: bool, whole: &str, fraction: Option<&str>, exponent: Option<&str>) -> Option<Number> {
    let number = |kind| Some(Number { source: source.to_owned(), kind });
    if fraction.is_none() && exponent.is_none() {
        let value = if source.len() > MAX_INTEGER_LENGTH { None } else { source.parse::<i128>().ok() };
        if let Some(value) = value.filter(|value| (INT64_MIN..=UINT64_MAX).contains(value)) {
            return number(Kind::Integer(value));
        }
        return read_decimal(source, negative, whole, "", 0);
    }
    if exponent.is_some_and(|exponent| exponent.len() > MAX_EXPONENT_LENGTH) {
        return None;
    }
    let digits = if whole == "0" { 0 } else { whole.len() } + fraction.map_or(0, str::len);
    if digits > DOUBLE_DIGITS {
        let power = exponent.map_or(0, |exponent| exponent.parse::<i64>().unwrap_or(0));
        return read_decimal(source, negative, whole, fraction.unwrap_or(""), power);
    }
    let value: f64 = source.parse().ok()?;
    if value == f64::INFINITY {
        return None;
    }
    number(Kind::Double(value))
}

fn read_decimal(source: &str, negative: bool, whole: &str, fraction: &str, power: i64) -> Option<Number> {
    let mut mantissa: u128 = 0;
    let mut exponent = power;
    let mut full = false;
    let next = |mantissa: u128, digit: u8| mantissa.checked_mul(10).and_then(|value| value.checked_add(u128::from(digit - b'0')));
    for digit in whole.bytes() {
        let value = next(mantissa, digit);
        full = full || value.is_none();
        if full {
            exponent += 1;
        } else if let Some(value) = value {
            mantissa = value;
        }
    }
    for digit in fraction.bytes() {
        let value = next(mantissa, digit);
        full = full || value.is_none();
        let Some(value) = value.filter(|_| !full) else { break };
        mantissa = value;
        exponent -= 1;
    }
    if !(-128..=127).contains(&exponent) {
        return None;
    }
    let decimal = |negative: bool, magnitude: u128, exponent: i64| {
        Some(Number { source: source.to_owned(), kind: Kind::Decimal { negative, magnitude, exponent } })
    };
    if mantissa == 0 {
        return decimal(false, 0, 0);
    }
    while mantissa.is_multiple_of(10) {
        mantissa /= 10;
        exponent += 1;
    }
    decimal(negative, mantissa, exponent)
}

pub fn as_int64(number: &Number) -> Option<i128> {
    match &number.kind {
        Kind::Integer(value) => (*value <= INT64_MAX).then_some(*value),
        Kind::Double(value) => {
            if !value.is_finite() || value.fract() != 0.0 {
                return None;
            }
            let value = *value;
            (value >= INT64_MIN as f64 && value < 9_223_372_036_854_775_808.0).then_some(value as i128)
        }
        Kind::Decimal { negative, magnitude, exponent } => {
            let negative = *negative;
            let value: Option<u128> = if *exponent < 0 {
                Some(if -exponent > 38 { 0 } else { magnitude / 10u128.pow((-exponent) as u32) })
            } else {
                10u128.checked_pow(*exponent as u32).and_then(|scale| magnitude.checked_mul(scale))
            };
            let value = value.and_then(|value| i128::try_from(value).ok()).map(|value| if negative { -value } else { value })?;
            if !(INT64_MIN..=INT64_MAX).contains(&value) {
                return None;
            }
            let fits = if negative { *magnitude <= INT64_MIN.unsigned_abs() } else { *magnitude <= UINT64_MAX as u128 };
            (fits && as_double(number) == value as f64).then_some(value)
        }
    }
}

pub fn numbers_equal(left: &Number, right: &Number) -> bool {
    match (&left.kind, &right.kind) {
        (Kind::Integer(a), Kind::Integer(b)) => a == b,
        (
            Kind::Decimal { negative: p, magnitude: a, exponent: x },
            Kind::Decimal { negative: q, magnitude: b, exponent: y },
        ) => a == b && x == y && p == q,
        _ => as_double(left) == as_double(right),
    }
}

pub fn as_double(number: &Number) -> f64 {
    match &number.kind {
        Kind::Integer(value) => *value as f64,
        Kind::Double(value) => *value,
        Kind::Decimal { negative, magnitude, exponent } => {
            let mut value = 0.0f64;
            let mut shift: i32 = 112;
            while shift >= 0 {
                value = value * 65536.0 + ((magnitude >> shift) & 0xffff) as f64;
                shift -= 16;
            }
            let mut power = *exponent;
            while power < 0 {
                value /= 10.0;
                power += 1;
            }
            let mut power = *exponent;
            while power > 0 {
                value *= 10.0;
                power -= 1;
            }
            if *negative { -value } else { value }
        }
    }
}

pub fn number_text(number: &Number, precision: usize) -> String {
    match &number.kind {
        Kind::Integer(value) => value.to_string(),
        Kind::Double(value) => double_text(*value, precision),
        Kind::Decimal { negative, magnitude, exponent } => {
            let digits = magnitude.to_string();
            let sign = if *negative { "-" } else { "" };
            if *exponent >= 0 {
                return format!("{sign}{digits}{}", "0".repeat(*exponent as usize));
            }
            let width = (1 - exponent) as usize;
            let padded = format!("{digits:0>width$}");
            let cut = padded.len() - (-exponent) as usize;
            format!("{sign}{}.{}", &padded[..cut], &padded[cut..])
        }
    }
}

fn exact_digits(value: f64) -> (Vec<u8>, i32) {
    let text = format!("{value:.800e}");
    let (mantissa, power) = text.split_once('e').unwrap_or((&text, "0"));
    let digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).collect();
    (digits, power.parse().unwrap_or(0))
}

pub fn to_exponential(value: f64, fraction_digits: usize) -> (String, i32) {
    let (digits, mut power) = exact_digits(value);
    let keep = fraction_digits + 1;
    let mut head: Vec<u8> = digits.iter().copied().take(keep).collect();
    while head.len() < keep {
        head.push(b'0');
    }
    if digits.get(keep).is_some_and(|digit| *digit >= b'5') {
        let mut index = keep;
        loop {
            if index == 0 {
                head.insert(0, b'1');
                head.truncate(keep);
                power += 1;
                break;
            }
            index -= 1;
            if head[index] == b'9' {
                head[index] = b'0';
            } else {
                head[index] += 1;
                break;
            }
        }
    }
    (String::from_utf8(head).unwrap_or_default(), power)
}

fn rounded_digits(value: f64, precision: usize) -> (String, i32) {
    let (exact, power) = to_exponential(value, 100);
    let rest = exact.get(precision..).unwrap_or("");
    let is_tie = rest.starts_with('5') && rest[1..].bytes().all(|digit| digit == b'0');
    let last_digit = exact.as_bytes().get(precision.wrapping_sub(1)).map(|digit| digit - b'0');
    if is_tie && last_digit.is_some_and(|digit| digit % 2 == 0) {
        return (exact[..precision].to_owned(), power);
    }
    to_exponential(value, precision - 1)
}

pub fn double_text(value: f64, precision: usize) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    if value == 0.0 {
        return format!("{sign}0");
    }
    let (digits, exponent) = rounded_digits(value.abs(), precision);
    let trimmed = digits.trim_end_matches('0');
    if exponent < -4 || exponent >= precision as i32 {
        let fraction = &trimmed[1..];
        let dot = if fraction.is_empty() { String::new() } else { format!(".{fraction}") };
        let direction = if exponent < 0 { "-" } else { "+" };
        return format!("{sign}{}{dot}e{direction}{:02}", &trimmed[..1], exponent.unsigned_abs());
    }
    if exponent < 0 {
        return format!("{sign}0.{}{trimmed}", "0".repeat((-exponent - 1) as usize));
    }
    let size = (exponent + 1) as usize;
    let whole: String = format!("{:0<size$}", &trimmed[..trimmed.len().min(size)]);
    let fraction = trimmed.get(size..).unwrap_or("");
    if fraction.is_empty() { format!("{sign}{whole}") } else { format!("{sign}{whole}.{fraction}") }
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

fn escaped(letter: u8) -> Option<u16> {
    Some(match letter {
        b'"' => 0x22,
        b'\\' => 0x5c,
        b'/' => 0x2f,
        b'b' => 0x08,
        b'f' => 0x0c,
        b'n' => 0x0a,
        b'r' => 0x0d,
        b't' => 0x09,
        _ => return None,
    })
}

impl Reader<'_> {
    fn bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }

    fn space(&mut self) {
        while matches!(self.bytes().get(self.at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn skip(&mut self, token: &str) -> bool {
        self.space();
        if !self.text[self.at..].starts_with(token) {
            return false;
        }
        self.at += token.len();
        true
    }

    fn document(&mut self) -> Option<Json> {
        let value = self.value(0);
        self.space();
        if self.at == self.text.len() { value } else { None }
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if self.skip("{") {
            return self.object(depth + 1);
        }
        if self.skip("[") {
            return self.array(depth + 1);
        }
        if depth >= MAX_JSON_DEPTH {
            return None;
        }
        if self.skip("true") {
            return Some(Json::Bool(true));
        }
        if self.skip("false") {
            return Some(Json::Bool(false));
        }
        if self.skip("null") {
            return Some(Json::Null);
        }
        if self.bytes().get(self.at) == Some(&b'"') {
            return self.string().map(Json::String);
        }
        self.number().map(Json::Number)
    }

    fn number(&mut self) -> Option<Number> {
        let bytes = self.bytes();
        let start = self.at;
        let mut at = start;
        let negative = bytes.get(at) == Some(&b'-');
        if negative {
            at += 1;
        }
        let whole_start = at;
        match bytes.get(at) {
            Some(b'0') => at += 1,
            Some(b'1'..=b'9') => {
                while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                    at += 1;
                }
            }
            _ => return None,
        }
        let whole = &self.text[whole_start..at];
        let mut fraction = None;
        if bytes.get(at) == Some(&b'.') && bytes.get(at + 1).is_some_and(u8::is_ascii_digit) {
            let begin = at + 1;
            at = begin;
            while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            fraction = Some(&self.text[begin..at]);
        }
        let mut exponent = None;
        if matches!(bytes.get(at), Some(b'e' | b'E')) {
            let begin = at + 1;
            let mut end = begin;
            if matches!(bytes.get(end), Some(b'+' | b'-')) {
                end += 1;
            }
            if bytes.get(end).is_some_and(u8::is_ascii_digit) {
                while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1;
                }
                exponent = Some(&self.text[begin..end]);
                at = end;
            }
        }
        self.at = at;
        read_number(&self.text[start..at], negative, whole, fraction, exponent)
    }

    fn string(&mut self) -> Option<String> {
        if self.bytes().get(self.at) != Some(&b'"') {
            return None;
        }
        let mut units: Vec<u16> = Vec::new();
        let mut start = self.at + 1;
        let mut end = start;
        while end < self.text.len() {
            let code = self.bytes()[end];
            if code < 0x20 {
                return None;
            }
            if code == b'"' {
                units.extend(self.text[start..end].encode_utf16());
                self.at = end + 1;
                return String::from_utf16(&units).ok();
            }
            if code != b'\\' {
                end += 1;
                continue;
            }
            units.extend(self.text[start..end].encode_utf16());
            let letter = *self.bytes().get(end + 1)?;
            if letter == b'u' {
                let hex = self.text.get(end + 2..end + 6).filter(|hex| hex.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
                units.push(u16::from_str_radix(hex, 16).ok()?);
                start = end + 6;
            } else {
                units.push(escaped(letter)?);
                start = end + 2;
            }
            end = start;
        }
        None
    }

    fn object(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_JSON_DEPTH {
            return None;
        }
        let mut entries = IndexMap::new();
        while !self.skip("}") {
            let key = self.string()?;
            if !self.skip(":") {
                return None;
            }
            let value = self.value(depth)?;
            entries.entry(key).or_insert(value);
            if !self.skip(",") {
                return if self.skip("}") { Some(Json::Object(entries)) } else { None };
            }
        }
        Some(Json::Object(entries))
    }

    fn array(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_JSON_DEPTH {
            return None;
        }
        let mut elements = Vec::new();
        while !self.skip("]") {
            elements.push(self.value(depth)?);
            if !self.skip(",") {
                return if self.skip("]") { Some(Json::Array(elements)) } else { None };
            }
        }
        Some(Json::Array(elements))
    }
}

pub fn parse(text: &str) -> Option<Json> {
    let at = if text.starts_with('\u{feff}') { 3 } else { 0 };
    Reader { text, at }.document()
}
