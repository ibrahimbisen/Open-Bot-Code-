use hmac::{Hmac, Mac};

pub const TWO_STEP_KEY_LIMIT: usize = 1024;

const BASE32: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const MINIMUM_KEY_CHARACTERS: usize = 16;
const DEFAULT_PERIOD: u64 = 30;
const DEFAULT_DIGITS: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    Sha1,
    Sha256,
    Sha512,
}

impl Algorithm {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "SHA1" => Some(Self::Sha1),
            "SHA256" => Some(Self::Sha256),
            "SHA512" => Some(Self::Sha512),
            _ => None,
        }
    }

    fn compact_name(self) -> &'static str {
        match self {
            Self::Sha1 => "SHA1",
            Self::Sha256 => "SHA256",
            Self::Sha512 => "SHA512",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwoStepKey {
    pub secret: Vec<u8>,
    pub algorithm: Algorithm,
    pub digits: u32,
    pub period: u64,
}

struct KeyParts {
    base32: String,
    algorithm: Algorithm,
    digits: u32,
    period: u64,
}

fn is_js_space_or_dash(c: char) -> bool {
    c == '-' || codebot_catalog::is_js_space(c)
}

fn clean_base32(text: &str) -> Option<String> {
    let stripped: String = text.chars().filter(|c| !is_js_space_or_dash(*c)).collect();
    let clean = stripped.trim_end_matches('=').to_uppercase();
    let valid = clean.len() >= MINIMUM_KEY_CHARACTERS && clean.bytes().all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b));
    valid.then_some(clean)
}

fn base32_bytes(clean: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(clean.len() * 5 / 8);
    let mut bits = 0u32;
    let mut value = 0u32;
    for c in clean.chars() {
        let index = BASE32.find(c).map_or(u32::MAX, |found| found as u32);
        value = ((value << 5) | index) & 0xfff;
        bits += 5;
        if bits >= 8 {
            bytes.push(((value >> (bits - 8)) & 0xff) as u8);
            bits -= 8;
        }
    }
    bytes.truncate(clean.len() * 5 / 8);
    bytes
}

fn integer_param(params: &[(String, String)], name: &str, fallback: u64, min: u64, max: u64) -> Option<u64> {
    let Some((_, raw)) = params.iter().find(|(key, _)| key == name) else {
        return Some(fallback);
    };
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: f64 = raw.parse().ok()?;
    (value >= min as f64 && value <= max as f64).then_some(value as u64)
}

