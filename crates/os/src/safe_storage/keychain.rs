//! macOS: the Keychain password of Electron `safeStorage` (`KeychainPassword::GetPassword` with Electron's
//! `feat_ensure_mas_builds_of_the_same_application_can_use_safestorage.patch`).
//!
//! - Service "<app> Safe Storage", account "<app> Key" (Electron sets the service to `app_name + " Safe Storage"` and
//!   the account to `app_name`; its patch adds the " Key" suffix outside Mac App Store builds).
//! - When "<app> Key" is missing, the legacy account "<app>" is read; Electron copies it to "<app> Key" and deletes
//!   the legacy item.
//! - When neither exists, Electron stores a new password: base64 of 16 random bytes.
//!
//! The derived key is PBKDF2-HMAC-SHA1(password bytes, "saltysalt", 1003, 16) (`crypto::derive_key`).

/// One generic password item store. The real one is the login Keychain ([`SystemKeychain`], macOS only); tests use
/// a map.
pub trait Keychain {
    /// The password bytes, `Ok(None)` when no item matches (`errSecItemNotFound`), `Err` for any other failure
    /// (locked, access denied, ...).
    fn find(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String>;
    /// Adds the item, or changes its password when it exists (`KeychainV2::AddGenericPassword`).
    fn add(&self, service: &str, account: &str, password: &[u8]) -> Result<(), String>;
    fn delete(&self, service: &str, account: &str) -> Result<(), String>;
}

/// Electron's Keychain names for an app name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeychainNames {
    pub service: String,
    pub account: String,
    pub legacy_account: String,
}

impl KeychainNames {
    pub fn for_app(app_name: &str) -> Self {
        Self {
            service: format!("{app_name} Safe Storage"),
            account: format!("{app_name} Key"),
            legacy_account: app_name.to_owned(),
        }
    }
}

/// `KeychainPassword::GetPassword()`. With `create` false (Electron owns the item), nothing is written: the legacy
/// item is read but not moved, and a missing item is an error.
pub fn safe_storage_password(keychain: &dyn Keychain, names: &KeychainNames, create: bool) -> Result<Vec<u8>, String> {
    if let Some(password) = keychain.find(&names.service, &names.account)? {
        return Ok(password);
    }
    if let Some(password) = keychain.find(&names.service, &names.legacy_account)? {
        // Electron's patch: copy to the suffixed account, then delete the legacy one. Failures are only logged there.
        if create && keychain.add(&names.service, &names.account, &password).is_ok() {
            let _ = keychain.delete(&names.service, &names.legacy_account);
        }
        return Ok(password);
    }
    if !create {
        return Err(format!("The Keychain has no item \"{}\" for \"{}\".", names.service, names.account));
    }
    let password = super::crypto::random_password();
    keychain.add(&names.service, &names.account, password.as_bytes())?;
    Ok(password.into_bytes())
}

/// The login Keychain through the `keyring` crate (generic password items, the same items `SecItemCopyMatching`
/// finds). Reading an item that another app made can show the macOS "wants to use your confidential information"
/// prompt. Each call fails with [`crate::system_key_store::NOT_ALLOWED`] in a process without the permission.
#[cfg(target_os = "macos")]
pub struct SystemKeychain;

