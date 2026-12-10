//! Review W-11: a core made without `ServicesConfig::with_system_key_store` chooses test keys for the app's secret
//! cipher by itself. An integration test does not get `cfg!(test)`, and the groups of a core with a data folder use
//! the cipher at once (the vault starts the connectors), so without this rule a test could open the user's real
//! "OpenBot Code Safe Storage" item. Only the app outside its test mode asks for the system key store.
use codebot_core::channels::{self, SECRET_STORAGE_UNAVAILABLE};
use codebot_core::{Services, ServicesConfig};

#[tokio::test]
async fn a_core_without_the_system_key_store_uses_test_keys() {
    let data = tempfile::tempdir().unwrap();
    let services = Services::register_with(
        ServicesConfig::with_shared_folders(Vec::new()).with_user_data(data.path().to_path_buf()),
    );
    // The core chose the key source when it made its groups' context: the system key store cannot win any more.
    assert!(!channels::use_system_keys(), "the core chose the key source before any group ran");
    let sealed = {
        use codebot_services::Cipher;
        let cipher = channels::app_cipher(data.path(), SECRET_STORAGE_UNAVAILABLE);
        let sealed = cipher.encrypt("token").expect("test keys can always seal");
        assert_eq!(cipher.decrypt(&sealed).unwrap(), "token");
        sealed
    };
    // The keys are the test keys of `TEST_KEYS_PASSWORD`: Electron's safe storage format opens with them.
    if cfg!(target_os = "macos") {
        use codebot_os::safe_storage::{Platform, test_keys};
        let keys = test_keys(Platform::current(), channels::TEST_KEYS_PASSWORD);
        assert_eq!(keys.decrypt(&sealed), Some(b"token".to_vec()));
    }
    drop(services);
}
