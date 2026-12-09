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

/// JavaScript `+text` for the device part: decimal (and the other forms `Number` takes are not used by WhatsApp).
fn js_number(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(0);
    }
    trimmed.parse::<u32>().ok()
}

/// JavaScript `parseInt(text)` for small non-negative numbers: leading digits, `None` for `NaN`.
fn js_parse_int(text: &str) -> Option<u32> {
    let trimmed = text.trim_start();
    let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u64>().ok().map(|value| value.min(u32::MAX as u64) as u32)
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
}
