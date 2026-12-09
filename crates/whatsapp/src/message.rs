//! Messages as the app sees them (`WAMessage` of Baileys) and the helpers around their content:
//! `normalizeMessageContent`, the random padding, message ids, the participant hash and the reporting token.
use crate::binary::jid::{jid_decode, jid_normalized_user};
use crate::binary::Node;
use crate::crypto::{hkdf, hmac_sha256, random_bytes, sha256};
use crate::proto;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use prost::Message as _;

/// `proto.WebMessageInfo.StubType.CIPHERTEXT`.
pub const STUB_CIPHERTEXT: i32 = 2;
pub const NO_MESSAGE_FOUND_ERROR_TEXT: &str = "Message absent from node";
pub const MISSING_KEYS_ERROR_TEXT: &str = "Key used already or never filled";

/// `WAMessageKey`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MessageKey {
    pub remote_jid: String,
    pub remote_jid_alt: Option<String>,
    pub from_me: bool,
    pub id: String,
    pub participant: Option<String>,
    pub participant_alt: Option<String>,
    pub addressing_mode: Option<String>,
}

impl MessageKey {
    pub fn to_proto(&self) -> proto::MessageKey {
        proto::MessageKey {
            remote_jid: Some(self.remote_jid.clone()),
            from_me: Some(self.from_me),
            id: Some(self.id.clone()),
            participant: self.participant.clone(),
        }
    }
}

/// `WAMessage`: a received (or sent) message.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WaMessage {
    pub key: MessageKey,
    pub message: Option<proto::Message>,
    /// Seconds.
    pub timestamp: u64,
    pub push_name: Option<String>,
    pub category: Option<String>,
    pub stub_type: Option<i32>,
    pub stub_parameters: Vec<String>,
    pub verified_biz_name: Option<String>,
    /// The stanza had the `offline` attribute (it waited on the server while the device was away).
    pub offline: bool,
}

impl WaMessage {
    pub fn is_ciphertext_stub(&self) -> bool {
        self.stub_type == Some(STUB_CIPHERTEXT)
    }

    /// `proto.WebMessageInfo` (the form the inbox journal stores, same as the TypeScript).
    pub fn to_web_info(&self) -> proto::WebMessageInfo {
        proto::WebMessageInfo {
            key: Some(self.key.to_proto()),
            message: self.message.clone(),
            message_timestamp: Some(self.timestamp),
            push_name: self.push_name.clone(),
            message_stub_type: self.stub_type,
            message_stub_parameters: self.stub_parameters.clone(),
            ..Default::default()
        }
    }

    pub fn from_web_info(info: proto::WebMessageInfo) -> Option<Self> {
        let key = info.key?;
        Some(WaMessage {
            key: MessageKey {
                remote_jid: key.remote_jid.unwrap_or_default(),
                from_me: key.from_me.unwrap_or(false),
                id: key.id.unwrap_or_default(),
                participant: key.participant,
                ..Default::default()
            },
            message: info.message,
            timestamp: info.message_timestamp.unwrap_or(0),
            push_name: info.push_name,
            stub_type: info.message_stub_type,
            stub_parameters: info.message_stub_parameters,
            ..Default::default()
        })
    }
}

/// `encodeJournal` of the TypeScript transport: base64 of the `WebMessageInfo` and the two alt JIDs.
pub fn encode_journal(message: &WaMessage) -> String {
    let mut entry = serde_json::Map::new();
    entry.insert(
        "message".into(),
        B64.encode(message.to_web_info().encode_to_vec()).into(),
    );
    if let Some(alt) = &message.key.remote_jid_alt {
        entry.insert("remoteJidAlt".into(), alt.clone().into());
    }
    if let Some(alt) = &message.key.participant_alt {
        entry.insert("participantAlt".into(), alt.clone().into());
    }
    serde_json::Value::Object(entry).to_string()
}

/// `decodeJournal`.
pub fn decode_journal(payload: &str) -> Option<WaMessage> {
    let value: serde_json::Value = serde_json::from_str(payload).ok()?;
    let bytes = B64.decode(value.get("message")?.as_str()?).ok()?;
    let mut message = WaMessage::from_web_info(proto::WebMessageInfo::decode(bytes.as_slice()).ok()?)?;
    message.key.remote_jid_alt = value.get("remoteJidAlt").and_then(|v| v.as_str()).map(str::to_string);
    message.key.participant_alt = value.get("participantAlt").and_then(|v| v.as_str()).map(str::to_string);
    Some(message)
}

