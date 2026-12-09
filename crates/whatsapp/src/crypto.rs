//! Crypto primitives: Curve25519 (X25519 and XEdDSA signatures), AES (CBC, CTR, GCM), HKDF, HMAC, SHA-256,
//! PBKDF2. The curve code follows `packages/whatsapp/src/signal/curve.ts` (CodeBot's clean-room code);
//! the AES helpers follow `Utils/crypto.ts` of Baileys (MIT).
use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, StreamCipher, block_padding::Pkcs7};
use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit};
use curve25519_dalek::constants::ED25519_BASEPOINT_TABLE;
use curve25519_dalek::edwards::{CompressedEdwardsY, EdwardsPoint};
use curve25519_dalek::montgomery::MontgomeryPoint;
use curve25519_dalek::scalar::Scalar;
use curve25519_dalek::traits::IsIdentity;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256, Sha512};
use subtle::ConstantTimeEq;

pub const DJB_KEY_TYPE: u8 = 0x05;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CryptoError {
    #[error("invalid Curve25519 public key ({0} bytes)")]
    PublicKey(usize),
    #[error("invalid Curve25519 private key ({0} bytes)")]
    PrivateKey(usize),
    #[error("decryption failed")]
    Decrypt,
    #[error("bad key or IV length")]
    Length,
}

/// A Curve25519 key pair. `public` is 32 bytes (no type byte), as Baileys' `Curve.generateKeyPair` returns it.
#[derive(Clone, PartialEq, Eq)]
pub struct KeyPair {
    pub public: [u8; 32],
    pub private: [u8; 32],
}

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyPair")
            .field("public", &hex::encode(self.public))
            .finish_non_exhaustive()
    }
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    rand::rngs::OsRng.fill_bytes(&mut out);
    out
}

pub fn random_vec(n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n];
    rand::rngs::OsRng.fill_bytes(&mut out);
    out
}

fn clamp(mut key: [u8; 32]) -> [u8; 32] {
    key[0] &= 0xf8;
    key[31] = (key[31] & 0x7f) | 0x40;
    key
}

fn private_array(private: &[u8]) -> Result<[u8; 32], CryptoError> {
    private
        .try_into()
        .map_err(|_| CryptoError::PrivateKey(private.len()))
}

/// Strips the 0x05 type byte of a 33-byte key; a 32-byte key is taken as it is.
pub fn strip_key_type(public: &[u8]) -> Result<[u8; 32], CryptoError> {
    match public.len() {
        32 => Ok(public.try_into().expect("32 bytes")),
        33 if public[0] == DJB_KEY_TYPE => Ok(public[1..].try_into().expect("32 bytes")),
        n => Err(CryptoError::PublicKey(n)),
    }
}

/// The 33-byte form with the 0x05 type byte (`withKeyType`, `generateSignalPubKey`).
pub fn with_key_type(public: &[u8]) -> Result<[u8; 33], CryptoError> {
    let raw = strip_key_type(public)?;
    let mut out = [0u8; 33];
    out[0] = DJB_KEY_TYPE;
    out[1..].copy_from_slice(&raw);
    Ok(out)
}

/// `generateKeyPair`: a clamped random private key and its X25519 public key.
pub fn generate_key_pair() -> KeyPair {
    let private = clamp(random_bytes::<32>());
    KeyPair {
        public: MontgomeryPoint::mul_base_clamped(private).to_bytes(),
        private,
    }
}

/// `publicKeyOf`.
pub fn public_key_of(private: &[u8]) -> Result<[u8; 32], CryptoError> {
    Ok(MontgomeryPoint::mul_base_clamped(private_array(private)?).to_bytes())
}

/// `sharedKey`: X25519 with a clamped private key. The public key may carry the type byte.
pub fn shared_key(private: &[u8], public: &[u8]) -> Result<[u8; 32], CryptoError> {
    let private = private_array(private)?;
    let public = strip_key_type(public)?;
    Ok(MontgomeryPoint(public).mul_clamped(private).to_bytes())
}

