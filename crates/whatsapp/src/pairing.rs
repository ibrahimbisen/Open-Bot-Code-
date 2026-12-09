//! Linking this device: the QR text, the pairing code, and the `pair-success` reply
//! (`Socket/socket.ts`, `Utils/validate-connection.ts`, `Socket/messages-recv.ts` of Baileys).
use crate::binary::jid::S_WHATSAPP_NET;
use crate::binary::{Content, Node};
use crate::creds::{Account, Creds, Me, SignalIdentity};
use crate::crypto::{
    aes_ctr, aes_gcm_encrypt, derive_pairing_code_key, hkdf, hmac_sha256, random_bytes,
    random_vec, shared_key, sign, verify, with_key_type,
};
use crate::payload::Browser;
use crate::proto;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use prost::Message;

const ADV_ACCOUNT_SIG_PREFIX: [u8; 2] = [6, 0];
const ADV_DEVICE_SIG_PREFIX: [u8; 2] = [6, 1];
const ADV_HOSTED_ACCOUNT_SIG_PREFIX: [u8; 2] = [6, 5];
const CROCKFORD: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTVWXYZ";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PairingError {
    #[error("Missing device-identity or device in pair success node")]
    Missing,
    #[error("Invalid account signature")]
    Hmac,
    #[error("Failed to verify account signature")]
    AccountSignature,
    #[error("bad pairing data: {0}")]
    Invalid(String),
}

/// `getCompanionWebClientType`.
pub fn companion_platform_id(browser: &Browser) -> u32 {
    if browser.name == "Desktop" {
        return if browser.os == "Windows" { 8 } else { 7 };
    }
    match browser.name.as_str() {
        "Chrome" => 1,
        "Edge" => 2,
        "Firefox" => 3,
        "IE" => 4,
        "Opera" => 5,
        "Safari" => 6,
        _ => 9,
    }
}

/// `buildPairingQRData`.
pub fn qr_data(ref_: &str, noise_public: &[u8], identity_public: &[u8], adv_secret_b64: &str, browser: &Browser) -> String {
    format!(
        "https://wa.me/settings/linked_devices#{},{},{},{},{}",
        ref_,
        B64.encode(noise_public),
        B64.encode(identity_public),
        adv_secret_b64,
        companion_platform_id(browser)
    )
}