fn future_proof(message: &proto::Message) -> Option<&proto::Message> {
    let inner = message
        .ephemeral_message
        .as_ref()
        .or(message.view_once_message.as_ref())
        .or(message.document_with_caption_message.as_ref())
        .or(message.view_once_message_v2.as_ref())
        .or(message.view_once_message_v2_extension.as_ref())
        .or(message.edited_message.as_ref())
        .or(message.associated_child_message.as_ref())
        .or(message.group_status_message.as_ref())
        .or(message.group_status_message_v2.as_ref())?;
    inner.message.as_deref()
}

/// `normalizeMessageContent`: the content inside ephemeral, view-once and similar wrappers (5 levels).
pub fn normalize_message_content(message: &proto::Message) -> &proto::Message {
    let mut content = message;
    for _ in 0..5 {
        match future_proof(content) {
            Some(inner) => content = inner,
            None => break,
        }
    }
    content
}

/// `writeRandomPadMax16`.
pub fn pad_random_max16(bytes: &[u8]) -> Vec<u8> {
    let pad = (random_bytes::<1>()[0] & 0x0f) + 1;
    let mut out = bytes.to_vec();
    out.extend(std::iter::repeat_n(pad, pad as usize));
    out
}

/// `unpadRandomMax16`.
pub fn unpad_random_max16(bytes: &[u8]) -> Result<&[u8], String> {
    let Some(&pad) = bytes.last() else {
        return Err("unpadPkcs7 given empty bytes".into());
    };
    if pad as usize > bytes.len() {
        return Err(format!("unpad given {} bytes, but pad is {pad}", bytes.len()));
    }
    Ok(&bytes[..bytes.len() - pad as usize])
}

/// `encodeWAMessage`.
pub fn encode_wa_message(message: &proto::Message) -> Vec<u8> {
    pad_random_max16(&message.encode_to_vec())
}

/// `generateMessageIDV2`.
pub fn generate_message_id(user_jid: Option<&str>, now_seconds: u64) -> String {
    let mut data = vec![0u8; 8 + 20 + 16];
    data[..8].copy_from_slice(&now_seconds.to_be_bytes());
    if let Some(user) = user_jid.and_then(jid_decode).map(|d| d.user).filter(|u| !u.is_empty()) {
        // `Buffer.write` stops at the end of the buffer.
        let text = format!("{user}@c.us");
        let room = data.len() - 8;
        let bytes = text.as_bytes();
        let take = bytes.len().min(room);
        data[8..8 + take].copy_from_slice(&bytes[..take]);
    }
    data[28..].copy_from_slice(&random_bytes::<16>());
    let hash = hex::encode_upper(sha256(&data));
    format!("3EB0{}", &hash[..18])
}

/// `generateParticipantHashV2`.
pub fn participant_hash(participants: &[String]) -> String {
    let mut sorted = participants.to_vec();
    sorted.sort();
    let hash = B64.encode(sha256(sorted.concat().as_bytes()));
    format!("2:{}", &hash[..6])
}

/// `getMediaType` of `messages-send.ts`.
pub fn media_type(message: &proto::Message) -> &'static str {
    if message.image_message.is_some() {
        "image"
    } else if let Some(video) = &message.video_message {
        if video.gif_playback == Some(true) { "gif" } else { "video" }
    } else if let Some(audio) = &message.audio_message {
        if audio.ptt == Some(true) { "ptt" } else { "audio" }
    } else if message.contact_message.is_some() {
        "vcard"
    } else if message.document_message.is_some() {
        "document"
    } else if message.contacts_array_message.is_some() {
        "contact_array"
    } else if message.live_location_message.is_some() {
        "livelocation"
    } else if message.sticker_message.is_some() {
        "sticker"
    } else if message.list_message.is_some() {
        "list"
    } else if message.list_response_message.is_some() {
        "list_response"
    } else if message.buttons_response_message.is_some() {
        "buttons_response"
    } else if message.order_message.is_some() {
        "order"
    } else if message.product_message.is_some() {
        "product"
    } else if message.interactive_response_message.is_some() {
        "native_flow_response"
    } else if message.group_invite_message.is_some() {
        "url"
    } else {
        ""
    }
}

