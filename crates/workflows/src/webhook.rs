//! Webhook delivery checks. Port of `src/main/webhook-security.ts` and the patterns of
//! `packages/contracts/src/signal-protocol/webhook-route.ts`.
//!
//! Two signature formats: the native one (`sha256=<hex>` over `timestamp.deliveryId.body`) and Standard Webhooks
//! (`v1,<base64>` entries over `deliveryId.timestamp.body`, secret as text or as `whsec_<base64>` key bytes).
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;

pub const BODY_BYTES_LIMIT: usize = 64 * 1024;
pub const MAX_CLOCK_SKEW_SECONDS: i64 = 5 * 60;
pub const ROUTES_LIMIT: usize = 64;
const SHA256_BYTES: usize = 32;
const STANDARD_MIN_KEY_BYTES: usize = 16;
const NATIVE_PREFIX: &str = "sha256=";
const STANDARD_VERSION: &str = "v1,";
const STANDARD_SECRET_PREFIX: &str = "whsec_";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebhookError {
    BodyTooLarge,
    InvalidTimestamp,
    StaleTimestamp,
    InvalidDeliveryId,
    InvalidSignature,
}

impl WebhookError {
    /// The `code` of the TS `WebhookSecurityError`.
    pub fn code(self) -> &'static str {
        match self {
            Self::BodyTooLarge => "body_too_large",
            Self::InvalidTimestamp => "invalid_timestamp",
            Self::StaleTimestamp => "stale_timestamp",
            Self::InvalidDeliveryId => "invalid_delivery_id",
            Self::InvalidSignature => "invalid_signature",
        }
    }
}

impl std::fmt::Display for WebhookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}
impl std::error::Error for WebhookError {}

pub struct Delivery<'a> {
    pub timestamp: &'a str,
    pub delivery_id: &'a str,
    pub body: &'a [u8],
    pub now_ms: i64,
}

/// `/^[A-Za-z0-9_-]{1,128}$/`
pub fn is_route_id(value: &str) -> bool {
    (1..=128).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `/^[0-9]{1,12}$/`
pub fn is_timestamp(value: &str) -> bool {
    (1..=12).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
}

/// `/^[A-Za-z0-9][A-Za-z0-9._:-]{0,255}$/`
pub fn is_delivery_id(value: &str) -> bool {
    let b = value.as_bytes();
    (1..=256).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b[1..].iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-'))
}

/// `/^sha256=[0-9a-f]{64}$/i`
pub fn is_native_signature(value: &str) -> bool {
    value.strip_prefix(NATIVE_PREFIX).is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `/^[a-z0-9]{1,8},[A-Za-z0-9+/=]{1,128}(?: [a-z0-9]{1,8},[A-Za-z0-9+/=]{1,128}){0,7}$/`
pub fn is_standard_signature(value: &str) -> bool {
    let entries: Vec<&str> = value.split(' ').collect();
    if entries.is_empty() || entries.len() > 8 {
        return false;
    }
    entries.iter().all(|entry| {
        let Some((version, data)) = entry.split_once(',') else { return false };
        (1..=8).contains(&version.len())
            && version.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && (1..=128).contains(&data.len())
            && data.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    })
}

fn check_delivery(input: &Delivery<'_>) -> Result<(), WebhookError> {
    if input.body.len() > BODY_BYTES_LIMIT {
        return Err(WebhookError::BodyTooLarge);
    }
    if !is_timestamp(input.timestamp) {
        return Err(WebhookError::InvalidTimestamp);
    }
    let seconds: i64 = input.timestamp.parse().map_err(|_| WebhookError::InvalidTimestamp)?;
    if (seconds * 1000 - input.now_ms).abs() > MAX_CLOCK_SKEW_SECONDS * 1000 {
        return Err(WebhookError::StaleTimestamp);
    }
    if !is_delivery_id(input.delivery_id) {
        return Err(WebhookError::InvalidDeliveryId);
    }
    Ok(())
}

type HmacSha256 = Hmac<Sha256>;

fn mac_for(key: &[u8], parts: &[&[u8]]) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes any key length");
    for part in parts {
        mac.update(part);
    }
    mac
}

/// `signWebhookBody`: `sha256=<hex>`.
pub fn sign(secret: &str, timestamp: &str, delivery_id: &str, body: &[u8]) -> String {
    let prefix = format!("{timestamp}.{delivery_id}.");
    let digest = mac_for(secret.as_bytes(), &[prefix.as_bytes(), body]).finalize().into_bytes();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{NATIVE_PREFIX}{hex}")
}

fn from_hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).filter_map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()).collect()
}

