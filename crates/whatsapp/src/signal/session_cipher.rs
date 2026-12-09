//! Double Ratchet encryption and decryption (`signal/session-cipher.ts`).
use super::SignalError;
use super::kdf::{chain_step, message_keys, root_step};
use super::messages::{
    MAC_LENGTH, ParsedSignalMessage, PreKeySignalMessage, SignalMessage, decode_signal_message,
    encode_pre_key_signal_message, encode_signal_message_body,
};
use super::session_builder::KeyPairSource;
use super::session_record::{
    MAX_FORWARD_JUMP, MAX_RECEIVING_CHAINS, MAX_SKIPPED_MESSAGE_KEYS, RatchetKeyPair,
    ReceivingChain, SendingChain, SessionRecord, SessionState,
};
use crate::crypto::{
    aes_cbc_decrypt, aes_cbc_encrypt, constant_time_eq, hmac_sha256_parts, shared_key,
    with_key_type,
};
use indexmap::IndexMap;

pub struct LocalParty<'a> {
    pub identity_key: Vec<u8>,
    pub registration_id: u32,
    pub new_key_pair: KeyPairSource<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncryptedType {
    PkMsg,
    Msg,
}

impl EncryptedType {
    pub fn as_str(self) -> &'static str {
        match self {
            EncryptedType::PkMsg => "pkmsg",
            EncryptedType::Msg => "msg",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptedMessage {
    pub kind: EncryptedType,
    pub ciphertext: Vec<u8>,
}

pub fn encrypt_message(
    record: &mut SessionRecord,
    local: &LocalParty<'_>,
    plaintext: &[u8],
) -> Result<EncryptedMessage, SignalError> {
    let state = record
        .states
        .first_mut()
        .filter(|state| state.sending.is_some())
        .ok_or_else(|| SignalError::invalid("No open session to encrypt with"))?;
    let sending = state.sending.as_ref().expect("checked");
    let step = chain_step(&sending.chain_key);
    let counter = sending.next_index;
    state.sending = Some(SendingChain {
        chain_key: step.next,
        next_index: counter + 1,
    });
    let keys = message_keys(&step.seed);
    let body = encode_signal_message_body(&SignalMessage {
        ratchet_key: state.local_ratchet.public_key.clone(),
        counter,
        previous_counter: state.previous_counter,
        ciphertext: aes_cbc_encrypt(&keys.cipher_key, &keys.iv, plaintext)?,
    });
    let mac = hmac_sha256_parts(
        &keys.mac_key,
        &[&local.identity_key, &state.remote_identity_key, &body],
    );
    let mut message = body;
    message.extend_from_slice(&mac[..MAC_LENGTH]);
    let Some(pending) = &state.pending_pre_key else {
        return Ok(EncryptedMessage {
            kind: EncryptedType::Msg,
            ciphertext: message,
        });
    };
    Ok(EncryptedMessage {
        kind: EncryptedType::PkMsg,
        ciphertext: encode_pre_key_signal_message(&PreKeySignalMessage {
            pre_key_id: pending.pre_key_id,
            base_key: pending.base_key.clone(),
            identity_key: local.identity_key.clone(),
            message,
            registration_id: local.registration_id,
            signed_pre_key_id: pending.signed_pre_key_id,
        }),
    })
}

/// Decrypts a `msg`: tries each state, newest first; the state that works becomes the current one.
/// A failure leaves the record unchanged.
pub fn decrypt_signal_message(
    record: &mut SessionRecord,
    local: &mut LocalParty<'_>,
    serialized: &[u8],
) -> Result<Vec<u8>, SignalError> {
    let message = decode_signal_message(serialized)?;
    let mut errors = Vec::new();
    for index in 0..record.states.len() {
        let mut candidate = record.states[index].clone();
        match decrypt_on_state(&mut candidate, local, &message) {
            Ok(plaintext) => {
                record.promote_state(index, candidate);
                return Ok(plaintext);
            }
            Err(error) => errors.push(error),
        }
    }
    if errors.contains(&SignalError::MessageCounter) {
        return Err(SignalError::MessageCounter);
    }
    let first = errors
        .first()
        .map(|e| format!(": {e}"))
        .unwrap_or_default();
    Err(SignalError::invalid(format!(
        "No matching session for message ({} states){first}",
        record.states.len()
    )))
}

pub struct PreKeyDecryption {
    pub plaintext: Vec<u8>,
    pub created_state: bool,
}

/// Decrypts a `pkmsg`. `build_state` makes the responder state when no state has the message's base key.
pub fn decrypt_pre_key_signal_message(
    record: &mut SessionRecord,
    local: &mut LocalParty<'_>,
    message: &PreKeySignalMessage,
    build_state: impl FnOnce() -> Result<SessionState, SignalError>,
) -> Result<PreKeyDecryption, SignalError> {
    let inner = decode_signal_message(&message.message)?;
    if let Some(index) = record
        .states
        .iter()
        .position(|state| state.base_key == message.base_key)
    {
        let mut candidate = record.states[index].clone();
        let plaintext = decrypt_on_state(&mut candidate, local, &inner)?;
        record.promote_state(index, candidate);
        return Ok(PreKeyDecryption {
            plaintext,
            created_state: false,
        });
    }
    let mut state = build_state()?;
    let plaintext = decrypt_on_state(&mut state, local, &inner)?;
    record.add_current_state(state);
    Ok(PreKeyDecryption {
        plaintext,
        created_state: true,
    })
}

fn decrypt_on_state(
    state: &mut SessionState,
    local: &mut LocalParty<'_>,
    parsed: &ParsedSignalMessage,
) -> Result<Vec<u8>, SignalError> {
    let message = &parsed.message;
    let chain_index = match state
        .receiving
        .iter()
        .position(|chain| chain.ratchet_key == message.ratchet_key)
    {
        Some(index) => index,
        None => ratchet_step(state, local, message)?,
    };
    let seed = take_message_key(&mut state.receiving[chain_index], message.counter)?;
    let keys = message_keys(&seed);
    let mac = hmac_sha256_parts(
        &keys.mac_key,
        &[&state.remote_identity_key, &local.identity_key, &parsed.body],
    );
    if !constant_time_eq(&mac[..MAC_LENGTH], &parsed.mac) {
        return Err(SignalError::BadMac);
    }
    let plaintext = aes_cbc_decrypt(&keys.cipher_key, &keys.iv, &message.ciphertext)?;
    state.pending_pre_key = None;
    Ok(plaintext)
}

/// A DH ratchet step for a new remote ratchet key; returns the index of the new receiving chain.
fn ratchet_step(
    state: &mut SessionState,
    local: &mut LocalParty<'_>,
    message: &SignalMessage,
) -> Result<usize, SignalError> {
    if let Some(remote) = state.remote_ratchet_key.clone()
        && let Some(previous) = state
            .receiving
            .iter_mut()
            .find(|chain| chain.ratchet_key == remote)
        && previous.chain_key.is_some()
    {
        if message.previous_counter >= previous.next_index {
            derive_up_to(previous, message.previous_counter)?;
        }
        previous.chain_key = None;
    }

    let receiving = root_step(
        &state.root_key,
        &shared_key(&state.local_ratchet.private_key, &message.ratchet_key)?,
    );
    state.receiving.push(ReceivingChain {
        ratchet_key: message.ratchet_key.clone(),
        chain_key: Some(receiving.chain_key),
        next_index: 0,
        skipped: IndexMap::new(),
    });
    if state.receiving.len() > MAX_RECEIVING_CHAINS {
        state.receiving.remove(0);
    }

    if let Some(sending) = &state.sending {
        state.previous_counter = sending.next_index.saturating_sub(1);
    }
    let ratchet_key = (local.new_key_pair)();
    let sending = root_step(
        &receiving.root_key,
        &shared_key(&ratchet_key.private, &message.ratchet_key)?,
    );
    state.root_key = sending.root_key;
    state.local_ratchet = RatchetKeyPair {
        public_key: with_key_type(&ratchet_key.public)?.to_vec(),
        private_key: ratchet_key.private.to_vec(),
    };
    state.sending = Some(SendingChain {
        chain_key: sending.chain_key,
        next_index: 0,
    });
    state.remote_ratchet_key = Some(message.ratchet_key.clone());
    Ok(state.receiving.len() - 1)
}

fn take_message_key(chain: &mut ReceivingChain, counter: u32) -> Result<Vec<u8>, SignalError> {
    if counter >= chain.next_index {
        derive_up_to(chain, counter)?;
    }
    chain
        .skipped
        .shift_remove(&counter)
        .ok_or(SignalError::MessageCounter)
}

fn derive_up_to(chain: &mut ReceivingChain, index: u32) -> Result<(), SignalError> {
    let Some(mut chain_key) = chain.chain_key.clone() else {
        return Err(SignalError::MessageCounter);
    };
    if index as i64 - (chain.next_index as i64 - 1) > MAX_FORWARD_JUMP as i64 {
        return Err(SignalError::invalid(format!(
            "Message counter {index} is too far ahead of the chain (at {})",
            chain.next_index
        )));
    }
    while chain.next_index <= index {
        let step = chain_step(&chain_key);
        chain.skipped.insert(chain.next_index, step.seed);
        chain_key = step.next;
        chain.next_index += 1;
    }
    chain.chain_key = Some(chain_key);
    while chain.skipped.len() > MAX_SKIPPED_MESSAGE_KEYS {
        chain.skipped.shift_remove_index(0);
    }
    Ok(())
}