/// `getMessageType` of `messages-send.ts`.
pub fn message_type(message: &proto::Message) -> &'static str {
    let normalized = normalize_message_content(message);
    if normalized.reaction_message.is_some() || normalized.enc_reaction_message.is_some() {
        return "reaction";
    }
    if normalized.poll_creation_message.is_some()
        || normalized.poll_creation_message_v2.is_some()
        || normalized.poll_creation_message_v3.is_some()
        || normalized.poll_update_message.is_some()
    {
        return "poll";
    }
    if normalized.event_message.is_some() {
        return "event";
    }
    if !media_type(normalized).is_empty() {
        return "media";
    }
    "text"
}

/// `shouldIncludeReportingToken`.
pub fn should_include_reporting_token(message: &proto::Message) -> bool {
    message.reaction_message.is_none()
        && message.enc_reaction_message.is_none()
        && message.enc_event_response_message.is_none()
        && message.poll_update_message.is_none()
}

struct ReportingField {
    number: u32,
    message: bool,
    children: &'static [ReportingField],
}

const fn leaf(number: u32) -> ReportingField {
    ReportingField {
        number,
        message: false,
        children: &[],
    }
}
const fn sub(number: u32, children: &'static [ReportingField]) -> ReportingField {
    ReportingField {
        number,
        message: false,
        children,
    }
}
const fn msg(number: u32) -> ReportingField {
    ReportingField {
        number,
        message: true,
        children: &[],
    }
}

const CTX: &[ReportingField] = &[leaf(21), leaf(22)];
const F49: &[ReportingField] = &[
    leaf(2),
    sub(3, &[leaf(1), leaf(2)]),
    sub(5, CTX),
    sub(8, &[leaf(1), leaf(2)]),
];
/// `reportingFields` of `reporting-utils.ts`.
const REPORTING_FIELDS: &[ReportingField] = &[
    leaf(1),
    sub(3, &[leaf(2), leaf(3), leaf(8), leaf(11), sub(17, CTX), leaf(25)]),
    sub(4, &[leaf(1), leaf(16), sub(17, CTX)]),
    sub(5, &[leaf(3), leaf(4), leaf(5), leaf(16), sub(17, CTX)]),
    sub(6, &[leaf(1), sub(17, CTX), leaf(30)]),
    sub(7, &[leaf(2), leaf(7), leaf(10), sub(17, CTX), leaf(20)]),
    sub(8, &[leaf(2), leaf(7), leaf(9), sub(17, CTX), leaf(21)]),
    sub(9, &[leaf(2), leaf(6), leaf(7), leaf(13), sub(17, CTX), leaf(20)]),
    sub(12, &[leaf(1), leaf(2), msg(14), leaf(15)]),
    sub(18, &[leaf(6), leaf(16), sub(17, CTX)]),
    sub(26, &[leaf(4), leaf(5), leaf(8), leaf(13), sub(17, CTX)]),
    sub(28, &[leaf(1), leaf(2), leaf(4), leaf(5), leaf(6), sub(7, CTX)]),
    sub(37, &[msg(1)]),
    sub(49, F49),
    sub(53, &[msg(1)]),
    sub(55, &[msg(1)]),
    sub(58, &[msg(1)]),
    sub(59, &[msg(1)]),
    sub(60, F49),
    sub(64, F49),
    sub(66, &[leaf(2), leaf(6), leaf(7), leaf(13), sub(17, CTX), leaf(20)]),
    sub(74, &[msg(1)]),
    sub(87, &[msg(1)]),
    sub(88, &[leaf(1), sub(2, &[leaf(1)]), sub(3, CTX)]),
    sub(92, &[msg(1)]),
    sub(93, &[msg(1)]),
    sub(94, &[msg(1)]),
];

/// `decodeVarint` of the TypeScript (32-bit, at most 5 groups... it allows a shift up to 35).
fn decode_varint(data: &[u8], offset: usize) -> Option<(u32, usize)> {
    let mut value: u32 = 0;
    let mut bytes = 0usize;
    let mut shift = 0u32;
    while offset + bytes < data.len() {
        let current = data[offset + bytes];
        // JavaScript `|=` with `<<` works on 32 bits; a shift of 32 or more wraps (shift mod 32).
        value |= ((current & 0x7f) as u32).wrapping_shl(shift);
        bytes += 1;
        if current & 0x80 == 0 {
            return Some((value, bytes));
        }
        shift += 7;
        if shift > 35 {
            return None;
        }
    }
    None
}

fn encode_varint(value: u32) -> Vec<u8> {
    let mut parts = Vec::new();
    let mut remaining = value;
    while remaining > 0x7f {
        parts.push(((remaining & 0x7f) | 0x80) as u8);
        remaining >>= 7;
    }
    parts.push(remaining as u8);
    parts
}

