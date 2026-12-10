//! The permission of this process to use the system key stores: the macOS Keychain, the Windows Credential Manager,
//! and the Linux Secret Service, KWallet and kernel keyring (review W-11).
//!
//! The permission is off until an entry point of the app turns it on with [`allow_system_key_store`]: the Tauri shell
//! outside its test mode, and the sidecars that the Electron app starts with [`ARGUMENT`]. Tests, tools and recorders
//! never turn it on, so they cannot read, make or delete a real item (for example "OpenBot Code Safe Storage").
//! Every call of this crate that reaches a key store checks the permission first. When the permission is off, the
//! call fails with [`NOT_ALLOWED`] before the store is opened, as a denied Keychain prompt fails. The Windows DPAPI
//! keeps no items (the wrapped key is in the `Local State` file of the folder that the caller gives), so it is open.
use std::sync::atomic::{AtomicBool, Ordering};

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// The argument with which the Electron app starts a sidecar that may use the system key stores.
pub const ARGUMENT: &str = "--system-key-store";

/// The error of a key store call when the permission is off.
pub const NOT_ALLOWED: &str = "This process may not use the system key store.";

/// Turns the permission on for the rest of the process. Only the entry points of the app call it.
pub fn allow_system_key_store() {
    ALLOWED.store(true, Ordering::SeqCst);
}

/// Whether this process may use the system key stores.
pub fn system_key_store_allowed() -> bool {
    ALLOWED.load(Ordering::SeqCst)
}

/// `Err(NOT_ALLOWED)` when the permission is off.
pub fn check() -> Result<(), String> {
    if system_key_store_allowed() { Ok(()) } else { Err(NOT_ALLOWED.to_owned()) }
}

/// Whether the arguments of a sidecar (without the program name) ask for the permission ([`ARGUMENT`]).
pub fn requested_by(arguments: impl IntoIterator<Item = String>) -> bool {
    arguments.into_iter().any(|argument| argument == ARGUMENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_argument_asks_for_the_key_store() {
        assert!(requested_by(["--stub-fixtures".to_owned(), ARGUMENT.to_owned()]));
        for other in [vec![], vec!["--system-key-store=1".to_owned()], vec!["system-key-store".to_owned()]] {
            assert!(!requested_by(other.clone()), "{other:?}");
        }
    }
}
