//! JIDs (`jid-utils.ts` of Baileys). Same parsing rules as the TypeScript, including its edge cases.

pub const S_WHATSAPP_NET: &str = "s.whatsapp.net";
pub const STATUS_BROADCAST: &str = "status@broadcast";

/// `WAJIDDomains`.
pub const DOMAIN_WHATSAPP: u32 = 0;
pub const DOMAIN_LID: u32 = 1;
pub const DOMAIN_HOSTED: u32 = 128;
pub const DOMAIN_HOSTED_LID: u32 = 129;

/// `FullJid`: the result of `jidDecode`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullJid {
    pub user: String,
    pub server: String,
    /// `domainType`; `None` stands for the `NaN` that `parseInt` gives for a non-number agent.
    pub domain_type: Option<u32>,
    /// `device`: `None` when the JID has no `:device` part. `Some(None)` is a device part that is not a
    /// number (`+"x"` is `NaN` in JavaScript).
    pub device: Option<Option<u32>>,
}

impl FullJid {
    /// The device number as the TypeScript code reads it (`device ?? 0`, `NaN` as 0).
    pub fn device_or_zero(&self) -> u32 {
        self.device.flatten().unwrap_or(0)
    }
}

/// JavaScript `+text` for the device part (`StringToNumber`: white space, sign, decimals with an exponent,
/// `0x`/`0o`/`0b`, `Infinity`). A device is a `u32` here: a value it cannot hold (negative, fractional, too large,
/// `NaN`) is `None`, which the encoder writes as 0.
fn js_number(text: &str) -> Option<u32> {
    let value = js_string_to_number(text);
    (value.is_finite() && value >= 0.0 && value.fract() == 0.0 && value <= u32::MAX as f64).then_some(value as u32)
}

/// JavaScript `StringToNumber` (`Number(text)`); `NaN` for text that is not a number.
fn js_string_to_number(text: &str) -> f64 {
    let trimmed = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if trimmed.is_empty() {
        return 0.0;
    }
    let radix = |prefix: &str, base: u32| -> Option<f64> {
        let digits = trimmed.strip_prefix(prefix).or_else(|| trimmed.strip_prefix(&prefix.to_uppercase()))?;
        if digits.is_empty() {
            return Some(f64::NAN);
        }
        digits.chars().try_fold(0.0f64, |acc, c| c.to_digit(base).map(|d| acc * base as f64 + d as f64)).or(Some(f64::NAN))
    };
    if let Some(value) = radix("0x", 16).or_else(|| radix("0o", 8)).or_else(|| radix("0b", 2)) {
        return value;
    }
    let (sign, unsigned) = match trimmed.as_bytes()[0] {
        b'-' => (-1.0, &trimmed[1..]),
        b'+' => (1.0, &trimmed[1..]),
        _ => (1.0, trimmed),
    };
    if unsigned == "Infinity" {
        return sign * f64::INFINITY;
    }
    // StrUnsignedDecimalLiteral: digits [. digits] [e [sign] digits], with a digit before or after the dot.
    let bytes = unsigned.as_bytes();
    let mut at = 0;
    let run = |at: &mut usize| {
        let start = *at;
        while *at < bytes.len() && bytes[*at].is_ascii_digit() {
            *at += 1;
        }
        *at - start
    };
    let mut mantissa = run(&mut at);
    if at < bytes.len() && bytes[at] == b'.' {
        at += 1;
        mantissa += run(&mut at);
    }
    if mantissa == 0 {
        return f64::NAN;
    }
    if at < bytes.len() && (bytes[at] == b'e' || bytes[at] == b'E') {
        at += 1;
        if at < bytes.len() && (bytes[at] == b'+' || bytes[at] == b'-') {
            at += 1;
        }
        if run(&mut at) == 0 {
            return f64::NAN;
        }
    }
    if at != bytes.len() {
        return f64::NAN;
    }
    unsigned.parse::<f64>().map_or(f64::NAN, |value| sign * value)
}

/// JavaScript `parseInt(text)`: white space, a sign, an optional `0x`, then the leading digits; `None` for `NaN`.
/// A domain type is a `u32` here, so a negative result is `None` and a larger one is held at `u32::MAX`.
fn js_parse_int(text: &str) -> Option<u32> {
    let trimmed = text.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let (negative, unsigned) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    let (radix, body) = match unsigned.get(..2) {
        Some("0x") | Some("0X") => (16, &unsigned[2..]),
        _ => (10, unsigned),
    };
    let digits: Vec<u32> = body.chars().map_while(|c| c.to_digit(radix)).collect();
    if digits.is_empty() {
        return None;
    }
    let value = digits.iter().fold(0u64, |acc, d| acc.saturating_mul(radix as u64).saturating_add(*d as u64));
    match (negative, value) {
        (true, 0) => Some(0),
        (true, _) => None,
        (false, value) => Some(value.min(u32::MAX as u64) as u32),
    }
}

/// `jidDecode`.
pub fn jid_decode(jid: &str) -> Option<FullJid> {
    let at = jid.find('@')?;
    let server = &jid[at + 1..];
    let combined = &jid[..at];
    let mut colon = combined.split(':');
    let user_agent = colon.next().unwrap_or("");
    let device = colon.next();
    let mut underscore = user_agent.split('_');
    let user = underscore.next().unwrap_or("");
    let agent = underscore.next();
    let domain_type = match server {
        "lid" => Some(DOMAIN_LID),
        "hosted" => Some(DOMAIN_HOSTED),
        "hosted.lid" => Some(DOMAIN_HOSTED_LID),
        _ => match agent {
            Some(agent) if !agent.is_empty() => js_parse_int(agent),
            _ => Some(DOMAIN_WHATSAPP),
        },
    };
    let device = match device {
        Some(text) if !text.is_empty() => Some(js_number(text)),
        _ => None,
    };
    Some(FullJid {
        user: user.to_string(),
        server: server.to_string(),
        domain_type,
        device,
    })
}

