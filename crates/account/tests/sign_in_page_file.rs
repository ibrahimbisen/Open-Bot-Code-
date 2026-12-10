//! Electron's `signInPageOpener`: the sign-in page file is read once and deleted from the environment (child
//! processes do not get it); the account still writes the sign-in address to it when the app is not packaged. Alone in
//! its test binary: it changes the environment, which no other test of this process reads.
#![allow(unsafe_code)]
use std::path::PathBuf;

use codebot_account::{AccountConfig, SIGN_IN_PAGE_FILE_VARIABLE, take_sign_in_page_file};

#[test]
fn the_sign_in_page_file_is_taken_out_of_the_environment() {
    let file = std::env::temp_dir().join("codebot-sign-in-page.txt");
    // SAFETY: the only test of this binary; nothing else reads the environment now.
    unsafe { std::env::set_var(SIGN_IN_PAGE_FILE_VARIABLE, &file) };
    take_sign_in_page_file();
    assert_eq!(std::env::var_os(SIGN_IN_PAGE_FILE_VARIABLE), None, "child processes do not get it");
    let folder = PathBuf::from("/nonexistent-user-data");
    assert_eq!(AccountConfig::from_env(folder.clone(), false).sign_in_page_file, Some(file.clone()));
    assert_eq!(AccountConfig::from_env(folder, true).sign_in_page_file, None, "a packaged app opens the browser");
    // A second call keeps the first value (the variable is gone by then).
    take_sign_in_page_file();
    assert_eq!(AccountConfig::from_env(PathBuf::from("/x"), false).sign_in_page_file, Some(file));
}