fn find_field(fields: &'static [ReportingField], number: u32) -> Option<&'static ReportingField> {
    fields.iter().find(|f| f.number == number)
}

/// `extractReportingTokenContent`.
fn extract_reporting_content(data: &[u8], fields: &'static [ReportingField]) -> Option<Vec<u8>> {
    let mut out: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut i = 0usize;
    while i < data.len() {
        let (tag, tag_bytes) = decode_varint(data, i)?;
        let number = tag >> 3;
        let wire = tag & 7;
        let start = i;
        i += tag_bytes;
        let field = find_field(fields, number);
        let end = match wire {
            0 => {
                let (_, len) = decode_varint(data, i)?;
                i + len
            }
            1 => i + 8,
            5 => i + 4,
            2 => {
                let (len, len_bytes) = decode_varint(data, i)?;
                let value_start = i + len_bytes;
                let value_end = value_start + len as usize;
                if value_end > data.len() {
                    return None;
                }
                match field {
                    None => {}
                    Some(field) if field.message || !field.children.is_empty() => {
                        let inner = extract_reporting_content(&data[value_start..value_end], field.children)?;
                        if !inner.is_empty() {
                            let mut bytes = encode_varint(tag);
                            bytes.extend(encode_varint(inner.len() as u32));
                            bytes.extend(inner);
                            out.push((number, bytes));
                        }
                    }
                    Some(_) => out.push((number, data[start..value_end].to_vec())),
                }
                i = value_end;
                continue;
            }
            _ => return None,
        };
        if end > data.len() {
            return None;
        }
        if field.is_some() {
            out.push((number, data[start..end].to_vec()));
        }
        i = end;
    }
    // A stable sort, as `Array.prototype.sort`.
    out.sort_by_key(|(number, _)| *number);
    Some(out.into_iter().flat_map(|(_, bytes)| bytes).collect())
}

/// `getMessageReportingToken`: the `<reporting>` node of a sent message, from its encoded (padded) bytes.
pub fn reporting_token_node(encoded: &[u8], message: &proto::Message, key: &MessageKey) -> Option<Node> {
    let secret = message.message_context_info.as_ref()?.message_secret.as_ref()?;
    if key.id.is_empty() {
        return None;
    }
    let from = if key.from_me {
        key.remote_jid.clone()
    } else {
        key.participant.clone().unwrap_or_else(|| key.remote_jid.clone())
    };
    let to = if key.from_me {
        key.participant.clone().unwrap_or_else(|| key.remote_jid.clone())
    } else {
        key.remote_jid.clone()
    };
    let mut info = key.id.as_bytes().to_vec();
    info.extend(from.as_bytes());
    info.extend(to.as_bytes());
    info.extend(b"Report Token");
    let reporting_secret = hkdf(secret, 32, None, &info);
    let content = extract_reporting_content(encoded, REPORTING_FIELDS)?;
    if content.is_empty() {
        return None;
    }
    let token = hmac_sha256(&reporting_secret, &content)[..16].to_vec();
    Some(Node::new("reporting").children(vec![Node::new("reporting_token").attr("v", "2").bytes(token)]))
}

/// The user part of a JID, normalized (`jidNormalizedUser(jid)` then the user).
pub fn normalized_user(jid: &str) -> Option<String> {
    jid_decode(&jid_normalized_user(jid)).map(|d| d.user)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_round_trips() {
        for _ in 0..50 {
            let padded = pad_random_max16(b"hello");
            assert!(padded.len() > 5 && padded.len() <= 21);
            assert_eq!(unpad_random_max16(&padded).unwrap(), b"hello");
        }
        assert!(unpad_random_max16(&[]).is_err());
        assert!(unpad_random_max16(&[1, 9]).is_err());
    }

    #[test]
    fn message_ids_look_like_baileys() {
        let id = generate_message_id(Some("15550001111:7@s.whatsapp.net"), 1_700_000_000);
        assert_eq!(id.len(), 22);
        assert!(id.starts_with("3EB0"));
        assert!(id[4..].chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
    }

    #[test]
    fn participant_hash_sorts() {
        let a = participant_hash(&["b@s.whatsapp.net".into(), "a@s.whatsapp.net".into()]);
        let b = participant_hash(&["a@s.whatsapp.net".into(), "b@s.whatsapp.net".into()]);
        assert_eq!(a, b);
        assert!(a.starts_with("2:") && a.len() == 8);
    }
}
