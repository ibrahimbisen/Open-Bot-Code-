//! Browser profile and proxy rules (ports of packages/contracts `ipc-browser-profiles.ts` and
//! `ipc-browser-proxies.ts`, `browser-state.ts` session keys, and `proxyRules` in browser-host.ts).
//! Persistence (SQLite tables `browser_profiles`, `browser_proxies`, `browser_profile_proxies`) belongs to
//! the database crate; this module has the rules and the mapping from a tab session to a Chrome
//! profile directory.
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const BROWSER_PROFILE_NAME_MAX: usize = 60;
pub const BROWSER_PROFILE_LIMIT: usize = 100;
pub const BROWSER_PROXY_LIMIT: usize = 50;
pub const BROWSER_PROXY_ADDRESS_MAX: usize = 2048;
pub const BROWSER_PROFILE_HUES: [u16; 8] = [215, 30, 150, 320, 55, 185, 245, 0];

fn is_hex32(v: &str) -> bool {
    v.len() == 32
        && v.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn is_browser_profile_id(v: &str) -> bool {
    is_hex32(v)
}
pub fn is_browser_proxy_id(v: &str) -> bool {
    is_hex32(v)
}

/// `browserProfileName`: trimmed, 1..=60 UTF-16 units.
pub fn browser_profile_name(v: &str) -> Option<String> {
    let name = v.trim_matches(crate::text::is_js_space);
    let n = crate::text::utf16_len(name);
    (n > 0 && n <= BROWSER_PROFILE_NAME_MAX).then(|| name.to_string())
}

/// `nextBrowserProfileHue`: the least used hue, earliest on ties.
pub fn next_browser_profile_hue(used: &[u16]) -> u16 {
    let count = |h: u16| used.iter().filter(|u| **u == h).count();
    BROWSER_PROFILE_HUES
        .iter()
        .fold(BROWSER_PROFILE_HUES[0], |best, &h| {
            if count(h) < count(best) { h } else { best }
        })
}

#[derive(Clone, Debug, PartialEq)]
pub enum TabSession {
    Agent { key: String },
    Profile { profile_id: String },
}

/// `agentBrowserSessionKey`: first 32 hex digits of SHA-256.
pub fn agent_browser_session_key(agent_id: &str) -> String {
    let d = Sha256::digest(agent_id.as_bytes());
    d.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// `browserTabPartition`
pub fn browser_tab_partition(s: &TabSession) -> String {
    match s {
        TabSession::Agent { key } => format!("codebot-browser-agent-{key}"),
        TabSession::Profile { profile_id } => format!("codebot-browser-profile-{profile_id}"),
    }
}

/// Chrome `--user-data-dir` of a session: one folder per partition under `root`. Keys are hex, so the
/// name is always a safe single path segment; anything else is refused.
pub fn profile_dir(root: &Path, s: &TabSession) -> Option<PathBuf> {
    let ok = match s {
        TabSession::Agent { key } => is_hex32(key),
        TabSession::Profile { profile_id } => is_hex32(profile_id),
    };
    ok.then(|| root.join(browser_tab_partition(s)))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProxyScheme {
    Socks5,
    Http,
    Https,
}
impl ProxyScheme {
    pub fn name(self) -> &'static str {
        match self {
            Self::Socks5 => "socks5",
            Self::Http => "http",
            Self::Https => "https",
        }
    }
    fn default_port(self) -> u32 {
        match self {
            Self::Socks5 => 1080,
            Self::Http => 80,
            Self::Https => 443,
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "socks5" => Some(Self::Socks5),
            "http" => Some(Self::Http),
            "https" => Some(Self::Https),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProxyAddress {
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u32,
    pub username: Option<String>,
    pub password: Option<String>,
}

fn proxy_host_ok(h: &str) -> bool {
    // Dotted labels of [A-Za-z0-9-] (1..63, no edge dash) or a bracketed IPv6 literal.
    if let Some(inner) = h.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
        return !inner.is_empty()
            && inner
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.');
    }
    !h.is_empty()
        && h.split('.').all(|l| {
            let b = l.as_bytes();
            !b.is_empty()
                && b.len() <= 63
                && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
                && b[0] != b'-'
                && b[b.len() - 1] != b'-'
        })
}

fn port_text_ok(p: &str) -> bool {
    !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit())
}

fn sign_in_part(v: &str) -> Option<String> {
    if v.is_empty() {
        return None;
    }
    Some(percent_decode(v).unwrap_or_else(|| v.to_string()))
}

fn percent_decode(v: &str) -> Option<String> {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn host_and_port(value: &str, port_required: bool) -> Option<(String, Option<String>)> {
    let text = value.strip_suffix('/').unwrap_or(value);
    let bracket = if text.starts_with('[') {
        text.find(']')
    } else {
        None
    };
    let colon = match bracket {
        None => text.rfind(':'),
        Some(b) => text[b..].find(':').map(|i| i + b),
    };
    if bracket.is_none() && text.find(':') != colon {
        return None;
    }
    match colon {
        None => (!port_required).then(|| (text.to_string(), None)),
        Some(c) => {
            let port = &text[c + 1..];
            port_text_ok(port).then(|| (text[..c].to_string(), Some(port.to_string())))
        }
    }
}

struct Parts {
    host: String,
    port: Option<String>,
    username: String,
    password: String,
}

fn address_parts(rest: &str, port_required: bool) -> Option<Parts> {
    let fields: Vec<&str> = if rest.starts_with('[') {
        vec![]
    } else {
        rest.split(':').collect()
    };
    if fields.len() >= 4 {
        let (host, port, username) = (fields[0], fields[1], fields[2]);
        if proxy_host_ok(host) && port_text_ok(port) && !username.contains('@') {
            return Some(Parts {
                host: host.into(),
                port: Some(port.into()),
                username: username.into(),
                password: fields[3..].join(":"),
            });
        }
    }
    let at = rest.rfind('@');
    let (host, port) = host_and_port(&rest[at.map_or(0, |a| a + 1)..], port_required)?;
    let sign_in = at.map_or("", |a| &rest[..a]);
    let (username, password) = match sign_in.find(':') {
        None => (sign_in, ""),
        Some(c) => (&sign_in[..c], &sign_in[c + 1..]),
    };
    Some(Parts {
        host,
        port,
        username: username.into(),
        password: password.into(),
    })
}

/// `parseBrowserProxyAddress`
pub fn parse_proxy_address(text: &str) -> Option<ProxyAddress> {
    let value = text.trim_matches(crate::text::is_js_space);
    if value.is_empty()
        || crate::text::utf16_len(value) > BROWSER_PROXY_ADDRESS_MAX
        || value.chars().any(crate::text::is_js_space)
    {
        return None;
    }
    // /^([A-Za-z][A-Za-z0-9+.-]*):\/\//
    let prefix_len = value.find("://").filter(|&i| {
        let p = &value[..i];
        p.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    let scheme_text = prefix_len.map_or("http".to_string(), |i| value[..i].to_ascii_lowercase());
    let scheme = ProxyScheme::parse(&scheme_text)?;
    let parts = address_parts(
        &value[prefix_len.map_or(0, |i| i + 3)..],
        prefix_len.is_none(),
    )?;
    let host = parts.host.to_lowercase();
    if !proxy_host_ok(&host) {
        return None;
    }
    let port: u32 = match &parts.port {
        None => scheme.default_port(),
        Some(p) => p.parse().ok()?,
    };
    if !(1..=65_535).contains(&port) {
        return None;
    }
    let username = sign_in_part(&parts.username);
    let password = sign_in_part(&parts.password);
    if username.is_none() && password.is_some() {
        return None;
    }
    if scheme == ProxyScheme::Socks5
        && [&username, &password]
            .iter()
            .any(|v| v.as_ref().is_some_and(|s| s.len() > 255))
    {
        return None;
    }
    Some(ProxyAddress {
        scheme,
        host,
        port,
        username,
        password,
    })
}

/// `encodeURIComponent`
fn uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `browserProxyAddressText`
pub fn proxy_address_text(
    scheme: ProxyScheme,
    host: &str,
    port: u32,
    username: Option<&str>,
) -> String {
    let user = username.map_or(String::new(), |u| format!("{}@", uri_component(u)));
    format!("{}://{user}{host}:{port}", scheme.name())
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProxyNameParts {
    pub id: String,
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u32,
    pub username: Option<String>,
}

/// `browserProxyName`: the shortest label that tells this proxy from others on the same host.
pub fn proxy_name(proxy: &ProxyNameParts, proxies: &[ProxyNameParts]) -> String {
    fn form(i: usize, p: &ProxyNameParts) -> String {
        let full = proxy_address_text(p.scheme, &p.host, p.port, p.username.as_deref());
        match i {
            0 => p.host.clone(),
            1 => format!("{}:{}", p.host, p.port),
            2 => full
                .split_once("://")
                .map_or(full.clone(), |x| x.1.to_string()),
            _ => full,
        }
    }
    let others: Vec<&ProxyNameParts> = proxies
        .iter()
        .filter(|o| o.id != proxy.id && o.host == proxy.host)
        .collect();
    let i = (0..4)
        .find(|&i| others.iter().all(|o| form(i, o) != form(i, proxy)))
        .unwrap_or(3);
    form(i, proxy)
}

/// A stored proxy as the browser host needs it.
#[derive(Clone, Debug, PartialEq)]
pub enum ProxyConnection {
    Address {
        proxy_id: String,
        address: ProxyAddress,
    },
    Computer {
        proxy_id: String,
        member_id: String,
    },
}

/// What to give Chrome for a proxy.
#[derive(Clone, Debug, PartialEq)]
pub enum ProxyPlan {
    /// `--proxy-server=<rules>`; `sign_in` is answered through `Fetch.authRequired`.
    Direct {
        rules: String,
        sign_in: Option<(String, String)>,
    },
    /// SOCKS5 with a user name, or a team computer: Chrome cannot sign in to SOCKS, so a local HTTP
    /// relay (`relay.rs`) carries the traffic; Chrome gets the relay's address and its own credentials.
    NeedsRelay,
}

/// `proxyRules` plus the TS rule: SOCKS5 with a user name and every team computer go through the relay.
pub fn proxy_plan(p: &ProxyConnection) -> ProxyPlan {
    match p {
        ProxyConnection::Computer { .. } => ProxyPlan::NeedsRelay,
        ProxyConnection::Address { address: a, .. } => {
            if a.scheme == ProxyScheme::Socks5 && a.username.is_some() {
                return ProxyPlan::NeedsRelay;
            }
            ProxyPlan::Direct {
                rules: format!("{}://{}:{}", a.scheme.name(), a.host, a.port),
                sign_in: a
                    .username
                    .clone()
                    .map(|u| (u, a.password.clone().unwrap_or_default())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_names_hues() {
        assert!(is_browser_profile_id(&"a".repeat(32)));
        assert!(!is_browser_profile_id(&"A".repeat(32)));
        assert_eq!(browser_profile_name("  Work  ").as_deref(), Some("Work"));
        assert_eq!(browser_profile_name(&"x".repeat(61)), None);
        assert_eq!(browser_profile_name("   "), None);
        assert_eq!(next_browser_profile_hue(&[]), 215);
        assert_eq!(next_browser_profile_hue(&[215, 215, 30]), 150);
        assert_eq!(next_browser_profile_hue(&BROWSER_PROFILE_HUES), 215);
    }

    #[test]
    fn session_keys_and_dirs() {
        let k = agent_browser_session_key("agent-1");
        assert_eq!(k.len(), 32);
        assert_eq!(k, agent_browser_session_key("agent-1"));
        let s = TabSession::Agent { key: k.clone() };
        assert_eq!(
            browser_tab_partition(&s),
            format!("codebot-browser-agent-{k}")
        );
        let root = Path::new("/r");
        assert_eq!(
            profile_dir(root, &s),
            Some(root.join(format!("codebot-browser-agent-{k}")))
        );
        assert_eq!(
            profile_dir(
                root,
                &TabSession::Profile {
                    profile_id: "../x".into()
                }
            ),
            None
        );
    }

    #[test]
    fn proxy_plans() {
        let mk = |s: &str| ProxyConnection::Address {
            proxy_id: "p".into(),
            address: parse_proxy_address(s).unwrap(),
        };
        assert_eq!(
            proxy_plan(&mk("socks5://h.test:1080")),
            ProxyPlan::Direct {
                rules: "socks5://h.test:1080".into(),
                sign_in: None
            }
        );
        assert_eq!(
            proxy_plan(&mk("socks5://u:p@h.test")),
            ProxyPlan::NeedsRelay
        );
        assert_eq!(
            proxy_plan(&mk("http://u:p@h.test:3128")),
            ProxyPlan::Direct {
                rules: "http://h.test:3128".into(),
                sign_in: Some(("u".into(), "p".into()))
            }
        );
        assert_eq!(
            proxy_plan(&ProxyConnection::Computer {
                proxy_id: "c".into(),
                member_id: "m".into()
            }),
            ProxyPlan::NeedsRelay
        );
    }
}
