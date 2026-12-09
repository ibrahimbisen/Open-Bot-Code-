//! The Noise XX handshake and the framed transport (`Utils/noise-handler.ts` of Baileys).
use crate::crypto::{
    CryptoError, KeyPair, aes_gcm_decrypt, aes_gcm_encrypt, hkdf, sha256, sha256_parts, shared_key,
    verify,
};
use crate::proto;
use prost::Message;

pub const NOISE_MODE: &[u8; 32] = b"Noise_XX_25519_AESGCM_SHA256\0\0\0\0";
pub const DICT_VERSION: u8 = 3;
pub const NOISE_WA_HEADER: [u8; 4] = [87, 65, 6, DICT_VERSION];

/// `WA_CERT_DETAILS`: the long-term root key of WhatsApp's noise certificates.
pub const WA_CERT_SERIAL: u32 = 0;
pub const WA_CERT_PUBLIC_KEY: [u8; 32] = [
    0x14, 0x23, 0x75, 0x57, 0x4d, 0x0a, 0x58, 0x71, 0x66, 0xaa, 0xe7, 0x1e, 0xbe, 0x51, 0x64, 0x37,
    0xc4, 0xa2, 0x8b, 0x73, 0xe3, 0x69, 0x5c, 0x6c, 0xe1, 0xf7, 0xf9, 0x54, 0x5d, 0xa8, 0xee, 0x6b,
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NoiseError {
    #[error("invalid noise leaf certificate")]
    Leaf,
    #[error("invalid noise intermediate certificate")]
    Intermediate,
    #[error("noise certificate signature invalid")]
    LeafSignature,
    #[error("noise intermediate certificate signature invalid")]
    IntermediateSignature,
    #[error("certification match failed")]
    Serial,
    #[error("bad server hello")]
    ServerHello,
    #[error("noise decryption failed")]
    Decrypt,
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}

fn iv(counter: u32) -> [u8; 12] {
    let mut iv = [0u8; 12];
    iv[8..].copy_from_slice(&counter.to_be_bytes());
    iv
}

/// The handshake state before the transport keys exist.
pub struct NoiseHandshake {
    ephemeral: KeyPair,
    hash: [u8; 32],
    salt: [u8; 32],
    enc_key: [u8; 32],
    dec_key: [u8; 32],
    counter: u32,
    /// The root key the intermediate certificate must be signed with (WhatsApp's; a test key in tests).
    root_key: [u8; 32],
}

impl NoiseHandshake {
    pub fn new(ephemeral: KeyPair, header: &[u8], root_key: [u8; 32]) -> Self {
        let hash = *NOISE_MODE;
        let mut state = NoiseHandshake {
            ephemeral,
            hash,
            salt: hash,
            enc_key: hash,
            dec_key: hash,
            counter: 0,
            root_key,
        };
        state.authenticate(header);
        let public = state.ephemeral.public;
        state.authenticate(&public);
        state
    }

    pub fn ephemeral_public(&self) -> [u8; 32] {
        self.ephemeral.public
    }

    pub fn authenticate(&mut self, data: &[u8]) {
        self.hash = sha256_parts(&[&self.hash, data]);
    }

    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        let out = aes_gcm_encrypt(&self.enc_key, &iv(self.counter), plaintext, &self.hash)?;
        self.counter += 1;
        self.authenticate(&out);
        Ok(out)
    }

    pub fn decrypt(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        let out = aes_gcm_decrypt(&self.dec_key, &iv(self.counter), ciphertext, &self.hash)
            .map_err(|_| NoiseError::Decrypt)?;
        self.counter += 1;
        self.authenticate(ciphertext);
        Ok(out)
    }

    pub fn mix_into_key(&mut self, data: &[u8]) {
        let key = hkdf(data, 64, Some(&self.salt), b"");
        self.salt.copy_from_slice(&key[..32]);
        self.enc_key.copy_from_slice(&key[32..]);
        self.dec_key.copy_from_slice(&key[32..]);
        self.counter = 0;
    }

    /// `processHandshake`: reads the server hello, checks the certificate chain, and returns the encrypted
    /// static key of this device (the `static` of the client finish).
    pub fn process_server_hello(
        &mut self,
        hello: &proto::handshake_message::ServerHello,
        noise_key: &KeyPair,
    ) -> Result<Vec<u8>, NoiseError> {
        let ephemeral = hello.ephemeral.as_deref().ok_or(NoiseError::ServerHello)?;
        let static_enc = hello.r#static.as_deref().ok_or(NoiseError::ServerHello)?;
        let payload = hello.payload.as_deref().ok_or(NoiseError::ServerHello)?;
        self.authenticate(ephemeral);
        let shared = shared_key(&self.ephemeral.private, ephemeral)?;
        self.mix_into_key(&shared);
        let static_key = self.decrypt(static_enc)?;
        let shared = shared_key(&self.ephemeral.private, &static_key)?;
        self.mix_into_key(&shared);
        let cert = self.decrypt(payload)?;
        let chain = proto::CertChain::decode(cert.as_slice()).map_err(|_| NoiseError::Leaf)?;
        let leaf = chain.leaf.as_ref().ok_or(NoiseError::Leaf)?;
        let (Some(leaf_details), Some(leaf_signature)) = (&leaf.details, &leaf.signature) else {
            return Err(NoiseError::Leaf);
        };
        let intermediate = chain.intermediate.as_ref().ok_or(NoiseError::Intermediate)?;
        let (Some(inter_details), Some(inter_signature)) =
            (&intermediate.details, &intermediate.signature)
        else {
            return Err(NoiseError::Intermediate);
        };
        let details = proto::cert_chain::noise_certificate::Details::decode(inter_details.as_slice())
            .map_err(|_| NoiseError::Intermediate)?;
        let key = details.key.as_deref().unwrap_or_default();
        if !verify(key, leaf_details, leaf_signature) {
            return Err(NoiseError::LeafSignature);
        }
        if !verify(&self.root_key, inter_details, inter_signature) {
            return Err(NoiseError::IntermediateSignature);
        }
        if details.issuer_serial.unwrap_or(0) != WA_CERT_SERIAL {
            return Err(NoiseError::Serial);
        }
        let key_enc = self.encrypt(&noise_key.public)?;
        let shared = shared_key(&noise_key.private, ephemeral)?;
        self.mix_into_key(&shared);
        Ok(key_enc)
    }

    /// `finishInit`: the transport keys.
    pub fn finish(self) -> (TransportWriter, TransportReader) {
        let key = hkdf(&[], 64, Some(&self.salt), b"");
        let mut write = [0u8; 32];
        let mut read = [0u8; 32];
        write.copy_from_slice(&key[..32]);
        read.copy_from_slice(&key[32..]);
        (
            TransportWriter {
                key: write,
                counter: 0,
            },
            TransportReader {
                key: read,
                counter: 0,
            },
        )
    }
}

