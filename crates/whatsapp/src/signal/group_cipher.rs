//! Group messages with sender keys (`signal/group-cipher.ts`).
use super::SignalError;
use super::kdf::{chain_step, sender_message_keys};
use super::messages::{
    SenderKeyDistributionMessage, SenderKeyMessage, decode_sender_key_distribution_message,
    decode_sender_key_message, encode_sender_key_distribution_message,
    encode_sender_key_message_body,
};
use super::sender_key_record::{
    MAX_SENDER_FORWARD_JUMP, MAX_SENDER_KEY_STATES, MAX_SENDER_MESSAGE_KEYS, SenderKeyRecord,
    SenderKeyState,
};
use crate::crypto::{
    KeyPair, aes_cbc_decrypt, aes_cbc_encrypt, generate_key_pair, random_bytes, sign, verify,
    with_key_type,
};
use indexmap::IndexMap;
use rand::Rng;

pub struct OwnSenderKeyInput {
    pub key_id: u32,
    pub iteration: u32,
    pub chain_key: Vec<u8>,
    pub signing_key_pair: KeyPair,
}

pub fn create_own_sender_key(input: Option<OwnSenderKeyInput>) -> Result<SenderKeyRecord, SignalError> {
    let (key_id, iteration, chain_key, signing) = match input {
        Some(input) => (
            input.key_id,
            input.iteration,
            input.chain_key,
            input.signing_key_pair,
        ),
        None => (
            rand::rngs::OsRng.gen_range(0..(1u32 << 31) - 1),
            0,
            random_bytes::<32>().to_vec(),
            generate_key_pair(),
        ),
    };
    Ok(SenderKeyRecord {
        states: vec![SenderKeyState {
            key_id,
            iteration,
            chain_key,
            signing_public_key: with_key_type(&signing.public)?.to_vec(),
            signing_private_key: Some(signing.private.to_vec()),
            skipped: IndexMap::new(),
        }],
    })
}

pub fn is_own_sender_key(record: &SenderKeyRecord) -> bool {
    record
        .states
        .last()
        .is_some_and(|state| state.signing_private_key.is_some())
}

fn own_state(record: &mut SenderKeyRecord) -> Result<&mut SenderKeyState, SignalError> {
    record
        .states
        .last_mut()
        .ok_or_else(|| SignalError::invalid("Sender key record is empty"))
}

pub fn create_distribution_message(record: &mut SenderKeyRecord) -> Result<Vec<u8>, SignalError> {
    let state = own_state(record)?;
    Ok(encode_sender_key_distribution_message(
        &SenderKeyDistributionMessage {
            key_id: state.key_id,
            iteration: state.iteration,
            chain_key: state.chain_key.clone(),
            signing_key: state.signing_public_key.clone(),
        },
    ))
}

pub fn process_distribution_message(
    record: Option<SenderKeyRecord>,
    serialized: &[u8],
) -> Result<SenderKeyRecord, SignalError> {
    let message = decode_sender_key_distribution_message(serialized)?;
    let mut states = record.map(|r| r.states).unwrap_or_default();
    let known = states.iter().any(|state| {
        state.key_id == message.key_id && state.signing_public_key == message.signing_key
    });
    if known {
        return Ok(SenderKeyRecord { states });
    }
    states.push(SenderKeyState {
        key_id: message.key_id,
        iteration: message.iteration,
        chain_key: message.chain_key,
        signing_public_key: message.signing_key,
        signing_private_key: None,
        skipped: IndexMap::new(),
    });
    let excess = states.len().saturating_sub(MAX_SENDER_KEY_STATES);
    states.drain(..excess);
    Ok(SenderKeyRecord { states })
}

pub fn encrypt_group_message(
    record: &mut SenderKeyRecord,
    plaintext: &[u8],
) -> Result<Vec<u8>, SignalError> {
    let state = own_state(record)?;
    let Some(signing_private_key) = state.signing_private_key.clone() else {
        return Err(SignalError::invalid(
            "Sender key has no signing private key",
        ));
    };
    let step = chain_step(&state.chain_key);
    let keys = sender_message_keys(&step.seed);
    let signed = encode_sender_key_message_body(&SenderKeyMessage {
        key_id: state.key_id,
        iteration: state.iteration,
        ciphertext: aes_cbc_encrypt(&keys.cipher_key, &keys.iv, plaintext)?,
    });
    state.chain_key = step.next;
    state.iteration += 1;
    let signature = sign(&signing_private_key, &signed)?;
    let mut out = signed;
    out.extend_from_slice(&signature);
    Ok(out)
}

/// Decrypts a sender key message. A failure leaves the record unchanged.
pub fn decrypt_group_message(
    record: &mut SenderKeyRecord,
    serialized: &[u8],
) -> Result<Vec<u8>, SignalError> {
    let parsed = decode_sender_key_message(serialized)?;
    let message = &parsed.message;
    let Some(index) = record
        .states
        .iter()
        .rposition(|state| state.key_id == message.key_id)
    else {
        return Err(SignalError::invalid(format!(
            "No sender key state for key ID {}",
            message.key_id
        )));
    };
    let found = &record.states[index];
    if !verify(&found.signing_public_key, &parsed.signed, &parsed.signature) {
        return Err(SignalError::invalid(
            "Invalid sender key message signature",
        ));
    }
    let mut state = found.clone();
    let seed = take_sender_message_key(&mut state, message.iteration)?;
    let keys = sender_message_keys(&seed);
    let plaintext = aes_cbc_decrypt(&keys.cipher_key, &keys.iv, &message.ciphertext)?;
    record.states[index] = state;
    Ok(plaintext)
}

fn take_sender_message_key(state: &mut SenderKeyState, iteration: u32) -> Result<Vec<u8>, SignalError> {
    if iteration < state.iteration {
        return state
            .skipped
            .shift_remove(&iteration)
            .ok_or(SignalError::MessageCounter);
    }
    if iteration - state.iteration > MAX_SENDER_FORWARD_JUMP {
        return Err(SignalError::invalid(format!(
            "Sender key iteration {iteration} is too far ahead of the chain (at {})",
            state.iteration
        )));
    }
    let mut chain_key = state.chain_key.clone();
    while state.iteration < iteration {
        let step = chain_step(&chain_key);
        state.skipped.insert(state.iteration, step.seed);
        chain_key = step.next;
        state.iteration += 1;
    }
    while state.skipped.len() > MAX_SENDER_MESSAGE_KEYS {
        state.skipped.shift_remove_index(0);
    }
    let step = chain_step(&chain_key);
    state.chain_key = step.next;
    state.iteration = iteration + 1;
    Ok(step.seed)
}