/// XEdDSA signature (`sign` of curve.ts): 64 bytes, R || s, with random nonce data.
pub fn sign(private: &[u8], message: &[u8]) -> Result<[u8; 64], CryptoError> {
    sign_with_random(private, message, &random_bytes::<64>())
}

pub fn sign_with_random(
    private: &[u8],
    message: &[u8],
    random: &[u8; 64],
) -> Result<[u8; 64], CryptoError> {
    let clamped = clamp(private_array(private)?);
    let k = Scalar::from_bytes_mod_order(clamped);
    let edwards = (ED25519_BASEPOINT_TABLE * &k).compress().to_bytes();
    let negate = edwards[31] & 0x80 != 0;
    let a = if negate { -k } else { k };
    let mut public = edwards;
    public[31] &= 0x7f;

    let mut prefix = [0xffu8; 32];
    prefix[0] = 0xfe;
    let mut hasher = Sha512::new();
    hasher.update(prefix);
    hasher.update(a.to_bytes());
    hasher.update(message);
    hasher.update(random);
    let r = Scalar::from_bytes_mod_order_wide(&hasher.finalize().into());
    let encoded_r = (ED25519_BASEPOINT_TABLE * &r).compress().to_bytes();
    let mut hasher = Sha512::new();
    hasher.update(encoded_r);
    hasher.update(public);
    hasher.update(message);
    let h = Scalar::from_bytes_mod_order_wide(&hasher.finalize().into());
    let s = r + h * a;
    let mut out = [0u8; 64];
    out[..32].copy_from_slice(&encoded_r);
    out[32..].copy_from_slice(&s.to_bytes());
    Ok(out)
}

/// Is the little-endian field element (top bit ignored) below p = 2^255 - 19?
fn canonical_field(bytes: &[u8; 32]) -> bool {
    let mut value = *bytes;
    value[31] &= 0x7f;
    // p = 0x7fff...ffed (little endian: ed ff .. ff 7f)
    let mut p = [0xffu8; 32];
    p[0] = 0xed;
    p[31] = 0x7f;
    for i in (0..32).rev() {
        if value[i] < p[i] {
            return true;
        }
        if value[i] > p[i] {
            return false;
        }
    }
    false
}

fn decompress_strict(bytes: &[u8; 32]) -> Option<EdwardsPoint> {
    if !canonical_field(bytes) {
        return None;
    }
    CompressedEdwardsY(*bytes).decompress()
}

/// XEdDSA verification (`verify` of curve.ts): the Montgomery key becomes the Edwards key with the sign bit
/// of the signature, then a strict Ed25519 check (canonical encodings, s < L, cofactored equation).
pub fn verify(public: &[u8], message: &[u8], signature: &[u8]) -> bool {
    if signature.len() != 64 {
        return false;
    }
    let Ok(u_bytes) = strip_key_type(public) else {
        return false;
    };
    let mut u_bytes = u_bytes;
    u_bytes[31] &= 0x7f;
    let sign_bit = signature[63] & 0x80;
    // y = (u - 1) / (u + 1), with the sign bit of the signature; u = -1 has no Edwards point.
    let Some(a) = MontgomeryPoint(u_bytes).to_edwards(sign_bit >> 7) else {
        return false;
    };
    let edwards = a.compress().to_bytes();
    if edwards[31] & 0x80 != sign_bit {
        // x = 0 with the sign bit set: not a valid encoding.
        return false;
    }
    let mut fixed = [0u8; 64];
    fixed.copy_from_slice(signature);
    fixed[63] &= 0x7f;
    if fixed[63] & 0xe0 != 0 {
        return false;
    }
    let r_bytes: [u8; 32] = fixed[..32].try_into().expect("32 bytes");
    let Some(r) = decompress_strict(&r_bytes) else {
        return false;
    };
    let s_bytes: [u8; 32] = fixed[32..].try_into().expect("32 bytes");
    let Some(s) = Option::<Scalar>::from(Scalar::from_canonical_bytes(s_bytes)) else {
        return false;
    };
    let mut hasher = Sha512::new();
    hasher.update(r_bytes);
    hasher.update(edwards);
    hasher.update(message);
    let k = Scalar::from_bytes_mod_order_wide(&hasher.finalize().into());
    let check = r + a * k - EdwardsPoint::mul_base(&s);
    check.mul_by_cofactor().is_identity()
}

