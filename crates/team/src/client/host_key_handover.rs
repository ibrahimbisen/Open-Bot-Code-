//! `host-key-handover.ts` (and `hostKeyHandoverStatement` of `@codebot/contracts/host-key-handover`): a host that
//! changes its key signs the change with the old and the new key; a client that trusted the old key follows the chain
//! to the advertised key. `verify_host_key_signature` is `verifyHostKeySignature` of
//! `src/main/remote-server-host-directory.ts` (`node:crypto` `verify(null, ...)`).

use base64::Engine as _;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::js::stringify;

/// `HostKeyHandover`. `issued_at` is a safe integer of milliseconds once decoded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyHandover {
    pub host_id: String,
    pub issued_at: f64,
    pub previous_public_key: String,
    pub public_key: String,
    pub previous_signature: String,
    pub signature: String,
}

/// `hostKeyHandoverStatement(handover)`: the signed text,
/// `JSON.stringify(["codebot-host-key-handover-v1", hostId, issuedAt, previousPublicKey, publicKey])`.
pub fn host_key_handover_statement(handover: &HostKeyHandover) -> String {
    statement(&handover.host_id, handover.issued_at, &handover.previous_public_key, &handover.public_key)
}

/// The statement from its parts (the host signs with it: `store::account::host_key_handover_statement`).
pub fn statement(host_id: &str, issued_at: f64, previous_public_key: &str, public_key: &str) -> String {
    let issued_at = serde_json::Number::from_f64(issued_at).map_or(Value::Null, Value::Number);
    stringify(&json!(["codebot-host-key-handover-v1", host_id, issued_at, previous_public_key, public_key]))
}

/// `remoteHostFingerprint(publicKey)`: the SHA-256 of the PEM text, base64url.
pub fn remote_host_fingerprint(public_key: &str) -> String {
    crate::store::fingerprint(public_key)
}

/// The SPKI prefix of an Ed25519 public key (RFC 8410).
const ED25519_SPKI_PREFIX: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];

/// `Buffer.from(text, "base64url")`: both alphabets, padding ignored, stops at the first other character, and the
/// unused bits of the last character are ignored.
fn node_base64url(text: &str) -> Vec<u8> {
    let cleaned: String = text
        .chars()
        .filter(|character| !character.is_ascii_whitespace() && *character != '=')
        .map(|character| match character {
            '+' => '-',
            '/' => '_',
            other => other,
        })
        .take_while(|character| character.is_ascii_alphanumeric() || *character == '-' || *character == '_')
        .collect();
    let usable = if cleaned.len() % 4 == 1 { &cleaned[..cleaned.len() - 1] } else { &cleaned[..] };
    let engine = GeneralPurpose::new(
        &URL_SAFE,
        GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    engine.decode(usable).unwrap_or_default()
}

/// The 32 key bytes of an Ed25519 public key in PEM (`-----BEGIN PUBLIC KEY-----`, SPKI).
fn ed25519_public_key(pem: &str) -> Option<[u8; 32]> {
    let begin = pem.find("-----BEGIN PUBLIC KEY-----")?;
    let rest = &pem[begin + "-----BEGIN PUBLIC KEY-----".len()..];
    let end = rest.find("-----END PUBLIC KEY-----")?;
    let body: String = rest[..end].chars().filter(|character| !character.is_ascii_whitespace()).collect();
    let der = base64::engine::general_purpose::STANDARD.decode(body).ok()?;
    let key = der.strip_prefix(&ED25519_SPKI_PREFIX[..])?;
    key.try_into().ok()
}

/// `verifyHostKeySignature(signature, message, publicKeyPem)`: an Ed25519 signature (base64url) of `message` by the
/// key. Any other key type, or text that is not a key, does not verify.
pub fn verify_host_key_signature(signature: &str, message: &[u8], public_key_pem: &str) -> bool {
    let Some(key) = ed25519_public_key(public_key_pem) else { return false };
    let signature = node_base64url(signature);
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key).verify(message, &signature).is_ok()
}

fn signed_by_both(handover: &HostKeyHandover, verify: &mut impl FnMut(&str, &[u8], &str) -> bool) -> bool {
    let statement = host_key_handover_statement(handover);
    verify(&handover.previous_signature, statement.as_bytes(), &handover.previous_public_key)
        && verify(&handover.signature, statement.as_bytes(), &handover.public_key)
}

/// `followHostKeyHandovers(input)`: whether the handovers, in their order, lead from the trusted fingerprint to the
/// advertised key, each signed by both keys. A handover with a bad signature on the path stops with `false`.
pub fn follow_host_key_handovers(
    host_id: &str,
    trusted_fingerprint: &str,
    advertised_public_key: &str,
    handovers: &[HostKeyHandover],
    mut verify: impl FnMut(&str, &[u8], &str) -> bool,
) -> bool {
    let target = remote_host_fingerprint(advertised_public_key);
    let mut current = trusted_fingerprint.to_string();
    for handover in handovers {
        if current == target {
            break;
        }
        if handover.host_id != host_id || remote_host_fingerprint(&handover.previous_public_key) != current {
            continue;
        }
        if !signed_by_both(handover, &mut verify) {
            return false;
        }
        current = remote_host_fingerprint(&handover.public_key);
    }
    current == target
}

/// `hostKeyChangedAt(input)`: `issuedAt` of the last handover of this host to `public_key`, when both keys signed it.
pub fn host_key_changed_at(
    host_id: &str,
    public_key: &str,
    handovers: &[HostKeyHandover],
    mut verify: impl FnMut(&str, &[u8], &str) -> bool,
) -> Option<f64> {
    let target = remote_host_fingerprint(public_key);
    let handover = handovers
        .iter()
        .rev()
        .find(|step| step.host_id == host_id && remote_host_fingerprint(&step.public_key) == target)?;
    signed_by_both(handover, &mut verify).then_some(handover.issued_at)
}
