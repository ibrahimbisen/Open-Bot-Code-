//! The host grants of packages/contracts/src/host-grant.ts: a value sealed to this host's P-256 key.
//!
//! Sealing: an ephemeral P-256 key agrees with the host's public key (ECDH, the 32-byte x coordinate); HKDF-SHA256
//! with the ephemeral public key (65 raw bytes) as salt and the kind's `info` gives an AES-256-GCM key; the value's
//! JSON is encrypted with a random 12-byte IV and the nonce text as additional data. The envelope is
//! `base64url(JSON.stringify({ v, epk, iv, ct }))`, every part base64url without padding.
//!
//! Used by the Slack and Discord installs (`slack-workspace-grant.ts`, `discord-guild-grant.ts`) and the ingress
//! queue (`signal-protocol/ingress-queue.ts`).
use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::agreement::{ECDH_P256, PrivateKey, UnparsedPublicKey, agree};
use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::hkdf::{HKDF_SHA256, Salt};
use base64::Engine as _;
use serde_json::{Map, Value};

const RAW_P256_PUBLIC_KEY_BYTES: usize = 65;

/// `HostGrantKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrantKind {
    pub version: u64,
    pub info: &'static str,
}

/// `slack-workspace-grant.ts` (`SLACK_WORKSPACE_GRANT_VERSION` 2).
pub const SLACK_WORKSPACE: GrantKind = GrantKind { version: 2, info: "codebot-slack-workspace-grant-v2" };
/// `discord-guild-grant.ts`.
pub const DISCORD_GUILD: GrantKind = GrantKind { version: 1, info: "codebot-discord-guild-grant-v1" };
/// `signal-protocol/ingress-queue.ts`.
pub const INGRESS_QUEUE: GrantKind = GrantKind { version: 1, info: "codebot-ingress-queue-v1" };

/// A grant could not be made or opened. The text is for the log.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct GrantError(pub String);

fn failed(text: &str) -> GrantError {
    GrantError(text.to_string())
}

/// `toBase64Url`.
pub fn to_base64_url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// `fromBase64Url`: only the URL-safe alphabet; the padding is added, as `atob` wants it.
pub fn from_base64_url(value: &str) -> Result<Vec<u8>, GrantError> {
    if !value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(failed("The value is not base64url."));
    }
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::URL_SAFE,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    engine.decode(value).map_err(|_| failed("The string to be decoded is not correctly encoded."))
}

/// `isRawP256PublicKey`.
pub fn is_raw_p256_public_key(value: &str) -> bool {
    from_base64_url(value).is_ok_and(|bytes| bytes.len() == RAW_P256_PUBLIC_KEY_BYTES && bytes[0] == 4)
}

/// A P-256 key of this host: the private half stays here, the public half goes to the sealer.
pub struct GrantKey {
    key: PrivateKey,
}

impl std::fmt::Debug for GrantKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GrantKey(<hidden>)")
    }
}

impl GrantKey {
    /// `createHostGrantKeyPair` / `createStoredHostGrantKeyPair`: a new key.
    pub fn generate() -> Result<Self, GrantError> {
        Ok(Self { key: PrivateKey::generate(&ECDH_P256).map_err(|_| failed("The key could not be made."))? })
    }

    /// `importHostGrantPrivateKey`: a key kept as PKCS#8 (base64url), as WebCrypto exports it.
    pub fn from_pkcs8(private_key: &str) -> Result<Self, GrantError> {
        let der = from_base64_url(private_key)?;
        Ok(Self {
            key: PrivateKey::from_private_key_der(&ECDH_P256, &der).map_err(|_| failed("The key is not a P-256 key."))?,
        })
    }

    /// The private key as PKCS#8, base64url (`createStoredHostGrantKeyPair().privateKey`).
    pub fn to_pkcs8(&self) -> Result<String, GrantError> {
        let der: Pkcs8V1Der<'static> = self.key.as_der().map_err(|_| failed("The key could not be kept."))?;
        Ok(to_base64_url(der.as_ref()))
    }

