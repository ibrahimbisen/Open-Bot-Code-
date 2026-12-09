//! The bearer token velmd checks on every board request. A new one for every start, from the OS random source, given
//! to velmd only through its environment (`VELMD_TOKEN`), never on the command line (an argument is visible to every
//! account on the computer).
use std::borrow::Cow;

/// Token bytes. 32 bytes = 256 bits, written as 64 lower-case hex characters (safe in a header and in a query string).
const TOKEN_BYTES: usize = 32;

/// What a log line shows instead of the token.
pub const REDACTED: &str = "[velm token]";

/// A new random token.
pub fn new_token() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes)?;
    Ok(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

/// `line` with every copy of `token` replaced, for logs and error texts.
pub fn redact<'a>(line: &'a str, token: &str) -> Cow<'a, str> {
    if token.is_empty() || !line.contains(token) {
        Cow::Borrowed(line)
    } else {
        Cow::Owned(line.replace(token, REDACTED))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_64_hex_characters_and_new_each_time() {
        let a = new_token().unwrap();
        let b = new_token().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(a, b);
    }

    #[test]
    fn hex_writes_each_byte_as_two_digits() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
    }

    #[test]
    fn the_token_never_reaches_a_log_line() {
        let token = "abc123";
        assert_eq!(
            redact("GET /x?token=abc123 and abc123", token),
            "GET /x?token=[velm token] and [velm token]"
        );
        assert!(matches!(redact("nothing here", token), Cow::Borrowed(_)));
        assert_eq!(redact("abc", ""), "abc");
    }
}
