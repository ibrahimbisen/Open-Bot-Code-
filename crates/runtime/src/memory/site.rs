//! `normalizeMemorySite` and `normalizeMemoryText` of `memory-store.ts`.

use crate::js_text::{js_trim, utf16_len};

pub const MEMORY_SITE_MAX_LENGTH: usize = 253;

/// `normalizeMemoryText`: the identity in the TypeScript.
pub fn normalize_memory_text(value: &str) -> &str {
    value
}

/// `/^[a-z][a-z0-9+.-]*:\/\//iu`.
fn has_scheme(text: &str) -> bool {
    let mut chars = text.char_indices();
    match chars.next() {
        Some((_, c)) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    for (i, c) in chars {
        if c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-') {
            continue;
        }
        return text[i..].starts_with("://");
    }
    false
}

/// `normalizeMemorySite(value)`: the lower-case host without a trailing dot and a leading `www.`, or `None`.
pub fn normalize_memory_site(value: &str) -> Option<String> {
    let trimmed = js_trim(value);
    if trimmed.is_empty() || utf16_len(trimmed) > 2048 {
        return None;
    }
    let text = if has_scheme(trimmed) {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let url = url::Url::parse(&text).ok()?;
    let host = url.host_str()?.to_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host);
    let site = host.strip_prefix("www.").unwrap_or(host);
    (!site.is_empty() && utf16_len(site) <= MEMORY_SITE_MAX_LENGTH).then(|| site.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_urls() {
        assert_eq!(
            normalize_memory_site("GitHub.com").as_deref(),
            Some("github.com")
        );
        assert_eq!(
            normalize_memory_site("https://www.Example.org/path?q=1").as_deref(),
            Some("example.org")
        );
        assert_eq!(
            normalize_memory_site("  docs.rs. ").as_deref(),
            Some("docs.rs")
        );
        assert_eq!(normalize_memory_site(""), None);
        assert_eq!(normalize_memory_site("not a host!!"), None);
        assert_eq!(
            normalize_memory_site("ftp://files.example.com/a").as_deref(),
            Some("files.example.com")
        );
    }
}