/// `signedKeyPair`: a new key pair and the signature of its 33-byte public key by the identity key.
pub fn signed_key_pair(identity_private: &[u8], key_id: u32) -> Result<SignedKeyPair, CryptoError> {
    let key_pair = generate_key_pair();
    let signature = sign(identity_private, &with_key_type(&key_pair.public)?)?;
    Ok(SignedKeyPair {
        key_pair,
        signature: signature.to_vec(),
        key_id,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedKeyPair {
    pub key_pair: KeyPair,
    pub signature: Vec<u8>,
    pub key_id: u32,
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub fn sha256_parts(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

pub fn hmac_sha256_parts(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

pub fn hmac_sha512(key: &[u8], data: &[u8]) -> [u8; 64] {
    let mut mac = <Hmac<Sha512> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

/// HKDF-SHA256 (RFC 5869). An absent salt is the empty salt (which HKDF treats as zeros).
pub fn hkdf(input: &[u8], length: usize, salt: Option<&[u8]>, info: &[u8]) -> Vec<u8> {
    let hk = hkdf::Hkdf::<Sha256>::new(salt, input);
    let mut out = vec![0u8; length];
    hk.expand(info, &mut out).expect("HKDF length within 255 blocks");
    out
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;
type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;
type Aes256Ctr = ctr::Ctr128BE<aes::Aes256>;

/// AES-256-CBC with PKCS#7 padding.
pub fn aes_cbc_encrypt(key: &[u8], iv: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let cipher = Aes256CbcEnc::new_from_slices(key, iv).map_err(|_| CryptoError::Length)?;
    Ok(cipher.encrypt_padded_vec_mut::<Pkcs7>(plaintext))
}

pub fn aes_cbc_decrypt(key: &[u8], iv: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let cipher = Aes256CbcDec::new_from_slices(key, iv).map_err(|_| CryptoError::Length)?;
    cipher
        .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
        .map_err(|_| CryptoError::Decrypt)
}

/// `aesDecrypt`: the IV is the first 16 bytes.
pub fn aes_cbc_decrypt_prefixed(key: &[u8], data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if data.len() < 16 {
        return Err(CryptoError::Decrypt);
    }
    aes_cbc_decrypt(key, &data[..16], &data[16..])
}

/// `aesEncrypt`: a random IV is put before the ciphertext.
pub fn aes_cbc_encrypt_prefixed(key: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let iv = random_bytes::<16>();
    let mut out = iv.to_vec();
    out.extend(aes_cbc_encrypt(key, &iv, plaintext)?);
    Ok(out)
}

/// AES-256-CTR (the same function encrypts and decrypts).
pub fn aes_ctr(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let mut cipher = Aes256Ctr::new_from_slices(key, iv).map_err(|_| CryptoError::Length)?;
    let mut out = data.to_vec();
    cipher.apply_keystream(&mut out);
    Ok(out)
}

/// AES-256-GCM; the 16-byte tag follows the ciphertext.
pub fn aes_gcm_encrypt(key: &[u8], iv: &[u8], plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if iv.len() != 12 {
        return Err(CryptoError::Length);
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| CryptoError::Length)?;
    cipher
        .encrypt(iv.into(), Payload { msg: plaintext, aad })
        .map_err(|_| CryptoError::Decrypt)
}

pub fn aes_gcm_decrypt(key: &[u8], iv: &[u8], ciphertext: &[u8], aad: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if iv.len() != 12 {
        return Err(CryptoError::Length);
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| CryptoError::Length)?;
    cipher
        .decrypt(iv.into(), Payload { msg: ciphertext, aad })
        .map_err(|_| CryptoError::Decrypt)
}

/// `derivePairingCodeKey`: PBKDF2-HMAC-SHA256, 131072 rounds, 32 bytes.
pub fn derive_pairing_code_key(code: &str, salt: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(code.as_bytes(), salt, 2 << 16, &mut out);
    out
}
