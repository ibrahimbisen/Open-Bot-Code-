//! `codebot_os::safe_storage` against real Electron 45 `safeStorage` on macOS.
//!
//! `tests/fixtures/safe_storage/electron-macos.json` was recorded by `record-electron-macos.mjs` (Electron with
//! `--use-mock-keychain`, so the Keychain password is Chromium's "mock_password" and no Keychain item is read or
//! made). macOS OSCrypt has a fixed IV, so the same text gives the same bytes: Rust must write exactly Electron's
//! bytes (which proves that Electron reads what Rust writes) and read every Electron blob, error texts included.
use base64::Engine;
use codebot_os::safe_storage::{HostState, OsCryptKeys, Platform, SafeStorage, SafeStorageError, test_keys};
use serde_json::Value;

fn fixture() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/safe_storage/electron-macos.json");
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("fixture JSON")
}

fn electron_storage(password: &str) -> SafeStorage {
    let keys: OsCryptKeys = test_keys(Platform::Mac, password);
    SafeStorage::new(Box::new(move || Ok(keys.clone())))
}

fn b64(text: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode(text).expect("base64")
}

const READY: HostState = HostState { ready: true, available: None };

#[test]
fn the_fixture_is_from_electron_45_with_the_mock_keychain() {
    let fixture = fixture();
    assert_eq!(fixture["electron"], "45.3.0");
    assert_eq!(fixture["platform"], "darwin");
    assert_eq!(fixture["password"], "mock_password");
    assert_eq!(fixture["available"], true);
}

#[test]
fn rust_writes_electrons_bytes_and_reads_them() {
    let fixture = fixture();
    let storage = electron_storage(fixture["password"].as_str().unwrap());
    let entries = fixture["encrypt"].as_array().unwrap();
    assert_eq!(entries.len(), 8);
    for entry in entries {
        let plain = entry["plain"].as_str().unwrap();
        let electron = b64(entry["value"].as_str().unwrap());
        assert_eq!(storage.encrypt_string(plain, READY).unwrap(), electron, "encrypt {plain:?}");
        assert_eq!(storage.decrypt_string(&electron, READY).unwrap(), plain, "decrypt {plain:?}");
    }
}

#[test]
fn rust_reads_crafted_blobs_like_electron_errors_included() {
    let fixture = fixture();
    let storage = electron_storage(fixture["password"].as_str().unwrap());
    let cases = fixture["decrypt"].as_object().unwrap();
    assert_eq!(cases.len(), 13);
    for (label, case) in cases {
        let blob = b64(case["blob"].as_str().unwrap());
        let rust = storage.decrypt_string(&blob, READY);
        match (case.get("value"), case.get("error")) {
            (Some(value), None) => assert_eq!(rust.as_deref(), Ok(value.as_str().unwrap()), "{label}"),
            (None, Some(error)) => assert_eq!(rust, Err(SafeStorageError::Thrown(error.as_str().unwrap().to_owned())), "{label}"),
            _ => panic!("{label}: the fixture has neither a value nor an error"),
        }
    }
}

/// Electron hands a lone surrogate to OSCrypt as its three WTF-8 bytes (JS "a\ud800b" becomes 61 ED A0 80 62), and
/// reads those bytes back as three U+FFFD. A Rust `&str` cannot hold a lone surrogate, so the TypeScript adapter
/// keeps such strings in TypeScript (`isWellFormed()`); the stores never meet them (`JSON.stringify` escapes them).
#[test]
fn a_lone_surrogate_is_sealed_as_wtf8_bytes() {
    let fixture = fixture();
    let electron = b64(fixture["loneSurrogate"]["value"].as_str().unwrap());
    assert_eq!(test_keys(Platform::Mac, "mock_password").encrypt(b"a\xed\xa0\x80b").unwrap(), electron);
    let storage = electron_storage("mock_password");
    assert_eq!(storage.decrypt_string(&electron, READY).unwrap(), "a\u{fffd}\u{fffd}\u{fffd}b");
}

#[test]
fn before_ready_rust_throws_electrons_text() {
    let fixture = fixture();
    let storage = electron_storage("mock_password");
    let not_ready = HostState { ready: false, available: None };
    assert_eq!(fixture["beforeReady"]["available"], false);
    assert!(!storage.is_encryption_available(not_ready));
    let thrown = |path: &str| Err(SafeStorageError::Thrown(fixture["beforeReady"][path]["error"].as_str().unwrap().to_owned()));
    assert_eq!(storage.encrypt_string("x", not_ready).map(|_| ()), thrown("encrypt"));
    assert_eq!(storage.decrypt_string(b"v10abc", not_ready).map(|_| ()), thrown("decrypt"));
}

#[test]
fn another_password_cannot_read_electrons_blobs() {
    let fixture = fixture();
    let storage = electron_storage("not the mock password");
    let failed = Err(SafeStorageError::Thrown(codebot_os::safe_storage::texts::DECRYPT_FAILED.to_owned()));
    // A one-block blob could pass the padding check by chance with a wrong key; the long ones cannot.
    for entry in fixture["encrypt"].as_array().unwrap().iter().filter(|e| e["plain"].as_str().unwrap().len() >= 16) {
        assert_eq!(storage.decrypt_string(&b64(entry["value"].as_str().unwrap()), READY).map(|_| ()), failed);
    }
}

/// The real login Keychain, with a throwaway service name, only when `CODEBOT_OS_KEYRING_TESTS=1` (like the other
/// keyring round trips of this crate). The item is made and deleted by this test binary, so macOS does not prompt.
#[cfg(target_os = "macos")]
#[test]
fn real_keychain_round_trip_with_a_throwaway_app_name() {
    use codebot_os::safe_storage::keychain::{Keychain, KeychainNames, SystemKeychain, safe_storage_password};
    if std::env::var("CODEBOT_OS_KEYRING_TESTS").ok().as_deref() != Some("1") {
        return;
    }
    // This run asked for the real Keychain (a throwaway app name only).
    codebot_os::system_key_store::allow_system_key_store();
    let names = KeychainNames::for_app(&format!("CodeBot SafeStorage Test {}", std::process::id()));
    struct Cleanup<'a>(&'a KeychainNames);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let _ = SystemKeychain.delete(&self.0.service, &self.0.account);
            let _ = SystemKeychain.delete(&self.0.service, &self.0.legacy_account);
        }
    }
    let _cleanup = Cleanup(&names);
    assert!(safe_storage_password(&SystemKeychain, &names, false).is_err());
    // A legacy item is moved to the " Key" account, as Electron's MAS patch does.
    SystemKeychain.add(&names.service, &names.legacy_account, b"legacy password").unwrap();
    assert_eq!(safe_storage_password(&SystemKeychain, &names, true).unwrap(), b"legacy password");
    assert_eq!(SystemKeychain.find(&names.service, &names.account).unwrap().as_deref(), Some(&b"legacy password"[..]));
    assert_eq!(SystemKeychain.find(&names.service, &names.legacy_account).unwrap(), None);
    SystemKeychain.delete(&names.service, &names.account).unwrap();
    let made = safe_storage_password(&SystemKeychain, &names, true).unwrap();
    assert_eq!(made.len(), 24);
    assert_eq!(safe_storage_password(&SystemKeychain, &names, false).unwrap(), made);
}