    /// The public key: 65 raw bytes (`exportKey("raw")`), base64url.
    pub fn public_key(&self) -> Result<String, GrantError> {
        let public = self.key.compute_public_key().map_err(|_| failed("The public key could not be read."))?;
        Ok(to_base64_url(public.as_ref()))
    }

    /// `openHostGrant`: the JSON value sealed to this key for `nonce`.
    pub fn open(&self, kind: GrantKind, nonce: &str, payload: &str) -> Result<Value, GrantError> {
        let text = from_base64_url(payload)?;
        let envelope: Value = serde_json::from_slice(&text).map_err(|error| GrantError(error.to_string()))?;
        let field = |name: &str| envelope.get(name).and_then(Value::as_str);
        let version_matches = envelope.get("v").and_then(Value::as_f64) == Some(kind.version as f64);
        let (Some(epk), Some(iv), Some(ct)) = (field("epk"), field("iv"), field("ct")) else {
            return Err(failed("The grant is invalid."));
        };
        if !envelope.is_object() || !version_matches {
            return Err(failed("The grant is invalid."));
        }
        let ephemeral_public = from_base64_url(epk)?;
        let key = content_key(kind, &self.key, &ephemeral_public)?;
        let iv = from_base64_url(iv)?;
        let mut sealed = from_base64_url(ct)?;
        let nonce_value =
            Nonce::try_assume_unique_for_key(&iv).map_err(|_| failed("The operation failed for an operation-specific reason"))?;
        let plain = key
            .open_in_place(nonce_value, Aad::from(nonce.as_bytes()), &mut sealed)
            .map_err(|_| failed("The operation failed for an operation-specific reason"))?;
        serde_json::from_slice(plain).map_err(|error| GrantError(error.to_string()))
    }
}

/// `contentKey`: ECDH, then HKDF-SHA256 (salt: the ephemeral public key; info: the kind) to an AES-256-GCM key.
fn content_key(kind: GrantKind, private: &PrivateKey, public: &[u8]) -> Result<LessSafeKey, GrantError> {
    let peer = UnparsedPublicKey::new(&ECDH_P256, public);
    agree(private, &peer, failed("The key agreement failed."), |shared| {
        let okm = Salt::new(HKDF_SHA256, public)
            .extract(shared)
            .expand(&[kind.info.as_bytes()], &AES_256_GCM)
            .map_err(|_| failed("The key could not be derived."))?;
        Ok(LessSafeKey::new(UnboundKey::from(okm)))
    })
}

/// `sealHostGrant`: seals `grant` to the host's public key (base64url, 65 raw bytes) for `nonce`.
pub fn seal(kind: GrantKind, host_public_key: &str, nonce: &str, grant: &Value) -> Result<String, GrantError> {
    let recipient = from_base64_url(host_public_key)?;
    let ephemeral = PrivateKey::generate(&ECDH_P256).map_err(|_| failed("The key could not be made."))?;
    let ephemeral_public = ephemeral.compute_public_key().map_err(|_| failed("The public key could not be read."))?;
    // The recipient is parsed with the agreement (the ephemeral half is the private side here).
    let peer = UnparsedPublicKey::new(&ECDH_P256, recipient.as_slice());
    let key = agree(&ephemeral, &peer, failed("The key agreement failed."), |shared| {
        let okm = Salt::new(HKDF_SHA256, ephemeral_public.as_ref())
            .extract(shared)
            .expand(&[kind.info.as_bytes()], &AES_256_GCM)
            .map_err(|_| failed("The key could not be derived."))?;
        Ok(LessSafeKey::new(UnboundKey::from(okm)))
    })?;
    let mut iv = [0u8; 12];
    aws_lc_rs::rand::fill(&mut iv).map_err(|_| failed("No random bytes."))?;
    let mut sealed = serde_json::to_vec(grant).map_err(|error| GrantError(error.to_string()))?;
    let nonce_value = Nonce::try_assume_unique_for_key(&iv).map_err(|_| failed("The IV is invalid."))?;
    key.seal_in_place_append_tag(nonce_value, Aad::from(nonce.as_bytes()), &mut sealed)
        .map_err(|_| failed("The grant could not be sealed."))?;
    let mut envelope = Map::new();
    envelope.insert("v".into(), Value::from(kind.version));
    envelope.insert("epk".into(), Value::String(to_base64_url(ephemeral_public.as_ref())));
    envelope.insert("iv".into(), Value::String(to_base64_url(&iv)));
    envelope.insert("ct".into(), Value::String(to_base64_url(&sealed)));
    Ok(to_base64_url(Value::Object(envelope).to_string().as_bytes()))
}

