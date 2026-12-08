//! Secret storage.
//!
//! The TypeScript app does NOT use keytar or the `keyring` service/account pairs directly. It stores secrets as
//! opaque blobs inside its own files (vault, connector stores, MCP OAuth, browser proxies, ...), encrypted by
//! `src/main/secret-storage-cipher.ts`. That cipher has two formats:
//!
//! 1. `obk1`: key file `secret-storage.key` (base64 of 32 bytes) + AES-256-GCM. Blob = "obk1" | iv(12) | tag(16) | ciphertext.
//!    Used on Linux always and on macOS when Keychain is unavailable. Fully ported here ([`KeyFileCipher`]).
//! 2. Electron `safeStorage` (Chromium os_crypt): blob = "v10"/"v11" | ...
//!    - macOS: AES-128-CBC, key = PBKDF2-HMAC-SHA1(keychain password, "saltysalt", 1003, 16), IV = 16 spaces. The
//!      Keychain password lives in the generic item service "OpenBot Code Safe Storage", account "OpenBot Code"
//!      (app name is set with `app.setName("OpenBot Code")`). Ported ([`OsCrypt`], [`keychain_safe_storage_password`]).
//!    - Linux: same CBC, 1 iteration, password "peanuts" (v10) or the Secret Service password (v11). Ported given the password.
//!    - Windows: v10 | nonce(12) | AES-256-GCM(ciphertext|tag); the 32-byte key is in `<userData>/Local State`
//!      (`os_crypt.encrypted_key`, base64, "DPAPI" prefix, DPAPI-protected). Decrypt/encrypt ported given the raw key;
//!      unwrapping the DPAPI key needs the Win32 API (unsafe, denied in this workspace): see docs/rust-migration/os-services.md.
//!
//! So existing secrets stay readable without migration as long as the Rust side reads the same blobs with the same
//! key sources. New Rust-owned secrets (not yet present in TS) go to the system keyring with [`KeyringStore`], using
//! a caller-chosen service name.

use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use rand::RngCore;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("secret storage key file is not valid")]
    BadKeyFile,
    #[error("secret storage key file is missing")]
    MissingKeyFile,
    #[error("the blob is not in a known secret format")]
    UnknownFormat,
    #[error("decryption failed")]
    Decrypt,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("keyring error: {0}")]
    Keyring(String),
    #[error("secret not found")]
    NotFound,
}

impl From<keyring::Error> for SecretError {
    fn from(error: keyring::Error) -> Self {
        match error {
            keyring::Error::NoEntry => SecretError::NotFound,
            other => SecretError::Keyring(other.to_string()),
        }
    }
}

pub const SECRET_STORAGE_KEY_FILE: &str = "secret-storage.key";
const KEY_FILE_FORMAT: &[u8; 4] = b"obk1";
const KEY_BYTES: usize = 32;
const IV_BYTES: usize = 12;
const TAG_BYTES: usize = 16;

/// Port of the `obk1` format from secret-storage-cipher.ts.
pub struct KeyFileCipher {
    key_path: PathBuf,
}

impl KeyFileCipher {
    pub fn new(key_path: impl Into<PathBuf>) -> Self {
        Self { key_path: key_path.into() }
    }

    pub fn in_dir(user_data: &Path) -> Self {
        Self::new(user_data.join(SECRET_STORAGE_KEY_FILE))
    }