/// `verifyWebhookSignature`.
pub fn verify_native(secret: &str, input: &Delivery<'_>, signature: &str) -> Result<(), WebhookError> {
    check_delivery(input)?;
    if !is_native_signature(signature) {
        return Err(WebhookError::InvalidSignature);
    }
    let supplied = from_hex(&signature[NATIVE_PREFIX.len()..]);
    let prefix = format!("{}.{}.", input.timestamp, input.delivery_id);
    // `verify_slice` compares in constant time.
    mac_for(secret.as_bytes(), &[prefix.as_bytes(), input.body]).verify_slice(&supplied).map_err(|_| WebhookError::InvalidSignature)
}

/// Node `Buffer.from(text, "base64" | "base64url")` for text that only has alphabet characters: both alphabets
/// are accepted, decoding stops at the first `=`, and a dangling single character is dropped.
fn lenient_base64(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

fn standard_keys(secret: &str) -> Vec<Vec<u8>> {
    let mut keys = vec![secret.as_bytes().to_vec()];
    if let Some(encoded) = secret.strip_prefix(STANDARD_SECRET_PREFIX) {
        let standard = base64::engine::general_purpose::STANDARD;
        let url = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let decoded = lenient_base64(encoded);
        if decoded.len() >= STANDARD_MIN_KEY_BYTES && standard.encode(&decoded) == encoded {
            keys.push(decoded.clone());
        }
        if decoded.len() >= STANDARD_MIN_KEY_BYTES && url.encode(&decoded) == encoded {
            keys.push(decoded);
        }
    }
    keys
}

/// `verifyStandardWebhookSignature`.
pub fn verify_standard(secret: &str, input: &Delivery<'_>, signature: &str) -> Result<(), WebhookError> {
    check_delivery(input)?;
    if !is_standard_signature(signature) {
        return Err(WebhookError::InvalidSignature);
    }
    let supplied: Vec<Vec<u8>> = signature
        .split(' ')
        .filter_map(|entry| entry.strip_prefix(STANDARD_VERSION))
        .map(lenient_base64)
        .filter(|value| value.len() == SHA256_BYTES)
        .collect();
    let prefix = format!("{}.{}.", input.delivery_id, input.timestamp);
    for key in standard_keys(secret) {
        for value in &supplied {
            if mac_for(&key, &[prefix.as_bytes(), input.body]).verify_slice(value).is_ok() {
                return Ok(());
            }
        }
    }
    Err(WebhookError::InvalidSignature)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delivery<'a>(timestamp: &'a str, body: &'a [u8]) -> Delivery<'a> {
        Delivery { timestamp, delivery_id: "d-1", body, now_ms: 1_700_000_000_000 }
    }

    #[test]
    fn native_round_trip_and_failures() {
        let input = delivery("1700000000", b"{}");
        let signature = sign("s3cret", input.timestamp, input.delivery_id, input.body);
        assert!(verify_native("s3cret", &input, &signature).is_ok());
        assert_eq!(verify_native("other", &input, &signature), Err(WebhookError::InvalidSignature));
        assert_eq!(verify_native("s3cret", &delivery("1700001000", b"{}"), &signature), Err(WebhookError::StaleTimestamp));
        assert_eq!(verify_native("s3cret", &delivery("abc", b"{}"), &signature), Err(WebhookError::InvalidTimestamp));
        let big = vec![0u8; BODY_BYTES_LIMIT + 1];
        assert_eq!(verify_native("s3cret", &delivery("1700000000", &big), &signature), Err(WebhookError::BodyTooLarge));
    }

    #[test]
    fn standard_webhooks_with_whsec_key() {
        let key = [7u8; 24];
        let secret = format!("whsec_{}", base64::engine::general_purpose::STANDARD.encode(key));
        let input = delivery("1700000000", b"hello");
        let mac = mac_for(&key, &[b"d-1.1700000000.", b"hello"]).finalize().into_bytes();
        let signature = format!("v1,{}", base64::engine::general_purpose::STANDARD.encode(mac));
        assert!(verify_standard(&secret, &input, &signature).is_ok());
        assert_eq!(verify_standard("whsec_nope", &input, &signature), Err(WebhookError::InvalidSignature));
    }
}
