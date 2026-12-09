//! Key derivation (`signal/kdf.ts`).
use crate::crypto::{hkdf, hmac_sha256};

const ZERO_SALT: [u8; 32] = [0u8; 32];

pub fn initial_root_key(master_secret_input: &[u8]) -> Vec<u8> {
    hkdf(master_secret_input, 64, Some(&ZERO_SALT), b"WhisperText")[..32].to_vec()
}

pub struct RootStep {
    pub root_key: Vec<u8>,
    pub chain_key: Vec<u8>,
}

pub fn root_step(root_key: &[u8], dh_output: &[u8]) -> RootStep {
    let out = hkdf(dh_output, 64, Some(root_key), b"WhisperRatchet");
    RootStep {
        root_key: out[..32].to_vec(),
        chain_key: out[32..64].to_vec(),
    }
}

pub struct ChainStep {
    pub seed: Vec<u8>,
    pub next: Vec<u8>,
}

pub fn chain_step(chain_key: &[u8]) -> ChainStep {
    ChainStep {
        seed: hmac_sha256(chain_key, &[0x01]).to_vec(),
        next: hmac_sha256(chain_key, &[0x02]).to_vec(),
    }
}

pub struct MessageKeys {
    pub cipher_key: Vec<u8>,
    pub mac_key: Vec<u8>,
    pub iv: Vec<u8>,
}

pub fn message_keys(seed: &[u8]) -> MessageKeys {
    let out = hkdf(seed, 80, Some(&ZERO_SALT), b"WhisperMessageKeys");
    MessageKeys {
        cipher_key: out[..32].to_vec(),
        mac_key: out[32..64].to_vec(),
        iv: out[64..80].to_vec(),
    }
}

pub struct SenderMessageKeys {
    pub iv: Vec<u8>,
    pub cipher_key: Vec<u8>,
}

pub fn sender_message_keys(seed: &[u8]) -> SenderMessageKeys {
    let out = hkdf(seed, 48, Some(&ZERO_SALT), b"WhisperGroup");
    SenderMessageKeys {
        iv: out[..16].to_vec(),
        cipher_key: out[16..48].to_vec(),
    }
}