#[cfg(target_os = "macos")]
impl Keychain for SystemKeychain {
    fn find(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
        crate::system_key_store::check()?;
        let entry = keyring::Entry::new(service, account).map_err(|e| e.to_string())?;
        match entry.get_secret() {
            Ok(bytes) => Ok(Some(bytes)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }
    fn add(&self, service: &str, account: &str, password: &[u8]) -> Result<(), String> {
        crate::system_key_store::check()?;
        keyring::Entry::new(service, account).and_then(|e| e.set_secret(password)).map_err(|e| e.to_string())
    }
    fn delete(&self, service: &str, account: &str) -> Result<(), String> {
        crate::system_key_store::check()?;
        match keyring::Entry::new(service, account).and_then(|e| e.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// A Keychain in memory; `fail` makes every call fail like a denied prompt.
    #[derive(Default)]
    pub struct MemoryKeychain {
        pub items: RefCell<BTreeMap<(String, String), Vec<u8>>>,
        pub fail: bool,
        pub calls: RefCell<Vec<String>>,
    }

    impl Keychain for MemoryKeychain {
        fn find(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
            self.calls.borrow_mut().push(format!("find {service} / {account}"));
            if self.fail {
                return Err("User interaction is not allowed.".into());
            }
            Ok(self.items.borrow().get(&(service.to_owned(), account.to_owned())).cloned())
        }
        fn add(&self, service: &str, account: &str, password: &[u8]) -> Result<(), String> {
            self.calls.borrow_mut().push(format!("add {service} / {account}"));
            self.items.borrow_mut().insert((service.to_owned(), account.to_owned()), password.to_vec());
            Ok(())
        }
        fn delete(&self, service: &str, account: &str) -> Result<(), String> {
            self.calls.borrow_mut().push(format!("delete {service} / {account}"));
            self.items.borrow_mut().remove(&(service.to_owned(), account.to_owned()));
            Ok(())
        }
    }

    fn names() -> KeychainNames {
        KeychainNames::for_app("OpenBot Code")
    }

    #[test]
    fn names_follow_electron() {
        let names = names();
        assert_eq!(names.service, "OpenBot Code Safe Storage");
        assert_eq!(names.account, "OpenBot Code Key");
        assert_eq!(names.legacy_account, "OpenBot Code");
    }

    #[test]
    fn the_suffixed_item_wins() {
        let keychain = MemoryKeychain::default();
        keychain.items.borrow_mut().insert(("OpenBot Code Safe Storage".into(), "OpenBot Code Key".into()), b"new".to_vec());
        keychain.items.borrow_mut().insert(("OpenBot Code Safe Storage".into(), "OpenBot Code".into()), b"old".to_vec());
        assert_eq!(safe_storage_password(&keychain, &names(), true).unwrap(), b"new");
        assert_eq!(keychain.calls.borrow().len(), 1);
    }

    #[test]
    fn the_legacy_item_is_moved_when_owning() {
        let keychain = MemoryKeychain::default();
        keychain.items.borrow_mut().insert(("OpenBot Code Safe Storage".into(), "OpenBot Code".into()), b"old".to_vec());
        assert_eq!(safe_storage_password(&keychain, &names(), true).unwrap(), b"old");
        let items = keychain.items.borrow();
        assert_eq!(items.get(&("OpenBot Code Safe Storage".into(), "OpenBot Code Key".into())).map(Vec::as_slice), Some(&b"old"[..]));
        assert!(!items.contains_key(&("OpenBot Code Safe Storage".into(), "OpenBot Code".into())));
    }

    #[test]
    fn the_legacy_item_is_only_read_when_hosted() {
        let keychain = MemoryKeychain::default();
        keychain.items.borrow_mut().insert(("OpenBot Code Safe Storage".into(), "OpenBot Code".into()), b"old".to_vec());
        assert_eq!(safe_storage_password(&keychain, &names(), false).unwrap(), b"old");
        assert_eq!(keychain.items.borrow().len(), 1);
        assert!(keychain.calls.borrow().iter().all(|c| c.starts_with("find")));
    }

    #[test]
    fn a_missing_item_is_made_only_when_owning() {
        let keychain = MemoryKeychain::default();
        assert!(safe_storage_password(&keychain, &names(), false).is_err());
        assert!(keychain.items.borrow().is_empty());
        let password = safe_storage_password(&keychain, &names(), true).unwrap();
        assert_eq!(password.len(), 24);
        assert_eq!(super::super::crypto::node_base64_decode(std::str::from_utf8(&password).unwrap()).len(), 16);
        assert_eq!(safe_storage_password(&keychain, &names(), true).unwrap(), password);
    }

    #[test]
    fn a_failed_lookup_is_an_error_and_writes_nothing() {
        let keychain = MemoryKeychain { fail: true, ..MemoryKeychain::default() };
        assert!(safe_storage_password(&keychain, &names(), true).is_err());
        assert_eq!(keychain.calls.borrow().len(), 1);
    }
}
