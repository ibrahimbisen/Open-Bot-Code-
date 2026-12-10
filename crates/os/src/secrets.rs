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
//!      Keychain password lives in the generic item service "OpenBot Code Safe Storage", account "OpenBot Code Key"
//!      (Electron 45 adds " Key" to the app name, `app.setName("OpenBot Code")`; it moves an item of the legacy
//!      account "OpenBot Code" there). Ported ([`OsCrypt`], [`electron_safe_storage_password`]). The full port of
//!      Electron's `safeStorage` (both modes, every platform) is `crate::safe_storage`.
//!    - Linux: same CBC, 1 iteration, password "peanuts" (v10) or the Secret Service password (v11). Ported given the password.
//!    - Windows: v10 | nonce(12) | AES-256-GCM(ciphertext|tag); the 32-byte key is in `<userData>/Local State`
//!      (`os_crypt.encrypted_key`, base64, "DPAPI" prefix, DPAPI-protected). Decrypt/encrypt ported given the raw key;
//!      [`windows_master_key`] reads `Local State` and unwraps the key through a callback, and `crate::windows::dpapi_unprotect`
//!      (Windows only, the one `unsafe` module of this crate) is that callback ([`OsCrypt::windows_from_local_state`]).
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
    /// No secret store answers (Linux without a session bus or Secret Service provider).
    #[error("no secret store is available: {0}")]
    Unavailable(String),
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
    /// Windows: reads the master key from `<userData>/Local State` and unwraps it with DPAPI (current user).
    #[cfg(windows)]
    pub fn windows_from_local_state(local_state: &Path) -> Result<Self, SecretError> {
        let text = fs::read_to_string(local_state)?;
        Ok(Self::Gcm { key: windows_master_key(&text, crate::windows::dpapi_unprotect)? })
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
/// The account of Electron 45's Safe Storage item: the app name plus " Key" (its Mac App Store patch adds the suffix).
pub const MACOS_SAFE_STORAGE_ACCOUNT: &str = "OpenBot Code Key";
/// The account before that patch. Electron moves such an item to [`MACOS_SAFE_STORAGE_ACCOUNT`] when it starts.
pub const MACOS_SAFE_STORAGE_LEGACY_ACCOUNT: &str = "OpenBot Code";

/// Electron 45's order to find the Safe Storage password, read only (the Electron app owns and moves the item):
/// [`MACOS_SAFE_STORAGE_ACCOUNT`], else [`MACOS_SAFE_STORAGE_LEGACY_ACCOUNT`]. `find` gives `None` for a missing item.
pub fn safe_storage_password_in(
    find: impl Fn(&str) -> Result<Option<String>, SecretError>,
) -> Result<Option<String>, SecretError> {
    match find(MACOS_SAFE_STORAGE_ACCOUNT)? {
        Some(password) => Ok(Some(password)),
        None => find(MACOS_SAFE_STORAGE_LEGACY_ACCOUNT),
    }
}

/// The Electron app's Safe Storage password from the login Keychain (macOS; may prompt the user), in the order of
/// [`safe_storage_password_in`]. [`SecretError::NotFound`] when neither item exists.
pub fn electron_safe_storage_password(service: &str) -> Result<String, SecretError> {
    let find = |account: &str| match keychain_safe_storage_password(service, account) {
        Ok(password) => Ok(Some(password)),
        Err(SecretError::NotFound) => Ok(None),
        Err(error) => Err(error),
    };
    safe_storage_password_in(find)?.ok_or(SecretError::NotFound)
}

/// Reads the Chromium master password Electron keeps in the login Keychain (macOS only; may prompt the user).
pub fn keychain_safe_storage_password(service: &str, account: &str) -> Result<String, SecretError> {
    crate::system_key_store::check().map_err(SecretError::Unavailable)?;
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
        crate::system_key_store::check().map_err(SecretError::Unavailable)?;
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

/// Runs the blocking keyring call off the async workers (macOS Keychain and Windows Credential Manager calls can wait).
async fn blocking_keyring<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, SecretError> + Send + 'static,
) -> Result<T, SecretError> {
    tokio::task::spawn_blocking(work).await.map_err(|error| SecretError::Keyring(format!("the keyring task failed: {error}")))?
}

/// Stores a secret owned by the Rust side. Linux: the Secret Service (persistent), or the kernel keyring (until
/// reboot) when no Secret Service answers. macOS and Windows: Keychain and Credential Manager.
pub async fn keyring_set(service: &str, account: &str, value: &str) -> Result<(), SecretError> {
    crate::system_key_store::check().map_err(SecretError::Unavailable)?;
    #[cfg(target_os = "linux")]
    match crate::linux::SecretServiceStore::new(service).set(account, value).await {
        Err(SecretError::Unavailable(_)) => {}
        outcome => return outcome,
    }
    let (service, account, value) = (service.to_owned(), account.to_owned(), value.to_owned());
    blocking_keyring(move || KeyringStore::new(service).set(&account, &value)).await
}

/// Reads a secret stored with [`keyring_set`]. `None` when there is none.
pub async fn keyring_get(service: &str, account: &str) -> Result<Option<String>, SecretError> {
    crate::system_key_store::check().map_err(SecretError::Unavailable)?;
    #[cfg(target_os = "linux")]
    match crate::linux::SecretServiceStore::new(service).get(account).await {
        Ok(Some(value)) => return Ok(Some(value)),
        // Nothing in the Secret Service: a value written while it was unavailable is in the kernel keyring.
        Ok(None) | Err(SecretError::Unavailable(_)) => {}
        Err(error) => return Err(error),
    }
    let (service, account) = (service.to_owned(), account.to_owned());
    blocking_keyring(move || KeyringStore::new(service).get(&account)).await
}

/// Deletes a secret from every store that may hold it. Returns whether one existed.
pub async fn keyring_delete(service: &str, account: &str) -> Result<bool, SecretError> {
    crate::system_key_store::check().map_err(SecretError::Unavailable)?;
    #[cfg(target_os = "linux")]
    let in_service = match crate::linux::SecretServiceStore::new(service).delete(account).await {
        Ok(deleted) => deleted,
        Err(SecretError::Unavailable(_)) => false,
        Err(error) => return Err(error),
    };
    #[cfg(not(target_os = "linux"))]
    let in_service = false;
    let (service, account) = (service.to_owned(), account.to_owned());
    let in_keyring = blocking_keyring(move || KeyringStore::new(service).delete(&account)).await?;
    Ok(in_service || in_keyring)
}

/// Chromium wraps the Windows master key like this: `Local State` JSON, `os_crypt.encrypted_key` = base64 of
/// "DPAPI" + the DPAPI blob. Returns the DPAPI blob.
pub fn windows_encrypted_key_blob(local_state_json: &str) -> Result<Vec<u8>, SecretError> {
    let state: serde_json::Value = serde_json::from_str(local_state_json).map_err(|_| SecretError::BadKeyFile)?;
    let encoded = state
        .get("os_crypt")
        .and_then(|section| section.get("encrypted_key"))
        .and_then(serde_json::Value::as_str)
        .ok_or(SecretError::MissingKeyFile)?;
    let bytes = B64.decode(encoded.trim()).map_err(|_| SecretError::BadKeyFile)?;
    bytes.strip_prefix(b"DPAPI").map(<[u8]>::to_vec).ok_or(SecretError::BadKeyFile)
}

/// The 32-byte master key of the Windows `v10` scheme. `unprotect` is DPAPI (`crate::windows::dpapi_unprotect`);
/// tests pass a fake, so the parsing runs on every platform.
pub fn windows_master_key(
    local_state_json: &str,
    unprotect: impl FnOnce(&[u8]) -> Result<Vec<u8>, SecretError>,
) -> Result<[u8; 32], SecretError> {
    let key = unprotect(&windows_encrypted_key_blob(local_state_json)?)?;
    <[u8; 32]>::try_from(key.as_slice()).map_err(|_| SecretError::BadKeyFile)
}

pub const CREDENTIAL_MANAGER_NAME: &str = "claude-code-user";
pub const CREDENTIAL_MANAGER_MAX_PARTS: i64 = 256;

/// Port of `readCredentialManager` in claude-stored-sign-in.ts. `read(target)` returns the text of one generic
/// credential. The entry `<service>/claude-code-user#m` holds `{"n": parts, "l": length}`; the parts
/// `...#0` to `...#n-1` hold base64 text that is joined and decoded. Without a valid `#m` entry the plain entry is used.
pub fn credential_manager_text(service: &str, read: impl Fn(&str) -> Option<String>) -> Option<String> {
    let target = format!("{service}/{CREDENTIAL_MANAGER_NAME}");
    let parts = read(&format!("{target}#m")).and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
    let whole = |value: Option<&serde_json::Value>| {
        let number = value?.as_f64()?;
        (number.fract() == 0.0 && number.abs() < 9e15).then_some(number as i64)
    };
    let (count, length) = match &parts {
        Some(parts) => (whole(parts.get("n")), whole(parts.get("l"))),
        None => (None, None),
    };
    let (Some(count), Some(length)) = (count, length) else { return read(&target) };
    if !(1..=CREDENTIAL_MANAGER_MAX_PARTS).contains(&count) {
        return read(&target);
    }
    let texts: Vec<Option<String>> = (0..count).map(|index| read(&format!("{target}#{index}"))).collect();
    if texts.iter().any(Option::is_none) {
        return None;
    }
    let joined: String = texts.into_iter().flatten().collect();
    // `String.length` in JavaScript counts UTF-16 units.
    if joined.encode_utf16().count() as i64 != length {
        return None;
    }
    // Node's base64 decoder skips characters outside the alphabet and accepts the URL-safe one.
    let cleaned: String = joined
        .chars()
        .filter_map(|c| match c {
            '-' => Some('+'),
            '_' => Some('/'),
            c if c.is_ascii_alphanumeric() || c == '+' || c == '/' => Some(c),
            _ => None,
        })
        .collect();
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new().with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    engine.decode(cleaned).ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// Port of the claude-stored-sign-in.ts reads of Claude's own sign-in.
/// - macOS: generic item "Claude Code-credentials<suffix>", account = user, same hex-decoding rule as the TS code
///   (`security -w` prints hex for non-printable data).
/// - Windows: Credential Manager entry "Claude Code-credentials<suffix>/claude-code-user" (chunked, see
///   [`credential_manager_text`]). `account` is not used there.
/// - Linux: Claude keeps the sign-in in a file (`~/.claude/.credentials.json`), which the TypeScript code reads itself.
pub fn claude_credentials_text(suffix: &str, account: &str) -> Result<Option<String>, SecretError> {
    crate::system_key_store::check().map_err(SecretError::Unavailable)?;
    platform_claude_credentials_text(suffix, account)
}

#[cfg(windows)]
fn platform_claude_credentials_text(suffix: &str, _account: &str) -> Result<Option<String>, SecretError> {
    let service = format!("Claude Code-credentials{suffix}");
    Ok(credential_manager_text(&service, |target| {
        crate::windows::credential_read(target).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }))
}

#[cfg(target_os = "macos")]
fn platform_claude_credentials_text(suffix: &str, account: &str) -> Result<Option<String>, SecretError> {
    let store = KeyringStore::new(format!("Claude Code-credentials{suffix}"));
    Ok(store.get(account)?.map(|text| decode_security_output(text.trim())))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_claude_credentials_text(_suffix: &str, _account: &str) -> Result<Option<String>, SecretError> {
    Ok(None)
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

    /// Electron 45 (SVC2's recorded fixtures, `crate::safe_storage::keychain`): the " Key" account first, then the
    /// legacy one; an error of the first lookup is not hidden.
    #[test]
    fn safe_storage_password_follows_electrons_order() {
        let items = |present: &'static [(&'static str, &'static str)]| {
            move |account: &str| Ok(present.iter().find(|(name, _)| *name == account).map(|(_, value)| (*value).to_owned()))
        };
        assert_eq!(MACOS_SAFE_STORAGE_ACCOUNT, "OpenBot Code Key");
        let both = safe_storage_password_in(items(&[("OpenBot Code", "old"), ("OpenBot Code Key", "new")])).unwrap();
        assert_eq!(both.as_deref(), Some("new"));
        let legacy = safe_storage_password_in(items(&[("OpenBot Code", "old")])).unwrap();
        assert_eq!(legacy.as_deref(), Some("old"));
        assert_eq!(safe_storage_password_in(items(&[])).unwrap(), None);
        let locked = safe_storage_password_in(|_: &str| Err(SecretError::Keyring("locked".into())));
        assert!(matches!(locked, Err(SecretError::Keyring(_))));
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

    fn local_state(blob: &[u8]) -> String {
        let mut wrapped = b"DPAPI".to_vec();
        wrapped.extend_from_slice(blob);
        format!("{{\"os_crypt\":{{\"encrypted_key\":\"{}\"}},\"other\":1}}", B64.encode(wrapped))
    }

    #[test]
    fn windows_master_key_is_unwrapped_from_local_state() {
        let state = local_state(b"wrapped-by-dpapi");
        let key = windows_master_key(&state, |blob| {
            assert_eq!(blob, b"wrapped-by-dpapi");
            Ok(vec![5u8; 32])
        })
        .unwrap();
        assert_eq!(key, [5u8; 32]);
        // A blob written with this key reads back through the Windows scheme.
        let crypt = OsCrypt::windows_from_master_key(key);
        assert_eq!(crypt.decrypt(&crypt.encrypt("secret")).unwrap(), "secret");
    }

    #[test]
    fn windows_local_state_errors_are_specific() {
        assert!(matches!(windows_master_key("not json", |_| Ok(vec![0; 32])), Err(SecretError::BadKeyFile)));
        assert!(matches!(windows_master_key("{}", |_| Ok(vec![0; 32])), Err(SecretError::MissingKeyFile)));
        let no_prefix = format!("{{\"os_crypt\":{{\"encrypted_key\":\"{}\"}}}}", B64.encode(b"raw"));
        assert!(matches!(windows_master_key(&no_prefix, |_| Ok(vec![0; 32])), Err(SecretError::BadKeyFile)));
        assert!(matches!(windows_master_key(&local_state(b"x"), |_| Ok(vec![0; 31])), Err(SecretError::BadKeyFile)));
        assert!(matches!(windows_master_key(&local_state(b"x"), |_| Err(SecretError::Decrypt)), Err(SecretError::Decrypt)));
    }

    fn credentials(entries: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let map: std::collections::HashMap<String, String> = entries.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        move |target| map.get(target).cloned()
    }

    #[test]
    fn credential_manager_joins_the_chunks() {
        let json = "{\"a\":1}";
        let encoded = B64.encode(json);
        let (first, second) = encoded.split_at(4);
        let t = "Claude Code-credentials/claude-code-user";
        let meta = format!("{{\"n\":2,\"l\":{}}}", encoded.len());
        let read = credentials(&[(&format!("{t}#m"), &meta), (&format!("{t}#0"), first), (&format!("{t}#1"), second)]);
        assert_eq!(credential_manager_text("Claude Code-credentials", read).as_deref(), Some(json));
        // A wrong length or a missing part gives nothing.
        let bad_length = format!("{{\"n\":2,\"l\":{}}}", encoded.len() + 1);
        let read = credentials(&[(&format!("{t}#m"), &bad_length), (&format!("{t}#0"), first), (&format!("{t}#1"), second)]);
        assert_eq!(credential_manager_text("Claude Code-credentials", read), None);
        let read = credentials(&[(&format!("{t}#m"), &meta), (&format!("{t}#0"), first)]);
        assert_eq!(credential_manager_text("Claude Code-credentials", read), None);
    }

    #[test]
    fn credential_manager_falls_back_to_the_plain_entry() {
        let t = "Claude Code-credentials-ab12cd34/claude-code-user";
        for meta in [None, Some("not json"), Some("{\"n\":0,\"l\":0}"), Some("{\"n\":257,\"l\":4}"), Some("{\"n\":\"2\",\"l\":4}")] {
            let mut entries = vec![(t.to_owned(), "plain".to_owned())];
            if let Some(meta) = meta {
                entries.push((format!("{t}#m"), meta.to_owned()));
            }
            let pairs: Vec<(&str, &str)> = entries.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            assert_eq!(credential_manager_text("Claude Code-credentials-ab12cd34", credentials(&pairs)).as_deref(), Some("plain"), "{meta:?}");
        }
        assert_eq!(credential_manager_text("Claude Code-credentials", credentials(&[])), None);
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
        // This run asked for the real store (throwaway names only).
        crate::system_key_store::allow_system_key_store();
        let store = KeyringStore::new("codebot-os-test-service-delete-me");
        let account = format!("test-{}", std::process::id());
        store.set(&account, "not-a-real-secret").unwrap();
        assert_eq!(store.get(&account).unwrap().as_deref(), Some("not-a-real-secret"));
        assert!(store.delete(&account).unwrap());
        assert_eq!(store.get(&account).unwrap(), None);
        assert!(!store.delete(&account).unwrap());
    }
}