impl NoiseHandshake {
    /// The transport keys of the other side (the server): it writes with the key this side reads with.
    /// Used by the mock server of the tests.
    pub fn finish_responder(self) -> (TransportWriter, TransportReader) {
        let (writer, reader) = self.finish();
        (
            TransportWriter {
                key: reader.key,
                counter: 0,
            },
            TransportReader {
                key: writer.key,
                counter: 0,
            },
        )
    }
}

pub struct TransportWriter {
    key: [u8; 32],
    counter: u32,
}

impl TransportWriter {
    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        let out = aes_gcm_encrypt(&self.key, &iv(self.counter), plaintext, &[])?;
        self.counter = self.counter.wrapping_add(1);
        Ok(out)
    }
}

pub struct TransportReader {
    key: [u8; 32],
    counter: u32,
}

impl TransportReader {
    pub fn decrypt(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        let out = aes_gcm_decrypt(&self.key, &iv(self.counter), ciphertext, &[])
            .map_err(|_| NoiseError::Decrypt)?;
        self.counter = self.counter.wrapping_add(1);
        Ok(out)
    }
}

/// The intro sent before the first frame: the WA header, with the routing info before it when there is one.
pub fn intro_header(routing_info: Option<&[u8]>) -> Vec<u8> {
    match routing_info {
        Some(routing) => {
            let mut out = Vec::with_capacity(7 + routing.len() + NOISE_WA_HEADER.len());
            out.extend_from_slice(b"ED");
            out.push(0);
            out.push(1);
            out.push((routing.len() >> 16) as u8);
            out.extend_from_slice(&((routing.len() & 65535) as u16).to_be_bytes());
            out.extend_from_slice(routing);
            out.extend_from_slice(&NOISE_WA_HEADER);
            out
        }
        None => NOISE_WA_HEADER.to_vec(),
    }
}

/// Puts the 3-byte length in front of a frame (and the intro before the first one).
pub struct FrameEncoder {
    intro: Option<Vec<u8>>,
}

impl FrameEncoder {
    pub fn new(routing_info: Option<&[u8]>) -> Self {
        FrameEncoder {
            intro: Some(intro_header(routing_info)),
        }
    }

    pub fn encode(&mut self, data: &[u8]) -> Vec<u8> {
        let mut out = self.intro.take().unwrap_or_default();
        let len = data.len();
        out.push(((len >> 16) & 0xff) as u8);
        out.push(((len >> 8) & 0xff) as u8);
        out.push((len & 0xff) as u8);
        out.extend_from_slice(data);
        out
    }
}

/// Splits the incoming byte stream into frames.
#[derive(Default)]
pub struct FrameDecoder {
    buffer: Vec<u8>,
}

impl FrameDecoder {
    pub fn push(&mut self, data: &[u8]) {
        self.buffer.extend_from_slice(data);
    }

    pub fn next_frame(&mut self) -> Option<Vec<u8>> {
        if self.buffer.len() < 3 {
            return None;
        }
        let size = ((self.buffer[0] as usize) << 16)
            | ((self.buffer[1] as usize) << 8)
            | self.buffer[2] as usize;
        if self.buffer.len() < size + 3 {
            return None;
        }
        let frame = self.buffer[3..size + 3].to_vec();
        self.buffer.drain(..size + 3);
        Some(frame)
    }
}

/// `sha256` re-exported for the handshake tests.
pub fn hash(data: &[u8]) -> [u8; 32] {
    sha256(data)
}