    /// Reads the key; `Ok(None)` when the file does not exist.
    pub fn read_key(&self) -> Result<Option<[u8; KEY_BYTES]>, SecretError> {
        let text = match fs::read_to_string(&self.key_path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let bytes = B64.decode(text.trim()).map_err(|_| SecretError::BadKeyFile)?;
        <[u8; KEY_BYTES]>::try_from(bytes.as_slice()).map(Some).map_err(|_| SecretError::BadKeyFile)
    }

    /// Reads the key or makes it (mode 0600, written to a temp file then hard-linked so a racing writer wins once).
    pub fn read_or_create_key(&self) -> Result<[u8; KEY_BYTES], SecretError> {
        if let Some(key) = self.read_key()? {
            return Ok(key);
        }
        if let Some(folder) = self.key_path.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut key = [0u8; KEY_BYTES];
        rand::rng().fill_bytes(&mut key);
        let mut suffix = [0u8; 8];
        rand::rng().fill_bytes(&mut suffix);
        let temporary = self.key_path.with_extension(format!("{}.tmp", hex(&suffix)));
        {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(&temporary)?;
            file.write_all(format!("{}\n", B64.encode(key)).as_bytes())?;
            file.sync_all()?;
        }
        let linked = fs::hard_link(&temporary, &self.key_path);
        let _ = fs::remove_file(&temporary);
        match linked {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        self.read_key()?.ok_or(SecretError::MissingKeyFile)
    }

    pub fn encrypt(&self, value: &str) -> Result<Vec<u8>, SecretError> {
        let key = self.read_or_create_key()?;
        Ok(encrypt_obk1(&key, value.as_bytes(), None))
    }

    pub fn decrypt(&self, blob: &[u8]) -> Result<String, SecretError> {
        let key = self.read_key()?.ok_or(SecretError::MissingKeyFile)?;
        decrypt_obk1(&key, blob)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `iv` is only for tests (fixed vectors); production passes `None`.
pub fn encrypt_obk1(key: &[u8; KEY_BYTES], plain: &[u8], iv: Option<[u8; IV_BYTES]>) -> Vec<u8> {
    let iv = iv.unwrap_or_else(|| {
        let mut iv = [0u8; IV_BYTES];
        rand::rng().fill_bytes(&mut iv);
        iv
    });
    let cipher = Aes256Gcm::new(key.into());
    // aes-gcm returns ciphertext | tag; the TS layout is iv | tag | ciphertext.
    let sealed = cipher.encrypt(Nonce::from_slice(&iv), plain).expect("aes-gcm encrypt");
    let (body, tag) = sealed.split_at(sealed.len() - TAG_BYTES);
    let mut out = Vec::with_capacity(4 + IV_BYTES + TAG_BYTES + body.len());
    out.extend_from_slice(KEY_FILE_FORMAT);
    out.extend_from_slice(&iv);
    out.extend_from_slice(tag);
    out.extend_from_slice(body);
    out
}

pub fn is_obk1(blob: &[u8]) -> bool {
    blob.starts_with(KEY_FILE_FORMAT)
}

pub fn decrypt_obk1(key: &[u8; KEY_BYTES], blob: &[u8]) -> Result<String, SecretError> {
    if !is_obk1(blob) || blob.len() < 4 + IV_BYTES + TAG_BYTES {
        return Err(SecretError::UnknownFormat);
    }
    let body = &blob[4..];
    let (iv, rest) = body.split_at(IV_BYTES);
    let (tag, ciphertext) = rest.split_at(TAG_BYTES);
    let mut sealed = ciphertext.to_vec();
    sealed.extend_from_slice(tag);
    let plain = Aes256Gcm::new(key.into())
        .decrypt(Nonce::from_slice(iv), sealed.as_slice())
        .map_err(|_| SecretError::Decrypt)?;
    String::from_utf8(plain).map_err(|_| SecretError::Decrypt)
}

type CbcEnc = cbc::Encryptor<aes::Aes128>;
type CbcDec = cbc::Decryptor<aes::Aes128>;

/// Chromium os_crypt (what Electron safeStorage writes) for macOS and Linux (CBC) and Windows (GCM).
pub enum OsCrypt {
    /// macOS Keychain password or Linux Secret Service password / "peanuts".
    Cbc { key: [u8; 16] },
    /// Windows: the unwrapped 32-byte master key.
    Gcm { key: [u8; 32] },
}

impl OsCrypt {
    pub fn macos_from_password(password: &str) -> Self {
        Self::Cbc { key: derive_cbc_key(password.as_bytes(), 1003) }
    }
    pub fn linux_from_password(password: &str) -> Self {
        Self::Cbc { key: derive_cbc_key(password.as_bytes(), 1) }
    }
    /// Linux v10 blobs use this fixed password.
    pub fn linux_v10() -> Self {
        Self::linux_from_password("peanuts")
    }
    pub fn windows_from_master_key(key: [u8; 32]) -> Self {
        Self::Gcm { key }
    }

    pub fn decrypt(&self, blob: &[u8]) -> Result<String, SecretError> {
        let body = blob
            .strip_prefix(b"v10")
            .or_else(|| blob.strip_prefix(b"v11"))
            .ok_or(SecretError::UnknownFormat)?;
        let plain = match self {
            Self::Cbc { key } => CbcDec::new(key.into(), &[b' '; 16].into())
                .decrypt_padded_vec_mut::<Pkcs7>(body)
                .map_err(|_| SecretError::Decrypt)?,
            Self::Gcm { key } => {
                if body.len() < IV_BYTES + TAG_BYTES {
                    return Err(SecretError::Decrypt);
                }
                let (nonce, sealed) = body.split_at(IV_BYTES);
                Aes256Gcm::new(key.into()).decrypt(Nonce::from_slice(nonce), sealed).map_err(|_| SecretError::Decrypt)?
            }
        };
        String::from_utf8(plain).map_err(|_| SecretError::Decrypt)
    }

    pub fn encrypt(&self, value: &str) -> Vec<u8> {
        self.encrypt_with_nonce(value, None)
    }

    pub fn encrypt_with_nonce(&self, value: &str, nonce: Option<[u8; IV_BYTES]>) -> Vec<u8> {
        let mut out = b"v10".to_vec();
        match self {
            Self::Cbc { key } => {
                out.extend(CbcEnc::new(key.into(), &[b' '; 16].into()).encrypt_padded_vec_mut::<Pkcs7>(value.as_bytes()));
            }
            Self::Gcm { key } => {
                let nonce = nonce.unwrap_or_else(|| {
                    let mut nonce = [0u8; IV_BYTES];
                    rand::rng().fill_bytes(&mut nonce);
                    nonce
                });
                out.extend_from_slice(&nonce);
                out.extend(
                    Aes256Gcm::new(key.into()).encrypt(Nonce::from_slice(&nonce), value.as_bytes()).expect("aes-gcm encrypt"),
                );
            }
        }
        out
    }
}

fn derive_cbc_key(password: &[u8], iterations: u32) -> [u8; 16] {
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, b"saltysalt", iterations, &mut key);
    key
}

/// Chooses the right decryptor for a blob: obk1 first, then os_crypt.
pub fn decrypt_any(blob: &[u8], key_file: &KeyFileCipher, os_crypt: Option<&OsCrypt>) -> Result<String, SecretError> {
    if is_obk1(blob) {
        return key_file.decrypt(blob);
    }
    os_crypt.ok_or(SecretError::UnknownFormat)?.decrypt(blob)
}

pub const MACOS_SAFE_STORAGE_SERVICE: &str = "OpenBot Code Safe Storage";
pub const MACOS_SAFE_STORAGE_ACCOUNT: &str = "OpenBot Code";

/// Reads the Chromium master password Electron keeps in the login Keychain (macOS only; may prompt the user).
pub fn keychain_safe_storage_password(service: &str, account: &str) -> Result<String, SecretError> {
    Ok(keyring::Entry::new(service, account)?.get_password()?)
}

/// Generic keyring store for secrets owned by the Rust side. Never logs values.
pub struct KeyringStore {
    service: String,
}

impl KeyringStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self { service: service.into() }
    }
    fn entry(&self, account: &str) -> Result<keyring::Entry, SecretError> {
        Ok(keyring::Entry::new(&self.service, account)?)
    }
    pub fn set(&self, account: &str, value: &str) -> Result<(), SecretError> {
        Ok(self.entry(account)?.set_password(value)?)
    }
    pub fn get(&self, account: &str) -> Result<Option<String>, SecretError> {
        match self.entry(account)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
    /// Returns whether an entry existed.
    pub fn delete(&self, account: &str) -> Result<bool, SecretError> {
        match self.entry(account)?.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
}

/// Port of the claude-stored-sign-in.ts macOS read: generic item "Claude Code-credentials<suffix>", account = user.
/// Same hex-decoding rule as the TS code (`security -w` prints hex for non-printable data).
pub fn claude_credentials_text(suffix: &str, account: &str) -> Result<Option<String>, SecretError> {
    let store = KeyringStore::new(format!("Claude Code-credentials{suffix}"));
    Ok(store.get(account)?.map(|text| decode_security_output(text.trim())))
}

pub fn decode_security_output(text: &str) -> String {
    let hex_like = !text.is_empty() && text.len().is_multiple_of(2) && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !hex_like {
        return text.to_string();
    }
    let bytes: Vec<u8> = (0..text.len()).step_by(2).filter_map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok()).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obk1_roundtrip_and_layout() {
        let key = [7u8; 32];
        let blob = encrypt_obk1(&key, "hello secret".as_bytes(), Some([1u8; 12]));
        assert_eq!(&blob[..4], b"obk1");
        assert_eq!(&blob[4..16], &[1u8; 12]);
        assert_eq!(blob.len(), 4 + 12 + 16 + "hello secret".len());
        assert_eq!(decrypt_obk1(&key, &blob).unwrap(), "hello secret");
        let mut bad = blob.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(decrypt_obk1(&key, &bad).is_err());
    }

    #[test]
    fn key_file_is_created_with_mode_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let cipher = KeyFileCipher::in_dir(dir.path());
        assert!(cipher.read_key().unwrap().is_none());
        let blob = cipher.encrypt("abc").unwrap();
        let again = KeyFileCipher::in_dir(dir.path());
        assert_eq!(again.decrypt(&blob).unwrap(), "abc");
        let text = fs::read_to_string(dir.path().join(SECRET_STORAGE_KEY_FILE)).unwrap();
        assert_eq!(B64.decode(text.trim()).unwrap().len(), 32);
        assert!(text.ends_with('\n'));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join(SECRET_STORAGE_KEY_FILE)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let leftovers = fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(leftovers, 1);
    }

    #[test]
    fn bad_key_file_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(SECRET_STORAGE_KEY_FILE), "AAAA\n").unwrap();
        assert!(matches!(KeyFileCipher::in_dir(dir.path()).read_key(), Err(SecretError::BadKeyFile)));
    }

    #[test]
    fn os_crypt_cbc_matches_known_chromium_vector() {
        // Vector produced with openssl:
        //   key = PBKDF2-HMAC-SHA1("peanuts", "saltysalt", 1, 16), iv = 16 spaces, AES-128-CBC, plaintext "secret-value"
        let crypt = OsCrypt::linux_v10();
        let blob = crypt.encrypt("secret-value");
        assert!(blob.starts_with(b"v10"));
        assert_eq!(crypt.decrypt(&blob).unwrap(), "secret-value");
        let expected = include_str!("../tests/fixtures/os_crypt_peanuts_v10.hex").trim();
        assert_eq!(hex(&blob), expected);
        let mac = OsCrypt::macos_from_password("test-password");
        assert_eq!(mac.decrypt(&mac.encrypt("x")).unwrap(), "x");
        assert_ne!(mac.encrypt("x"), crypt.encrypt("x"));
    }

    #[test]
    fn os_crypt_gcm_roundtrip() {
        let crypt = OsCrypt::windows_from_master_key([9u8; 32]);
        let blob = crypt.encrypt_with_nonce("w", Some([2u8; 12]));
        assert_eq!(&blob[..3], b"v10");
        assert_eq!(&blob[3..15], &[2u8; 12]);
        assert_eq!(crypt.decrypt(&blob).unwrap(), "w");
    }

    #[test]
    fn decode_security_output_matches_ts_rule() {
        assert_eq!(decode_security_output("68656c6c6f"), "hello");
        assert_eq!(decode_security_output("{\"a\":1}"), "{\"a\":1}");
        assert_eq!(decode_security_output("abc"), "abc");
    }

    #[test]
    fn keyring_roundtrip_with_test_service() {
        if std::env::var("CODEBOT_OS_KEYRING_TESTS").ok().as_deref() != Some("1") {
            return;
        }
        let store = KeyringStore::new("codebot-os-test-service-delete-me");
        let account = format!("test-{}", std::process::id());
        store.set(&account, "not-a-real-secret").unwrap();
        assert_eq!(store.get(&account).unwrap().as_deref(), Some("not-a-real-secret"));
        assert!(store.delete(&account).unwrap());
        assert_eq!(store.get(&account).unwrap(), None);
        assert!(!store.delete(&account).unwrap());
    }
}
