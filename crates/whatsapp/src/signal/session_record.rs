//! Session records (`signal/session-record.ts`), serialized to the same bytes.
use super::SignalError;
use super::protobuf::{ProtoFields, ProtoWriter};
use indexmap::IndexMap;

const RECORD_FORMAT: u32 = 1;
const MAX_SESSION_STATES: usize = 40;
pub const MAX_RECEIVING_CHAINS: usize = 5;
pub const MAX_SKIPPED_MESSAGE_KEYS: usize = 2000;
pub const MAX_FORWARD_JUMP: u32 = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RatchetKeyPair {
    pub public_key: Vec<u8>,
    pub private_key: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendingChain {
    pub chain_key: Vec<u8>,
    pub next_index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivingChain {
    pub ratchet_key: Vec<u8>,
    pub chain_key: Option<Vec<u8>>,
    pub next_index: u32,
    /// Message key seeds by counter, oldest first (JavaScript `Map` order).
    pub skipped: IndexMap<u32, Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPreKey {
    pub signed_pre_key_id: u32,
    pub pre_key_id: Option<u32>,
    pub base_key: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionState {
    pub remote_identity_key: Vec<u8>,
    pub remote_registration_id: u32,
    pub base_key: Vec<u8>,
    pub root_key: Vec<u8>,
    pub local_ratchet: RatchetKeyPair,
    pub remote_ratchet_key: Option<Vec<u8>>,
    pub previous_counter: u32,
    pub sending: Option<SendingChain>,
    pub receiving: Vec<ReceivingChain>,
    pub pending_pre_key: Option<PendingPreKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionRecord {
    pub states: Vec<SessionState>,
}

impl SessionRecord {
    pub fn add_current_state(&mut self, state: SessionState) {
        self.states.insert(0, state);
        self.states.truncate(MAX_SESSION_STATES);
    }

    pub fn promote_state(&mut self, index: usize, state: SessionState) {
        self.states.remove(index);
        self.states.insert(0, state);
    }

    pub fn serialize(&self) -> Vec<u8> {
        let mut writer = ProtoWriter::new().uint32(1, RECORD_FORMAT);
        for state in &self.states {
            writer = writer.bytes(2, &encode_state(state));
        }
        writer.finish()
    }

    pub fn deserialize(bytes: &[u8]) -> Result<Self, SignalError> {
        let fields = ProtoFields::parse(bytes)?;
        let format = fields.uint32(1)?;
        if format != Some(RECORD_FORMAT) {
            return Err(SignalError::invalid(format!(
                "Unknown session record format {}",
                format.map_or("(none)".to_string(), |f| f.to_string())
            )));
        }
        let states = fields
            .repeated_bytes(2)?
            .iter()
            .map(|bytes| decode_state(bytes))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(SessionRecord { states })
    }
}

fn encode_state(state: &SessionState) -> Vec<u8> {
    let mut writer = ProtoWriter::new()
        .bytes(1, &state.remote_identity_key)
        .uint32(2, state.remote_registration_id)
        .bytes(3, &state.base_key)
        .bytes(4, &state.root_key)
        .bytes(5, &state.local_ratchet.public_key)
        .bytes(6, &state.local_ratchet.private_key)
        .uint32(8, state.previous_counter);
    if let Some(key) = &state.remote_ratchet_key {
        writer = writer.bytes(7, key);
    }
    if let Some(sending) = &state.sending {
        writer = writer.bytes(
            9,
            &ProtoWriter::new()
                .bytes(1, &sending.chain_key)
                .uint32(2, sending.next_index)
                .finish(),
        );
    }
    for chain in &state.receiving {
        let mut chain_writer = ProtoWriter::new()
            .bytes(1, &chain.ratchet_key)
            .uint32(3, chain.next_index);
        if let Some(key) = &chain.chain_key {
            chain_writer = chain_writer.bytes(2, key);
        }
        for (index, seed) in &chain.skipped {
            chain_writer = chain_writer.bytes(
                4,
                &ProtoWriter::new().uint32(1, *index).bytes(2, seed).finish(),
            );
        }
        writer = writer.bytes(10, &chain_writer.finish());
    }
    if let Some(pending) = &state.pending_pre_key {
        let mut pending_writer = ProtoWriter::new()
            .uint32(1, pending.signed_pre_key_id)
            .bytes(3, &pending.base_key);
        if let Some(id) = pending.pre_key_id {
            pending_writer = pending_writer.uint32(2, id);
        }
        writer = writer.bytes(11, &pending_writer.finish());
    }
    writer.finish()
}

fn decode_state(bytes: &[u8]) -> Result<SessionState, SignalError> {
    let fields = ProtoFields::parse(bytes)?;
    let sending = match fields.bytes(9)? {
        Some(bytes) => {
            let sending = ProtoFields::parse(&bytes)?;
            Some(SendingChain {
                chain_key: sending.require_bytes(1, "sending.chainKey")?,
                next_index: sending.require_uint32(2, "sending.nextIndex")?,
            })
        }
        None => None,
    };
    let pending_pre_key = match fields.bytes(11)? {
        Some(bytes) => {
            let pending = ProtoFields::parse(&bytes)?;
            Some(PendingPreKey {
                signed_pre_key_id: pending.require_uint32(1, "pendingPreKey.signedPreKeyId")?,
                pre_key_id: pending.uint32(2)?,
                base_key: pending.require_bytes(3, "pendingPreKey.baseKey")?,
            })
        }
        None => None,
    };
    let mut receiving = Vec::new();
    for chain_bytes in fields.repeated_bytes(10)? {
        let chain = ProtoFields::parse(&chain_bytes)?;
        let mut skipped = IndexMap::new();
        for entry_bytes in chain.repeated_bytes(4)? {
            let entry = ProtoFields::parse(&entry_bytes)?;
            skipped.insert(
                entry.require_uint32(1, "skipped.index")?,
                entry.require_bytes(2, "skipped.seed")?,
            );
        }
        receiving.push(ReceivingChain {
            ratchet_key: chain.require_bytes(1, "receiving.ratchetKey")?,
            chain_key: chain.bytes(2)?,
            next_index: chain.require_uint32(3, "receiving.nextIndex")?,
            skipped,
        });
    }
    Ok(SessionState {
        remote_identity_key: fields.require_bytes(1, "remoteIdentityKey")?,
        remote_registration_id: fields.require_uint32(2, "remoteRegistrationId")?,
        base_key: fields.require_bytes(3, "baseKey")?,
        root_key: fields.require_bytes(4, "rootKey")?,
        local_ratchet: RatchetKeyPair {
            public_key: fields.require_bytes(5, "localRatchet.publicKey")?,
            private_key: fields.require_bytes(6, "localRatchet.privateKey")?,
        },
        remote_ratchet_key: fields.bytes(7)?,
        previous_counter: fields.require_uint32(8, "previousCounter")?,
        sending,
        receiving,
        pending_pre_key,
    })
}
