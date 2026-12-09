//! Signal wire messages (`signal/messages.ts`).
use super::SignalError;
use super::protobuf::{ProtoFields, ProtoWriter};
use crate::crypto::DJB_KEY_TYPE;

const VERSION_BYTE: u8 = 0x33;
pub const MAC_LENGTH: usize = 8;
const SIGNATURE_LENGTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalMessage {
    pub ratchet_key: Vec<u8>,
    pub counter: u32,
    pub previous_counter: u32,
    pub ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSignalMessage {
    pub message: SignalMessage,
    pub body: Vec<u8>,
    pub mac: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreKeySignalMessage {
    pub pre_key_id: Option<u32>,
    pub base_key: Vec<u8>,
    pub identity_key: Vec<u8>,
    pub message: Vec<u8>,
    pub registration_id: u32,
    pub signed_pre_key_id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderKeyMessage {
    pub key_id: u32,
    pub iteration: u32,
    pub ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSenderKeyMessage {
    pub message: SenderKeyMessage,
    pub signed: Vec<u8>,
    pub signature: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderKeyDistributionMessage {
    pub key_id: u32,
    pub iteration: u32,
    pub chain_key: Vec<u8>,
    pub signing_key: Vec<u8>,
}

fn check_version(serialized: &[u8]) -> Result<(), SignalError> {
    match serialized.first() {
        Some(&VERSION_BYTE) => Ok(()),
        Some(other) => Err(SignalError::invalid(format!(
            "Unsupported Signal message version byte {other}"
        ))),
        None => Err(SignalError::invalid(
            "Unsupported Signal message version byte (none)",
        )),
    }
}

fn with_version(protobuf: Vec<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(protobuf.len() + 1);
    out.push(VERSION_BYTE);
    out.extend(protobuf);
    out
}

fn require_wire_key(key: Vec<u8>, name: &str) -> Result<Vec<u8>, SignalError> {
    if key.len() != 33 || key[0] != DJB_KEY_TYPE {
        return Err(SignalError::invalid(format!(
            "Invalid {name}: expected 33 bytes with 0x05"
        )));
    }
    Ok(key)
}

pub fn encode_signal_message_body(message: &SignalMessage) -> Vec<u8> {
    with_version(
        ProtoWriter::new()
            .bytes(1, &message.ratchet_key)
            .uint32(2, message.counter)
            .uint32(3, message.previous_counter)
            .bytes(4, &message.ciphertext)
            .finish(),
    )
}

pub fn decode_signal_message(serialized: &[u8]) -> Result<ParsedSignalMessage, SignalError> {
    if serialized.len() < 1 + MAC_LENGTH {
        return Err(SignalError::invalid("SignalMessage is too short"));
    }
    check_version(serialized)?;
    let body = &serialized[..serialized.len() - MAC_LENGTH];
    let fields = ProtoFields::parse(&body[1..])?;
    Ok(ParsedSignalMessage {
        message: SignalMessage {
            ratchet_key: require_wire_key(fields.require_bytes(1, "ratchetKey")?, "ratchetKey")?,
            counter: fields.uint32(2)?.unwrap_or(0),
            previous_counter: fields.uint32(3)?.unwrap_or(0),
            ciphertext: fields.require_bytes(4, "ciphertext")?,
        },
        body: body.to_vec(),
        mac: serialized[serialized.len() - MAC_LENGTH..].to_vec(),
    })
}

pub fn encode_pre_key_signal_message(message: &PreKeySignalMessage) -> Vec<u8> {
    let mut writer = ProtoWriter::new();
    if let Some(id) = message.pre_key_id {
        writer = writer.uint32(1, id);
    }
    with_version(
        writer
            .bytes(2, &message.base_key)
            .bytes(3, &message.identity_key)
            .bytes(4, &message.message)
            .uint32(5, message.registration_id)
            .uint32(6, message.signed_pre_key_id)
            .finish(),
    )
}

pub fn decode_pre_key_signal_message(serialized: &[u8]) -> Result<PreKeySignalMessage, SignalError> {
    check_version(serialized)?;
    let fields = ProtoFields::parse(&serialized[1..])?;
    let pre_key_id = fields.uint32(1)?.filter(|id| *id != 0);
    Ok(PreKeySignalMessage {
        pre_key_id,
        base_key: require_wire_key(fields.require_bytes(2, "baseKey")?, "baseKey")?,
        identity_key: require_wire_key(fields.require_bytes(3, "identityKey")?, "identityKey")?,
        message: fields.require_bytes(4, "message")?,
        registration_id: fields.uint32(5)?.unwrap_or(0),
        signed_pre_key_id: fields.uint32(6)?.unwrap_or(0),
    })
}

pub fn encode_sender_key_message_body(message: &SenderKeyMessage) -> Vec<u8> {
    with_version(
        ProtoWriter::new()
            .uint32(1, message.key_id)
            .uint32(2, message.iteration)
            .bytes(3, &message.ciphertext)
            .finish(),
    )
}

pub fn decode_sender_key_message(serialized: &[u8]) -> Result<ParsedSenderKeyMessage, SignalError> {
    if serialized.len() < 1 + SIGNATURE_LENGTH {
        return Err(SignalError::invalid("SenderKeyMessage is too short"));
    }
    check_version(serialized)?;
    let signed = &serialized[..serialized.len() - SIGNATURE_LENGTH];
    let fields = ProtoFields::parse(&signed[1..])?;
    Ok(ParsedSenderKeyMessage {
        message: SenderKeyMessage {
            key_id: fields.uint32(1)?.unwrap_or(0),
            iteration: fields.uint32(2)?.unwrap_or(0),
            ciphertext: fields.require_bytes(3, "ciphertext")?,
        },
        signed: signed.to_vec(),
        signature: serialized[serialized.len() - SIGNATURE_LENGTH..].to_vec(),
    })
}

pub fn encode_sender_key_distribution_message(message: &SenderKeyDistributionMessage) -> Vec<u8> {
    with_version(
        ProtoWriter::new()
            .uint32(1, message.key_id)
            .uint32(2, message.iteration)
            .bytes(3, &message.chain_key)
            .bytes(4, &message.signing_key)
            .finish(),
    )
}

pub fn decode_sender_key_distribution_message(
    serialized: &[u8],
) -> Result<SenderKeyDistributionMessage, SignalError> {
    check_version(serialized)?;
    let fields = ProtoFields::parse(&serialized[1..])?;
    let chain_key = fields.require_bytes(3, "chainKey")?;
    if chain_key.len() != 32 {
        return Err(SignalError::invalid(
            "SenderKeyDistributionMessage: chain key is not 32 bytes",
        ));
    }
    Ok(SenderKeyDistributionMessage {
        key_id: fields.uint32(1)?.unwrap_or(0),
        iteration: fields.uint32(2)?.unwrap_or(0),
        chain_key,
        signing_key: require_wire_key(fields.require_bytes(4, "signingKey")?, "signingKey")?,
    })
}