/// `bytesToCrockford`.
pub fn bytes_to_crockford(bytes: &[u8]) -> String {
    let mut value: u32 = 0;
    let mut bits = 0u32;
    let mut out = String::new();
    for byte in bytes {
        value = (value << 8) | *byte as u32;
        bits += 8;
        while bits >= 5 {
            out.push(CROCKFORD[((value >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(CROCKFORD[((value << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// A new 8-character pairing code (`bytesToCrockford(randomBytes(5))`).
pub fn new_pairing_code() -> String {
    bytes_to_crockford(&random_bytes::<5>())
}

/// `generatePairingKey`: salt (32) + IV (16) + the pairing ephemeral public key encrypted with AES-CTR
/// under the PBKDF2 key of the code.
pub fn wrapped_pairing_key(code: &str, ephemeral_public: &[u8]) -> Vec<u8> {
    let salt = random_bytes::<32>();
    let iv = random_bytes::<16>();
    let key = derive_pairing_code_key(code, &salt);
    let mut out = salt.to_vec();
    out.extend_from_slice(&iv);
    out.extend(aes_ctr(&key, &iv, ephemeral_public).expect("fixed key and IV sizes"));
    out
}

/// The `link_code_companion_reg` request (stage `companion_hello`) that asks the phone to show a code prompt.
pub fn companion_hello_node(id: &str, me_jid: &str, code: &str, creds: &Creds, browser: &Browser) -> Node {
    Node::new("iq")
        .attr("to", S_WHATSAPP_NET)
        .attr("type", "set")
        .attr("id", id)
        .attr("xmlns", "md")
        .children(vec![
            Node::new("link_code_companion_reg")
                .attr("jid", me_jid)
                .attr("stage", "companion_hello")
                .attr("should_show_push_notification", "true")
                .children(vec![
                    Node::new("link_code_pairing_wrapped_companion_ephemeral_pub")
                        .bytes(wrapped_pairing_key(code, &creds.pairing_ephemeral_key_pair.public)),
                    Node::new("companion_server_auth_key_pub").bytes(creds.noise_key.public.to_vec()),
                    Node::new("companion_platform_id").text(companion_platform_id(browser).to_string()),
                    Node::new("companion_platform_display").text(format!("{} ({})", browser.name, browser.os)),
                    Node::new("link_code_pairing_nonce").text("0"),
                ]),
        ])
}

/// The answer to the phone's `link_code_companion_reg` notification (stage `primary_hello`): the request
/// with stage `companion_finish`, and the new adv secret (base64) the credentials must take.
pub fn companion_finish(
    notification: &Node,
    creds: &Creds,
    id: &str,
) -> Result<(Node, String), PairingError> {
    let reg = notification
        .child("link_code_companion_reg")
        .ok_or_else(|| PairingError::Invalid("no link_code_companion_reg".into()))?;
    let need = |tag: &str| {
        reg.child_bytes(tag)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| PairingError::Invalid("Invalid buffer".into()))
    };
    let ref_ = need("link_code_pairing_ref")?;
    let primary_identity = need("primary_identity_pub")?;
    let wrapped = need("link_code_pairing_wrapped_primary_ephemeral_pub")?;
    let code = creds
        .pairing_code
        .as_deref()
        .ok_or_else(|| PairingError::Invalid("no pairing code".into()))?;
    if wrapped.len() < 80 {
        return Err(PairingError::Invalid("short wrapped key".into()));
    }
    let secret = derive_pairing_code_key(code, &wrapped[..32]);
    let primary_ephemeral = aes_ctr(&secret, &wrapped[32..48], &wrapped[48..80])
        .map_err(|e| PairingError::Invalid(e.to_string()))?;
    let companion_shared = shared_key(&creds.pairing_ephemeral_key_pair.private, &primary_ephemeral)
        .map_err(|e| PairingError::Invalid(e.to_string()))?;
    let random = random_bytes::<32>();
    let salt = random_bytes::<32>();
    let key = hkdf(&companion_shared, 32, Some(&salt), b"link_code_pairing_key_bundle_encryption_key");
    let mut payload = creds.signed_identity_key.public.to_vec();
    payload.extend_from_slice(&primary_identity);
    payload.extend_from_slice(&random);
    let iv = random_bytes::<12>();
    let encrypted = aes_gcm_encrypt(&key, &iv, &payload, &[]).map_err(|e| PairingError::Invalid(e.to_string()))?;
    let mut bundle = salt.to_vec();
    bundle.extend_from_slice(&iv);
    bundle.extend(encrypted);
    let identity_shared = shared_key(&creds.signed_identity_key.private, &primary_identity)
        .map_err(|e| PairingError::Invalid(e.to_string()))?;
    let mut identity_payload = companion_shared.to_vec();
    identity_payload.extend_from_slice(&identity_shared);
    identity_payload.extend_from_slice(&random);
    let adv_secret = B64.encode(hkdf(&identity_payload, 32, None, b"adv_secret"));
    let me = creds.me.as_ref().map(|m| m.id.clone()).unwrap_or_default();
    let node = Node::new("iq")
        .attr("to", S_WHATSAPP_NET)
        .attr("type", "set")
        .attr("id", id)
        .attr("xmlns", "md")
        .children(vec![
            Node::new("link_code_companion_reg")
                .attr("jid", me)
                .attr("stage", "companion_finish")
                .children(vec![
                    Node::new("link_code_pairing_wrapped_key_bundle").bytes(bundle),
                    Node::new("companion_identity_public").bytes(creds.signed_identity_key.public.to_vec()),
                    Node::new("link_code_pairing_ref").bytes(ref_),
                ]),
        ]);
    Ok((node, adv_secret))
}

/// What `configureSuccessfulPairing` changes in the credentials.
#[derive(Debug, Clone, PartialEq)]
pub struct PairingUpdate {
    pub account: Account,
    pub me: Me,
    pub signal_identity: SignalIdentity,
    pub platform: Option<String>,
}

/// `configureSuccessfulPairing`: checks the phone's signatures, signs this device, and builds the reply.
pub fn configure_successful_pairing(stanza: &Node, creds: &Creds) -> Result<(Node, PairingUpdate), PairingError> {
    let msg_id = stanza.get_attr("id").unwrap_or_default().to_string();
    let pair = stanza.child("pair-success");
    let device_identity = pair.and_then(|p| p.child("device-identity"));
    let device = pair.and_then(|p| p.child("device"));
    let (Some(device_identity), Some(device)) = (device_identity, device) else {
        return Err(PairingError::Missing);
    };
    let platform = pair
        .and_then(|p| p.child("platform"))
        .and_then(|p| p.get_attr("name"))
        .map(str::to_string);
    let biz_name = pair
        .and_then(|p| p.child("biz"))
        .and_then(|b| b.get_attr("name"))
        .map(str::to_string);
    let jid = device.get_attr("jid").unwrap_or_default().to_string();
    let lid = device.get_attr("lid").map(str::to_string);
    let content = match &device_identity.content {
        Content::Bytes(bytes) => bytes.as_slice(),
        Content::Text(text) => text.as_bytes(),
        _ => &[],
    };
    let hmac_message = proto::AdvSignedDeviceIdentityHmac::decode(content)
        .map_err(|e| PairingError::Invalid(e.to_string()))?;
    let details = hmac_message.details.clone().unwrap_or_default();
    let mut signed = Vec::new();
    if hmac_message.account_type == Some(proto::AdvEncryptionType::Hosted as i32) {
        signed.extend_from_slice(&ADV_HOSTED_ACCOUNT_SIG_PREFIX);
    }
    signed.extend_from_slice(&details);
    let adv_secret = B64
        .decode(&creds.adv_secret_key)
        .map_err(|e| PairingError::Invalid(e.to_string()))?;
    if hmac_message.hmac.as_deref() != Some(&hmac_sha256(&adv_secret, &signed)[..]) {
        return Err(PairingError::Hmac);
    }
    let mut account = proto::AdvSignedDeviceIdentity::decode(details.as_slice())
        .map_err(|e| PairingError::Invalid(e.to_string()))?;
    let device_details = account.details.clone().unwrap_or_default();
    let identity = proto::AdvDeviceIdentity::decode(device_details.as_slice())
        .map_err(|e| PairingError::Invalid(e.to_string()))?;
    let account_prefix = if identity.device_type == Some(proto::AdvEncryptionType::Hosted as i32) {
        ADV_HOSTED_ACCOUNT_SIG_PREFIX
    } else {
        ADV_ACCOUNT_SIG_PREFIX
    };
    let signature_key = account.account_signature_key.clone().unwrap_or_default();
    let mut account_msg = account_prefix.to_vec();
    account_msg.extend_from_slice(&device_details);
    account_msg.extend_from_slice(&creds.signed_identity_key.public);
    if !verify(
        &signature_key,
        &account_msg,
        account.account_signature.as_deref().unwrap_or_default(),
    ) {
        return Err(PairingError::AccountSignature);
    }
    let mut device_msg = ADV_DEVICE_SIG_PREFIX.to_vec();
    device_msg.extend_from_slice(&device_details);
    device_msg.extend_from_slice(&creds.signed_identity_key.public);
    device_msg.extend_from_slice(&signature_key);
    account.device_signature = Some(
        sign(&creds.signed_identity_key.private, &device_msg)
            .map_err(|e| PairingError::Invalid(e.to_string()))?
            .to_vec(),
    );
    let signal_identity = SignalIdentity {
        name: lid.clone().unwrap_or_default(),
        device_id: 0,
        identifier_key: with_key_type(&signature_key)
            .map(|k| k.to_vec())
            .unwrap_or(signature_key.clone()),
    };
    let encoded = encode_signed_device_identity(&account, false);
    let key_index = identity.key_index.unwrap_or(0).to_string();
    let reply = Node::new("iq")
        .attr("to", S_WHATSAPP_NET)
        .attr("type", "result")
        .attr("id", msg_id)
        .children(vec![Node::new("pair-device-sign").children(vec![
            Node::new("device-identity").attr("key-index", key_index).bytes(encoded),
        ])]);
    Ok((
        reply,
        PairingUpdate {
            account: Account::from_proto(&account),
            me: Me {
                id: jid,
                name: biz_name,
                lid,
                extra: Default::default(),
            },
            signal_identity,
            platform,
        },
    ))
}

/// `encodeSignedDeviceIdentity`.
pub fn encode_signed_device_identity(account: &proto::AdvSignedDeviceIdentity, include_signature_key: bool) -> Vec<u8> {
    let mut account = account.clone();
    if !include_signature_key || account.account_signature_key.as_ref().is_none_or(Vec::is_empty) {
        account.account_signature_key = None;
    }
    account.encode_to_vec()
}

/// A fresh random adv secret (base64), for `companion_reg_refresh`.
pub fn new_adv_secret() -> String {
    B64.encode(random_vec(32))
}
