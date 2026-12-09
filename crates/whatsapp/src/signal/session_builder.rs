//! X3DH session set-up (`signal/session-builder.ts`).
use super::SignalError;
use super::kdf::{initial_root_key, root_step};
use super::messages::PreKeySignalMessage;
use super::session_record::{PendingPreKey, RatchetKeyPair, SendingChain, SessionState};
use crate::crypto::{KeyPair, shared_key, verify, with_key_type};

/// Where new ratchet and base keys come from (random in the app, fixed in the vectors).
pub type KeyPairSource<'a> = &'a mut dyn FnMut() -> KeyPair;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedPreKeyPublic {
    pub key_id: u32,
    pub public_key: Vec<u8>,
    pub signature: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreKeyPublic {
    pub key_id: u32,
    pub public_key: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreKeyBundle {
    pub registration_id: u32,
    pub identity_key: Vec<u8>,
    pub signed_pre_key: SignedPreKeyPublic,
    pub pre_key: Option<PreKeyPublic>,
}

const DISCONTINUITY: [u8; 32] = [0xff; 32];

pub fn initiate_session(
    identity_private_key: &[u8],
    bundle: &PreKeyBundle,
    new_key_pair: KeyPairSource<'_>,
) -> Result<SessionState, SignalError> {
    let signed_pre_key = with_key_type(&bundle.signed_pre_key.public_key)?;
    if !verify(
        &bundle.identity_key,
        &signed_pre_key,
        &bundle.signed_pre_key.signature,
    ) {
        return Err(SignalError::InvalidSignedPreKey);
    }
    let pre_key = bundle.pre_key.as_ref().filter(|key| key.key_id != 0);
    let base_key = new_key_pair();
    let ratchet_key = new_key_pair();

    let mut secret = DISCONTINUITY.to_vec();
    secret.extend(shared_key(identity_private_key, &signed_pre_key)?);
    secret.extend(shared_key(&base_key.private, &bundle.identity_key)?);
    secret.extend(shared_key(&base_key.private, &signed_pre_key)?);
    if let Some(pre_key) = pre_key {
        secret.extend(shared_key(&base_key.private, &pre_key.public_key)?);
    }
    let sending = root_step(
        &initial_root_key(&secret),
        &shared_key(&ratchet_key.private, &signed_pre_key)?,
    );
    let base_key_public = with_key_type(&base_key.public)?.to_vec();
    Ok(SessionState {
        remote_identity_key: with_key_type(&bundle.identity_key)?.to_vec(),
        remote_registration_id: bundle.registration_id,
        base_key: base_key_public.clone(),
        root_key: sending.root_key,
        local_ratchet: RatchetKeyPair {
            public_key: with_key_type(&ratchet_key.public)?.to_vec(),
            private_key: ratchet_key.private.to_vec(),
        },
        remote_ratchet_key: Some(signed_pre_key.to_vec()),
        previous_counter: 0,
        sending: Some(SendingChain {
            chain_key: sending.chain_key,
            next_index: 0,
        }),
        receiving: Vec::new(),
        pending_pre_key: Some(PendingPreKey {
            signed_pre_key_id: bundle.signed_pre_key.key_id,
            pre_key_id: pre_key.map(|key| key.key_id),
            base_key: base_key_public,
        }),
    })
}

pub fn respond_session(
    identity_private_key: &[u8],
    signed_pre_key: &KeyPair,
    one_time_pre_key: Option<&KeyPair>,
    message: &PreKeySignalMessage,
) -> Result<SessionState, SignalError> {
    if message.pre_key_id.is_none() != one_time_pre_key.is_none() {
        return Err(SignalError::invalid(
            "One-time prekey does not match the message",
        ));
    }
    let mut secret = DISCONTINUITY.to_vec();
    secret.extend(shared_key(&signed_pre_key.private, &message.identity_key)?);
    secret.extend(shared_key(identity_private_key, &message.base_key)?);
    secret.extend(shared_key(&signed_pre_key.private, &message.base_key)?);
    if let Some(one_time) = one_time_pre_key {
        secret.extend(shared_key(&one_time.private, &message.base_key)?);
    }
    Ok(SessionState {
        remote_identity_key: message.identity_key.clone(),
        remote_registration_id: message.registration_id,
        base_key: message.base_key.clone(),
        root_key: initial_root_key(&secret),
        local_ratchet: RatchetKeyPair {
            public_key: with_key_type(&signed_pre_key.public)?.to_vec(),
            private_key: signed_pre_key.private.to_vec(),
        },
        remote_ratchet_key: None,
        previous_counter: 0,
        sending: None,
        receiving: Vec::new(),
        pending_pre_key: None,
    })
}
