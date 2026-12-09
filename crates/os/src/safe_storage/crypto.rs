//! The byte formats: Chromium OSCrypt (`v10` / `v11`, what Electron `safeStorage` writes) and the app's `obk1` key
//! file format (`secret-storage-cipher.ts`). Pure functions; the key sources are in the sibling modules.
use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use rand::RngCore;

type CbcEnc = cbc::Encryptor<aes::Aes128>;
type CbcDec = cbc::Decryptor<aes::Aes128>;

/// `kObfuscationPrefixV10` / `kEncryptionVersionPrefix`.
pub const V10: &[u8; 3] = b"v10";
/// `kObfuscationPrefixV11` (Linux, key from the system keyring).
pub const V11: &[u8; 3] = b"v11";
/// The CBC IV of macOS and Linux OSCrypt: 16 spaces.
const CBC_IV: [u8; 16] = [b' '; 16];
const SALT: &[u8] = b"saltysalt";
/// macOS `kIterations`.
pub const MAC_ITERATIONS: u32 = 1003;
/// Linux `kParams.iterations`.
pub const LINUX_ITERATIONS: u32 = 1;
/// Windows nonce (`kNonceLength`) and the AES-GCM tag.
pub const NONCE_BYTES: usize = 12;
pub const TAG_BYTES: usize = 16;

/// Linux `kV10Key`: PBKDF2-HMAC-SHA1("peanuts", "saltysalt", 1, 16).
pub const LINUX_V10_KEY: [u8; 16] = [0xfd, 0x62, 0x1f, 0xe5, 0xa2, 0xb4, 0x02, 0x53, 0x9d, 0xfa, 0x14, 0x7c, 0xa9, 0x27, 0x27, 0x78];
/// Linux `kEmptyKey`: PBKDF2-HMAC-SHA1("", "saltysalt", 1, 16), tried when the real key fails (crbug.com/40055416).
pub const LINUX_EMPTY_KEY: [u8; 16] = [0xd0, 0xd0, 0xec, 0x9c, 0x7d, 0x77, 0xd4, 0x3a, 0xc5, 0x41, 0x87, 0xfa, 0x48, 0x18, 0xd1, 0x7f];

/// `crypto::kdf::Pbkdf2HmacSha1(password, "saltysalt", iterations)` with a 16-byte result (AES-128).
pub fn derive_key(password: &[u8], iterations: u32) -> [u8; 16] {
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, SALT, iterations, &mut key);
    key
}

/// `crypto::aes_cbc::Encrypt(key, kIv, plaintext)`: AES-128-CBC with PKCS#7 padding.
pub fn cbc_encrypt(key: &[u8; 16], plain: &[u8]) -> Vec<u8> {
    CbcEnc::new(key.into(), &CBC_IV.into()).encrypt_padded_vec_mut::<Pkcs7>(plain)
}

/// `crypto::aes_cbc::Decrypt`: None when the length is not a whole number of blocks or the padding is wrong.
pub fn cbc_decrypt(key: &[u8; 16], body: &[u8]) -> Option<Vec<u8>> {
    if body.is_empty() || !body.len().is_multiple_of(16) {
        return None;
    }
    CbcDec::new(key.into(), &CBC_IV.into()).decrypt_padded_vec_mut::<Pkcs7>(body).ok()
}

/// Windows `OSCryptImpl::EncryptString`: "v10" | nonce | AES-256-GCM(plaintext) | tag. `nonce` is for tests only.
pub fn gcm_seal(key: &[u8; 32], plain: &[u8], nonce: Option<[u8; NONCE_BYTES]>) -> Vec<u8> {
    let nonce = nonce.unwrap_or_else(random_nonce);
    let mut body = plain.to_vec();
    let tag = Aes256Gcm::new(key.into()).encrypt_in_place_detached(Nonce::from_slice(&nonce), b"", &mut body).expect("aes-gcm seal");
    let mut out = Vec::with_capacity(V10.len() + NONCE_BYTES + body.len() + TAG_BYTES);
    out.extend_from_slice(V10);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&body);
    out.extend_from_slice(&tag);
    out
}