fn url_host(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

fn key_parts(text: &str) -> Option<KeyParts> {
    let trimmed = codebot_catalog::skills::js_trim(text);
    let length = codebot_services::js_len(trimmed);
    if length == 0 || length > TWO_STEP_KEY_LIMIT {
        return None;
    }
    let is_link = trimmed.len() >= 10 && trimmed.is_char_boundary(10) && trimmed[..10].eq_ignore_ascii_case("otpauth://");
    if !is_link {
        let base32 = clean_base32(trimmed)?;
        return Some(KeyParts { base32, algorithm: Algorithm::Sha1, digits: DEFAULT_DIGITS, period: DEFAULT_PERIOD });
    }
    let url = url::Url::parse(trimmed).ok()?;
    if url_host(&url).to_lowercase() != "totp" {
        return None;
    }
    let params: Vec<(String, String)> = url.query_pairs().map(|(key, value)| (key.into_owned(), value.into_owned())).collect();
    let get = |name: &str| params.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
    let base32 = clean_base32(get("secret").unwrap_or(""));
    let algorithm = Algorithm::from_name(&get("algorithm").unwrap_or("SHA1").to_uppercase());
    let digits = integer_param(&params, "digits", u64::from(DEFAULT_DIGITS), 6, 8);
    let period = integer_param(&params, "period", DEFAULT_PERIOD, 10, 300);
    Some(KeyParts { base32: base32?, algorithm: algorithm?, digits: digits? as u32, period: period? })
}

pub fn parse_two_step_key(text: &str) -> Option<TwoStepKey> {
    key_parts(text).map(|parts| TwoStepKey {
        secret: base32_bytes(&parts.base32),
        algorithm: parts.algorithm,
        digits: parts.digits,
        period: parts.period,
    })
}

pub fn normalize_two_step_key(text: &str) -> Option<String> {
    let parts = key_parts(text)?;
    if parts.algorithm == Algorithm::Sha1 && parts.digits == DEFAULT_DIGITS && parts.period == DEFAULT_PERIOD {
        return Some(parts.base32);
    }
    Some(format!(
        "otpauth://totp/CodeBot?secret={}&algorithm={}&digits={}&period={}",
        parts.base32,
        parts.algorithm.compact_name(),
        parts.digits,
        parts.period
    ))
}

pub fn two_step_key_secret(text: &str) -> Option<String> {
    key_parts(text).map(|parts| parts.base32)
}

pub fn two_step_message(period: u64, at_ms: u64) -> [u8; 8] {
    let counter = (at_ms as f64 / 1000.0 / period as f64).floor() as u64;
    counter.to_be_bytes()
}

pub fn two_step_code_from_mac(mac: &[u8], digits: u32) -> String {
    let offset = usize::from(mac[mac.len() - 1] & 0x0f);
    let word = u32::from_be_bytes([mac[offset], mac[offset + 1], mac[offset + 2], mac[offset + 3]]) & 0x7fff_ffff;
    let code = u64::from(word) % 10u64.pow(digits);
    format!("{code:0>width$}", width = digits as usize)
}

fn mac_of<M: Mac + hmac::digest::KeyInit>(secret: &[u8], message: &[u8]) -> Vec<u8> {
    let mut mac = <M as hmac::digest::KeyInit>::new_from_slice(secret).expect("HMAC takes any key length");
    mac.update(message);
    mac.finalize().into_bytes().to_vec()
}

pub fn two_step_code(key: &TwoStepKey, at_ms: u64) -> String {
    let message = two_step_message(key.period, at_ms);
    let mac = match key.algorithm {
        Algorithm::Sha1 => mac_of::<Hmac<sha1::Sha1>>(&key.secret, &message),
        Algorithm::Sha256 => mac_of::<Hmac<sha2::Sha256>>(&key.secret, &message),
        Algorithm::Sha512 => mac_of::<Hmac<sha2::Sha512>>(&key.secret, &message),
    };
    two_step_code_from_mac(&mac, key.digits)
}

pub fn two_step_remaining_ms(period: u64, at_ms: u64) -> u64 {
    let period_ms = period * 1000;
    period_ms - (at_ms % period_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rfc_key(secret: &str, algorithm: Algorithm) -> TwoStepKey {
        TwoStepKey { secret: secret.as_bytes().to_vec(), algorithm, digits: 8, period: 30 }
    }

    #[test]
    fn codes_match_rfc_6238() {
        let sha1 = rfc_key("12345678901234567890", Algorithm::Sha1);
        let sha256 = rfc_key("12345678901234567890123456789012", Algorithm::Sha256);
        let sha512 = rfc_key("1234567890123456789012345678901234567890123456789012345678901234", Algorithm::Sha512);
        let cases = [
            (59u64, "94287082", "46119246", "90693936"),
            (1_111_111_109, "07081804", "68084774", "25091201"),
            (1_234_567_890, "89005924", "91819424", "93441116"),
            (20_000_000_000, "65353130", "77737706", "47863826"),
        ];
        for (seconds, one, two, five) in cases {
            assert_eq!(two_step_code(&sha1, seconds * 1000), one);
            assert_eq!(two_step_code(&sha256, seconds * 1000), two);
            assert_eq!(two_step_code(&sha512, seconds * 1000), five);
        }
    }

    #[test]
    fn keys_are_cleaned_and_normalized() {
        assert_eq!(normalize_two_step_key(" jbsw y3dp-ehpk 3pxp== ").as_deref(), Some("JBSWY3DPEHPK3PXP"));
        assert_eq!(normalize_two_step_key("JBSWY3DPEHPK3PX"), None);
        assert_eq!(normalize_two_step_key("JBSWY3DPEHPK3PX1"), None);
        assert_eq!(
            normalize_two_step_key("otpauth://totp/Site:me?secret=jbswy3dpehpk3pxp&issuer=Site").as_deref(),
            Some("JBSWY3DPEHPK3PXP")
        );
        assert_eq!(
            normalize_two_step_key("OTPAUTH://TOTP/x?secret=JBSWY3DPEHPK3PXP&algorithm=sha256&digits=8&period=60").as_deref(),
            Some("otpauth://totp/CodeBot?secret=JBSWY3DPEHPK3PXP&algorithm=SHA256&digits=8&period=60")
        );
        assert_eq!(normalize_two_step_key("otpauth://hotp/x?secret=JBSWY3DPEHPK3PXP"), None);
        assert_eq!(normalize_two_step_key("otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=9"), None);
        assert_eq!(normalize_two_step_key("otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=+30"), None);
        assert_eq!(normalize_two_step_key("otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&algorithm=MD5"), None);
        assert_eq!(two_step_key_secret("otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=7").as_deref(), Some("JBSWY3DPEHPK3PXP"));
        assert_eq!(two_step_remaining_ms(30, 59_000), 1_000);
    }

    #[test]
    fn base32_decodes_like_the_typescript_loop() {
        assert_eq!(base32_bytes("JBSWY3DPEHPK3PXP"), b"Hello!\xde\xad\xbe\xef".to_vec());
        assert_eq!(base32_bytes("MZXW6YTBOI").len(), 6);
    }
}
