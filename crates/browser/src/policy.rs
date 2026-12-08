//! Port of the pure rules of src/backend/browser-policy.ts (URL normalising, allowed URLs and
//! permissions, diagnostic URLs). The header and language parts of that file depend on Electron
//! (`app`, `process.versions`) and stay with the shell.
use crate::{Res, err, text::utf16_len};
use url::Url;

pub const BROWSER_URL_LIMIT: usize = 8_192;

fn is_scheme_start(value: &str) -> bool {
    // /^[a-z][a-z0-9+.-]*:/i
    let mut chars = value.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    for c in chars {
        if c == ':' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || "+.-".contains(c)) {
            return false;
        }
    }
    false
}

/// `normalizeBrowserUrl`: trim, add `https://` when there is no scheme, accept http(s) only.
pub fn normalize_browser_url(input: &str) -> Res<String> {
    let value = input.trim_matches(crate::text::is_js_space);
    if value.is_empty() {
        return err("A browser URL is required.");
    }
    if utf16_len(value) > BROWSER_URL_LIMIT {
        return err("The browser URL is too long.");
    }
    let with_scheme = if is_scheme_start(value) {
        value.to_string()
    } else {
        format!("https://{value}")
    };
    let url = Url::parse(&with_scheme).map_err(|_| "Invalid URL")?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return err("Only HTTP(S) browser URLs are allowed.");
    }
    Ok(url.to_string())
}

/// `isPersistableBrowserUrl`
pub fn is_persistable_browser_url(value: &str) -> bool {
    Url::parse(value).is_ok_and(|u| u.scheme() == "http" || u.scheme() == "https")
}

/// `isAllowedMainUrl`
pub fn is_allowed_main_url(value: &str) -> bool {
    value == "about:blank" || is_persistable_browser_url(value)
}

/// `isAllowedBrowserPermission`
pub fn is_allowed_browser_permission(permission: &str) -> bool {
    permission == "clipboard-sanitized-write" || permission == "storage-access"
}

/// `logUrlHost`
pub fn log_url_host(value: &str) -> Option<String> {
    Url::parse(value)
        .ok()
        .and_then(|u| u.host_str().map(String::from))
}

/// `diagnosticUrl`: no credentials, query or fragment, at most 8192 UTF-16 units.
pub fn diagnostic_url(value: &str) -> Option<String> {
    let mut u = Url::parse(value).ok()?;
    let _ = u.set_username("");
    let _ = u.set_password(None);
    u.set_query(None);
    u.set_fragment(None);
    Some(crate::text::slice16(u.as_str(), BROWSER_URL_LIMIT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_like_ts() {
        assert_eq!(
            normalize_browser_url(" example.com ").unwrap(),
            "https://example.com/"
        );
        assert_eq!(
            normalize_browser_url("http://a.test/x?y=1#z").unwrap(),
            "http://a.test/x?y=1#z"
        );
        assert_eq!(
            normalize_browser_url("HTTPS://A.Test").unwrap(),
            "https://a.test/"
        );
        assert_eq!(
            normalize_browser_url("").unwrap_err().to_string(),
            "A browser URL is required."
        );
        assert_eq!(
            normalize_browser_url("file:///etc/passwd")
                .unwrap_err()
                .to_string(),
            "Only HTTP(S) browser URLs are allowed."
        );
        assert_eq!(
            normalize_browser_url("localhost:3000")
                .unwrap_err()
                .to_string(),
            "Only HTTP(S) browser URLs are allowed."
        );
        assert_eq!(
            normalize_browser_url(&"a".repeat(8_193))
                .unwrap_err()
                .to_string(),
            "The browser URL is too long."
        );
        assert_eq!(
            normalize_browser_url("javascript:alert(1)")
                .unwrap_err()
                .to_string(),
            "Only HTTP(S) browser URLs are allowed."
        );
    }

    #[test]
    fn allowed_urls_and_permissions() {
        assert!(is_allowed_main_url("about:blank"));
        assert!(is_allowed_main_url("https://x.test"));
        assert!(!is_allowed_main_url("file:///x"));
        assert!(!is_allowed_main_url("not a url"));
        assert!(is_allowed_browser_permission("storage-access"));
        assert!(!is_allowed_browser_permission("geolocation"));
    }

    #[test]
    fn diagnostics_drop_secrets() {
        assert_eq!(
            diagnostic_url("https://u:p@h.test:8443/a/b?token=1#frag").unwrap(),
            "https://h.test:8443/a/b"
        );
        assert_eq!(diagnostic_url("nope"), None);
        assert_eq!(log_url_host("https://H.test/x").as_deref(), Some("h.test"));
    }
}