/// Windows `OSCryptImpl::DecryptString` for a "v10" blob: `body` is what follows the prefix (nonce | sealed | tag).
/// None when it is too short or does not authenticate (`aead.Open` fails).
pub fn gcm_open(key: &[u8; 32], body: &[u8]) -> Option<Vec<u8>> {
    if body.len() < NONCE_BYTES + TAG_BYTES {
        return None;
    }
    let (nonce, rest) = body.split_at(NONCE_BYTES);
    let (sealed, tag) = rest.split_at(rest.len() - TAG_BYTES);
    let mut plain = sealed.to_vec();
    Aes256Gcm::new(key.into())
        .decrypt_in_place_detached(Nonce::from_slice(nonce), b"", &mut plain, Tag::from_slice(tag))
        .ok()
        .map(|()| plain)
}

fn random_nonce() -> [u8; NONCE_BYTES] {
    let mut nonce = [0u8; NONCE_BYTES];
    rand::rng().fill_bytes(&mut nonce);
    nonce
}

/// 16 random bytes as base64: the password Chromium makes for the Keychain, libsecret and KWallet.
pub fn random_password() -> String {
    use base64::Engine;
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// 32 random bytes: the Windows master key and the `obk1` file key.
pub fn random_key32() -> [u8; 32] {
    let mut key = [0u8; 32];
    rand::rng().fill_bytes(&mut key);
    key
}

// ---- obk1 (secret-storage-cipher.ts) -------------------------------------------------------------------------

/// `KEY_FILE_FORMAT`.
pub const OBK1: &[u8; 4] = b"obk1";
pub const OBK1_IV_BYTES: usize = 12;

/// `encrypt` with the file key: "obk1" | iv(12) | tag(16) | AES-256-GCM ciphertext. `iv` is for tests only.
pub fn obk1_seal(key: &[u8; 32], plain: &[u8], iv: Option<[u8; OBK1_IV_BYTES]>) -> Vec<u8> {
    let iv = iv.unwrap_or_else(random_nonce);
    let mut body = plain.to_vec();
    let tag = Aes256Gcm::new(key.into()).encrypt_in_place_detached(Nonce::from_slice(&iv), b"", &mut body).expect("aes-gcm seal");
    let mut out = Vec::with_capacity(OBK1.len() + OBK1_IV_BYTES + TAG_BYTES + body.len());
    out.extend_from_slice(OBK1);
    out.extend_from_slice(&iv);
    out.extend_from_slice(&tag);
    out.extend_from_slice(&body);
    out
}

/// `decrypt` of an `obk1` blob with Node's `createDecipheriv("aes-256-gcm")` rules and error texts. `blob` starts
/// with "obk1". Node takes the IV, tag and body by position, so a short blob fails on the IV or the tag length first.
pub fn obk1_open(key: &[u8; 32], blob: &[u8]) -> Result<Vec<u8>, String> {
    let body = blob.get(OBK1.len()..).unwrap_or_default();
    let iv_end = body.len().min(OBK1_IV_BYTES);
    let tag_end = body.len().min(OBK1_IV_BYTES + TAG_BYTES);
    let (iv, tag, sealed) = (&body[..iv_end], &body[iv_end..tag_end], &body[tag_end..]);
    if iv.is_empty() {
        return Err("Invalid initialization vector".to_owned());
    }
    // `setAuthTag` takes 4, 8 and 12 to 16 bytes for GCM.
    if !matches!(tag.len(), 4 | 8 | 12..=16) {
        return Err(format!("Invalid authentication tag length: {}", tag.len()));
    }
    let failed = || "Unsupported state or unable to authenticate data".to_owned();
    let cipher = Aes256Gcm::new(key.into());
    if tag.len() == TAG_BYTES {
        let mut plain = sealed.to_vec();
        return cipher
            .decrypt_in_place_detached(Nonce::from_slice(iv), b"", &mut plain, Tag::from_slice(tag))
            .map(|()| plain)
            .map_err(|_| failed());
    }
    // A shorter tag means the blob ended inside the tag (no ciphertext, full 12-byte IV): GCM checks the first
    // `tag.len()` bytes of the tag of the empty message.
    let mut empty = Vec::new();
    let full = cipher.encrypt_in_place_detached(Nonce::from_slice(iv), b"", &mut empty).expect("aes-gcm seal");
    if full[..tag.len()] == *tag { Ok(Vec::new()) } else { Err(failed()) }
}

/// Node's `Buffer.from(text, "base64")`: whitespace and characters outside the alphabet are skipped, the URL-safe
/// alphabet is accepted, padding is optional, and decoding stops at the first `=`.
pub fn node_base64_decode(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn fixed_linux_keys_are_the_pbkdf2_values() {
        assert_eq!(derive_key(b"peanuts", LINUX_ITERATIONS), LINUX_V10_KEY);
        assert_eq!(derive_key(b"", LINUX_ITERATIONS), LINUX_EMPTY_KEY);
    }

    #[test]
    fn cbc_round_trip_and_failures() {
        let key = derive_key(b"mock_password", MAC_ITERATIONS);
        let sealed = cbc_encrypt(&key, b"hello");
        assert_eq!(sealed.len(), 16);
        assert_eq!(cbc_decrypt(&key, &sealed).as_deref(), Some(&b"hello"[..]));
        // A full block of padding for a block-sized input, and for the empty input.
        assert_eq!(cbc_encrypt(&key, &[0u8; 16]).len(), 32);
        assert_eq!(cbc_encrypt(&key, b"").len(), 16);
        assert_eq!(cbc_decrypt(&key, &cbc_encrypt(&key, b"")).as_deref(), Some(&b""[..]));
        assert_eq!(cbc_decrypt(&key, b""), None);
        assert_eq!(cbc_decrypt(&key, &[1u8; 5]), None);
        assert_eq!(cbc_decrypt(&derive_key(b"other", MAC_ITERATIONS), &cbc_encrypt(&key, b"hello world, long")), None);
    }

    #[test]
    fn gcm_layout_and_failures() {
        let key = [9u8; 32];
        let blob = gcm_seal(&key, b"w", Some([2u8; 12]));
        assert_eq!(&blob[..3], V10);
        assert_eq!(&blob[3..15], &[2u8; 12]);
        assert_eq!(blob.len(), 3 + 12 + 1 + 16);
        assert_eq!(gcm_open(&key, &blob[3..]).as_deref(), Some(&b"w"[..]));
        // The empty message still has a nonce and a tag.
        assert_eq!(gcm_seal(&key, b"", None).len(), 3 + 12 + 16);
        let mut bad = blob.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(gcm_open(&key, &bad[3..]), None);
        assert_eq!(gcm_open(&key, &blob[3..20]), None);
    }

    #[test]
    fn obk1_layout_round_trip_and_node_errors() {
        let key = [7u8; 32];
        let blob = obk1_seal(&key, b"hello secret", Some([1u8; 12]));
        assert_eq!(&blob[..4], OBK1);
        assert_eq!(&blob[4..16], &[1u8; 12]);
        assert_eq!(blob.len(), 4 + 12 + 16 + 12);
        assert_eq!(obk1_open(&key, &blob).unwrap(), b"hello secret");
        let mut bad = blob.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(obk1_open(&key, &bad).unwrap_err(), "Unsupported state or unable to authenticate data");
        assert_eq!(obk1_open(&key, b"obk1").unwrap_err(), "Invalid initialization vector");
        assert_eq!(obk1_open(&key, &blob[..10]).unwrap_err(), "Invalid authentication tag length: 0");
        assert_eq!(obk1_open(&key, &blob[..4 + 12 + 3]).unwrap_err(), "Invalid authentication tag length: 3");
        assert_eq!(obk1_open(&key, &blob[..4 + 12 + 8]).unwrap_err(), "Unsupported state or unable to authenticate data");
        // The tag of the empty message, cut to 12 bytes, authenticates.
        let empty = obk1_seal(&key, b"", Some([3u8; 12]));
        assert_eq!(obk1_open(&key, &empty[..4 + 12 + 12]).unwrap(), b"");
        assert_eq!(obk1_open(&key, &empty).unwrap(), b"");
    }

    #[test]
    fn node_base64_is_lenient() {
        assert_eq!(node_base64_decode("aGVsbG8="), b"hello");
        assert_eq!(node_base64_decode("aGVs bG8\n"), b"hello");
        assert_eq!(node_base64_decode("aGVsbG8"), b"hello");
        assert_eq!(node_base64_decode("-_8"), [0xfb, 0xff]);
        assert_eq!(node_base64_decode("aGVs=bG8="), b"hel");
        assert_eq!(hex(&node_base64_decode("!!!")), "");
    }
}
