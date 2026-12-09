//! Sender key records (`signal/sender-key-record.ts`), serialized to the same bytes.
use super::SignalError;
use super::protobuf::{ProtoFields, ProtoWriter};
use indexmap::IndexMap;

const RECORD_FORMAT: u32 = 1;
pub const MAX_SENDER_KEY_STATES: usize = 5;
pub const MAX_SENDER_MESSAGE_KEYS: usize = 2000;
pub const MAX_SENDER_FORWARD_JUMP: u32 = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderKeyState {
    pub key_id: u32,
    pub iteration: u32,
    pub chain_key: Vec<u8>,
    pub signing_public_key: Vec<u8>,
    pub signing_private_key: Option<Vec<u8>>,
    pub skipped: IndexMap<u32, Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SenderKeyRecord {
    pub states: Vec<SenderKeyState>,
}

impl SenderKeyRecord {
    pub fn serialize(&self) -> Vec<u8> {
        let mut writer = ProtoWriter::new().uint32(1, RECORD_FORMAT);
        for state in &self.states {
            let mut state_writer = ProtoWriter::new()
                .uint32(1, state.key_id)
                .uint32(2, state.iteration)
                .bytes(3, &state.chain_key)
                .bytes(4, &state.signing_public_key);
            if let Some(private) = &state.signing_private_key {
                state_writer = state_writer.bytes(5, private);
            }
            for (iteration, seed) in &state.skipped {
                state_writer = state_writer.bytes(
                    6,
                    &ProtoWriter::new()
                        .uint32(1, *iteration)
                        .bytes(2, seed)
                        .finish(),
                );
            }
            writer = writer.bytes(2, &state_writer.finish());
        }
        writer.finish()
    }

    pub fn deserialize(bytes: &[u8]) -> Result<Self, SignalError> {
        let fields = ProtoFields::parse(bytes)?;
        let format = fields.uint32(1)?;
        if format != Some(RECORD_FORMAT) {
            return Err(SignalError::invalid(format!(
                "Unknown sender key record format {}",
                format.map_or("(none)".to_string(), |f| f.to_string())
            )));
        }
        let mut states = Vec::new();
        for state_bytes in fields.repeated_bytes(2)? {
            let state = ProtoFields::parse(&state_bytes)?;
            let mut skipped = IndexMap::new();
            for entry_bytes in state.repeated_bytes(6)? {
                let entry = ProtoFields::parse(&entry_bytes)?;
                skipped.insert(
                    entry.require_uint32(1, "skipped.iteration")?,
                    entry.require_bytes(2, "skipped.seed")?,
                );
            }
            states.push(SenderKeyState {
                key_id: state.require_uint32(1, "keyId")?,
                iteration: state.require_uint32(2, "iteration")?,
                chain_key: state.require_bytes(3, "chainKey")?,
                signing_public_key: state.require_bytes(4, "signingPublicKey")?,
                signing_private_key: state.bytes(5)?,
                skipped,
            });
        }
        Ok(SenderKeyRecord { states })
    }
}
