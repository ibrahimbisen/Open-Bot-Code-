//! Review W-11: a process that did not turn on `codebot_os::system_key_store` never reaches a key store. This test
//! binary never turns it on. Every call names a throwaway item, so a broken guard could at most look up an item that
//! does not exist: the test then fails, because the answer is "not found" in place of the refusal.
use codebot_os::safe_storage::{Platform, SystemKeys};
use codebot_os::secrets::{self, KeyringStore, SecretError};
use codebot_os::system_key_store::{NOT_ALLOWED, system_key_store_allowed};

const SERVICE: &str = "codebot-w11-guard-delete-me";

fn refused<T: std::fmt::Debug>(outcome: Result<T, SecretError>) {
    assert!(matches!(&outcome, Err(SecretError::Unavailable(message)) if message == NOT_ALLOWED), "{outcome:?}");
}

#[test]
fn the_secret_stores_refuse_before_they_open() {
    assert!(!system_key_store_allowed());
    let store = KeyringStore::new(SERVICE);
    refused(store.get("account"));
    refused(store.set("account", "value"));
    refused(store.delete("account"));
    refused(secrets::keychain_safe_storage_password(SERVICE, "account"));
    // Electron's order of accounts: a refusal, never "not found".
    refused(secrets::electron_safe_storage_password(SERVICE));
    refused(secrets::claude_credentials_text("-codebot-w11-guard", "nobody"));
    assert!(!system_key_store_allowed());
}

#[tokio::test]
async fn the_async_keyring_calls_refuse_before_they_open() {
    refused(secrets::keyring_get(SERVICE, "account").await);
    refused(secrets::keyring_set(SERVICE, "account", "value").await);
    refused(secrets::keyring_delete(SERVICE, "account").await);
    #[cfg(target_os = "linux")]
    {
        let store = codebot_os::linux::SecretServiceStore::new(SERVICE);
        refused(store.get("account").await);
        refused(store.set("account", "value").await);
        refused(store.delete("account").await);
        refused(codebot_os::linux::chromium_safe_storage_password(SERVICE).await);
    }
}

#[test]
fn the_safe_storage_keys_of_the_system_are_not_read() {
    let folder = tempfile::tempdir().unwrap();
    let keys = SystemKeys {
        platform: Platform::current(),
        app_name: format!("CodeBot W11 Guard {}", std::process::id()),
        user_data: folder.path().to_path_buf(),
        linux_backend: None,
        create: true,
    };
    match Platform::current() {
        // The Keychain is refused: no item is read or made.
        Platform::Mac => assert_eq!(keys.loader()().map(|_| ()), Err(NOT_ALLOWED.to_owned())),
        // The keyring is refused, so OSCrypt has the v10 key only ("not available"), as without a keyring.
        Platform::Linux => assert!(!keys.loader()().unwrap().available()),
        // DPAPI keeps no item: the key is wrapped in the `Local State` file of the given (temporary) folder.
        Platform::Windows => {}
    }
    #[cfg(target_os = "macos")]
    {
        use codebot_os::safe_storage::keychain::{Keychain, SystemKeychain};
        assert_eq!(SystemKeychain.find(SERVICE, "account"), Err(NOT_ALLOWED.to_owned()));
        assert_eq!(SystemKeychain.add(SERVICE, "account", b"value"), Err(NOT_ALLOWED.to_owned()));
        assert_eq!(SystemKeychain.delete(SERVICE, "account"), Err(NOT_ALLOWED.to_owned()));
    }
    #[cfg(target_os = "linux")]
    {
        use codebot_os::safe_storage::keyring::{LinuxBackend, system_password};
        for backend in
            [LinuxBackend::GnomeLibsecret, LinuxBackend::Kwallet, LinuxBackend::Kwallet5, LinuxBackend::Kwallet6]
        {
            assert_eq!(system_password(backend, SERVICE, true), Err(NOT_ALLOWED.to_owned()), "{backend:?}");
        }
        assert_eq!(system_password(LinuxBackend::BasicText, SERVICE, true), Ok(None));
    }
    #[cfg(windows)]
    assert_eq!(codebot_os::windows::credential_read(SERVICE), None);
    assert!(!system_key_store_allowed());
}