/// `SlackWorkspaceGrant`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackWorkspaceGrant {
    pub bot_token: String,
    pub bot_user_id: String,
    pub app_id: String,
    pub workspace_id: String,
    pub workspace_name: String,
}

/// `DiscordGuildGrant`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordGuildGrant {
    pub guild_id: String,
    pub guild_name: String,
    pub app_id: String,
}

fn text_field(value: &Value, name: &str) -> Option<String> {
    value.get(name).and_then(Value::as_str).map(str::to_string)
}

/// `decodeSlackWorkspaceGrant`.
pub fn decode_slack_workspace(value: &Value) -> Result<SlackWorkspaceGrant, GrantError> {
    let field = |name: &str| text_field(value, name).ok_or_else(|| failed("The Slack workspace grant is invalid."));
    Ok(SlackWorkspaceGrant {
        bot_token: field("botToken")?,
        bot_user_id: field("botUserId")?,
        app_id: field("appId")?,
        workspace_id: field("workspaceId")?,
        workspace_name: field("workspaceName")?,
    })
}

/// `decodeDiscordGuildGrant`.
pub fn decode_discord_guild(value: &Value) -> Result<DiscordGuildGrant, GrantError> {
    let field = |name: &str| text_field(value, name).ok_or_else(|| failed("The Discord guild grant is invalid."));
    Ok(DiscordGuildGrant { guild_id: field("guildId")?, guild_name: field("guildName")?, app_id: field("appId")? })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_sealed_grant_opens_with_the_key_and_the_nonce() {
        let key = GrantKey::generate().unwrap();
        let public = key.public_key().unwrap();
        assert!(is_raw_p256_public_key(&public));
        let grant = json!({ "guildId": "1", "guildName": "Team", "appId": "9" });
        let sealed = seal(DISCORD_GUILD, &public, "nonce-1", &grant).unwrap();
        assert_eq!(key.open(DISCORD_GUILD, "nonce-1", &sealed).unwrap(), grant);
        assert!(key.open(DISCORD_GUILD, "nonce-2", &sealed).is_err());
        assert!(key.open(SLACK_WORKSPACE, "nonce-1", &sealed).is_err());
        let other = GrantKey::generate().unwrap();
        assert!(other.open(DISCORD_GUILD, "nonce-1", &sealed).is_err());
    }

    #[test]
    fn a_kept_key_comes_back_the_same() {
        let key = GrantKey::generate().unwrap();
        let kept = key.to_pkcs8().unwrap();
        let again = GrantKey::from_pkcs8(&kept).unwrap();
        assert_eq!(again.public_key().unwrap(), key.public_key().unwrap());
        let sealed = seal(INGRESS_QUEUE, &key.public_key().unwrap(), "host-1", &json!({ "a": 1 })).unwrap();
        assert_eq!(again.open(INGRESS_QUEUE, "host-1", &sealed).unwrap(), json!({ "a": 1 }));
    }

    #[test]
    fn base64url_is_strict_about_its_alphabet() {
        assert_eq!(from_base64_url("aGk").unwrap(), b"hi");
        assert!(from_base64_url("aGk=").is_err());
        assert!(from_base64_url("a+b").is_err());
        assert!(!is_raw_p256_public_key("aGk"));
        assert!(decode_slack_workspace(&json!({ "botToken": "x" })).is_err());
    }
}