/// `jidEncode(user, server, device, agent)`. A device or agent of 0 is left out, as in the TypeScript.
pub fn jid_encode(user: &str, server: &str, device: Option<u32>, agent: Option<u32>) -> String {
    let mut out = String::with_capacity(user.len() + server.len() + 8);
    out.push_str(user);
    if let Some(agent) = agent.filter(|a| *a != 0) {
        out.push('_');
        out.push_str(&agent.to_string());
    }
    if let Some(device) = device.filter(|d| *d != 0) {
        out.push(':');
        out.push_str(&device.to_string());
    }
    out.push('@');
    out.push_str(server);
    out
}

/// `jidNormalizedUser`: `user@server` without agent and device; `c.us` becomes `s.whatsapp.net`.
pub fn jid_normalized_user(jid: &str) -> String {
    match jid_decode(jid) {
        None => String::new(),
        Some(decoded) => {
            let server = if decoded.server == "c.us" {
                S_WHATSAPP_NET
            } else {
                decoded.server.as_str()
            };
            jid_encode(&decoded.user, server, None, None)
        }
    }
}

pub fn are_jids_same_user(a: &str, b: &str) -> bool {
    match (jid_decode(a), jid_decode(b)) {
        (Some(a), Some(b)) => a.user == b.user,
        (None, None) => true,
        _ => false,
    }
}

/// `transferDevice(from, to)`: the device of `from` on the user of `to`.
pub fn transfer_device(from: &str, to: &str) -> String {
    let device = jid_decode(from).map(|d| d.device_or_zero()).unwrap_or(0);
    match jid_decode(to) {
        Some(to) => jid_encode(&to.user, &to.server, Some(device), None),
        None => to.to_string(),
    }
}

pub fn is_pn_user(jid: &str) -> bool {
    jid.ends_with("@s.whatsapp.net")
}
pub fn is_lid_user(jid: &str) -> bool {
    jid.ends_with("@lid")
}
pub fn is_hosted_pn_user(jid: &str) -> bool {
    jid.ends_with("@hosted")
}
pub fn is_hosted_lid_user(jid: &str) -> bool {
    jid.ends_with("@hosted.lid")
}
pub fn is_jid_group(jid: &str) -> bool {
    jid.ends_with("@g.us")
}
pub fn is_jid_broadcast(jid: &str) -> bool {
    jid.ends_with("@broadcast")
}
pub fn is_jid_status_broadcast(jid: &str) -> bool {
    jid == STATUS_BROADCAST
}
pub fn is_jid_newsletter(jid: &str) -> bool {
    jid.ends_with("@newsletter")
}
pub fn is_jid_meta_ai(jid: &str) -> bool {
    jid.ends_with("@bot")
}

/// The user part of a JID (`jidDecode(jid)?.user`).
pub fn user_of(jid: &str) -> Option<String> {
    jid_decode(jid).map(|d| d.user)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_like_baileys() {
        let d = jid_decode("123:4@s.whatsapp.net").unwrap();
        assert_eq!(d.user, "123");
        assert_eq!(d.device, Some(Some(4)));
        assert_eq!(d.domain_type, Some(0));
        let d = jid_decode("999_1:2@lid").unwrap();
        assert_eq!(d.user, "999");
        assert_eq!(d.domain_type, Some(1));
        let d = jid_decode("999_7@s.whatsapp.net").unwrap();
        assert_eq!(d.domain_type, Some(7));
        assert_eq!(d.device, None);
        assert!(jid_decode("nope").is_none());
        assert_eq!(jid_normalized_user("1:2@c.us"), "1@s.whatsapp.net");
        assert_eq!(jid_encode("1", "lid", Some(0), Some(0)), "1@lid");
        assert_eq!(jid_encode("1", "lid", Some(3), Some(1)), "1_1:3@lid");
        assert_eq!(transfer_device("1:5@s.whatsapp.net", "9@lid"), "9:5@lid");
    }

    #[test]
    fn reads_the_device_like_javascript_number() {
        for (text, want) in [
            ("7", Some(7)),
            (" 7\t", Some(7)),
            ("+7", Some(7)),
            ("7.0", Some(7)),
            ("1e2", Some(100)),
            ("0x10", Some(16)),
            ("0B11", Some(3)),
            ("0o17", Some(15)),
            (".5e1", Some(5)),
            ("", Some(0)),
            ("-0", Some(0)),
            ("x", None),
            ("1.5", None),
            ("-1", None),
            ("4294967297", None),
            ("Infinity", None),
            ("inf", None),
            ("1e", None),
            ("0x", None),
            ("1_0", None),
        ] {
            assert_eq!(js_number(text), want, "{text:?}");
        }
        for (text, want) in [("5", Some(5)), ("+5", Some(5)), (" 7x", Some(7)), ("0x1f", Some(31)), ("-0", Some(0)), ("-3", None), ("x", None), ("0x", None)] {
            assert_eq!(js_parse_int(text), want, "{text:?}");
        }
    }
}
