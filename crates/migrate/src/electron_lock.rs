//! Is the Electron app running on this data folder? Chromium's process singleton leaves its mark in `userData`:
//! - macOS and Linux: `SingletonLock`, a symbolic link to `<hostname>-<pid>` (`process_singleton_posix.cc`). A link
//!   whose process is gone, or is not the app, is stale (Chromium then takes the lock over).
//! - Windows: `lockfile`, held open without write sharing and deleted on close (`process_singleton_win.cc`). The
//!   migration asks for write access: a sharing violation means the app holds it.
//!
//! The check only reads: it never removes or changes a lock.
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElectronLock {
    /// No live Electron instance owns the folder.
    Free,
    /// A live Electron instance owns the folder (the text says which).
    Held(String),
    /// The lock names another computer (a synced or network home folder). Chromium asks the user in this case.
    OtherHost(String),
}

pub const SINGLETON_LOCK: &str = "SingletonLock";
pub const WINDOWS_LOCK_FILE: &str = "lockfile";

pub fn check(user_data: &Path) -> ElectronLock {
    #[cfg(windows)]
    {
        check_windows(user_data)
    }
    #[cfg(not(windows))]
    {
        check_posix(user_data, &local_hostname(), &|pid| process_name(pid))
    }
}

/// The POSIX rule with the host name and the process lookup given (for tests).
pub fn check_posix(user_data: &Path, hostname: &str, process: &dyn Fn(u32) -> Option<String>) -> ElectronLock {
    let Ok(target) = std::fs::read_link(user_data.join(SINGLETON_LOCK)) else {
        return ElectronLock::Free;
    };
    let target = target.to_string_lossy().into_owned();
    let Some((host, pid)) = target.rsplit_once('-') else {
        return ElectronLock::Free;
    };
    let Ok(pid) = pid.parse::<u32>() else {
        return ElectronLock::Free;
    };
    if host != hostname {
        return ElectronLock::OtherHost(format!("{SINGLETON_LOCK} names the computer {host:?} (process {pid})"));
    }
    match process(pid) {
        Some(name) if is_app_process(&name) => ElectronLock::Held(format!("process {pid} ({name}) holds {SINGLETON_LOCK}")),
        _ => ElectronLock::Free,
    }
}

/// The executable names of the Electron app: the packaged app ("OpenBot Code"), a dev run ("Electron"), and the
/// app's old names.
pub fn is_app_process(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let base = name.rsplit(['/', '\\']).next().unwrap_or(&name);
    let base = base.strip_suffix(".exe").unwrap_or(base);
    ["openbot code", "electron", "codebot", "openbot-code"].iter().any(|known| base == *known)
}

#[cfg(not(windows))]
fn local_hostname() -> String {
    nix::unistd::gethostname().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(not(windows))]
fn process_name(pid: u32) -> Option<String> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let mut system = System::new();
    let pid = Pid::from_u32(pid);
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing().with_exe(sysinfo::UpdateKind::Always));
    let process = system.process(pid)?;
    Some(
        process
            .exe()
            .and_then(|exe| exe.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| process.name().to_string_lossy().into_owned()),
    )
}

#[cfg(windows)]
fn check_windows(user_data: &Path) -> ElectronLock {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const FILE_SHARE_DELETE: u32 = 4;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let path = user_data.join(WINDOWS_LOCK_FILE);
    if !path.exists() {
        return ElectronLock::Free;
    }
    let opened = std::fs::OpenOptions::new()
        .write(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(&path);
    match opened {
        Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => {
            ElectronLock::Held(format!("{WINDOWS_LOCK_FILE} is held open by a running app"))
        }
        _ => ElectronLock::Free,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_stale_lock_is_free() {
        let dir = tempfile::tempdir().unwrap();
        let none = |_| None;
        assert_eq!(check_posix(dir.path(), "mac", &none), ElectronLock::Free);
        std::os::unix::fs::symlink("mac-4242", dir.path().join(SINGLETON_LOCK)).unwrap();
        assert_eq!(check_posix(dir.path(), "mac", &none), ElectronLock::Free);
        let other = |_| Some("zsh".to_owned());
        assert_eq!(check_posix(dir.path(), "mac", &other), ElectronLock::Free);
    }

    #[test]
    fn a_live_app_holds_the_folder_and_another_host_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("my-mac.local-4242", dir.path().join(SINGLETON_LOCK)).unwrap();
        let app = |pid| (pid == 4242).then(|| "OpenBot Code".to_owned());
        assert!(matches!(check_posix(dir.path(), "my-mac.local", &app), ElectronLock::Held(_)));
        assert!(matches!(check_posix(dir.path(), "other", &app), ElectronLock::OtherHost(_)));
    }

    #[test]
    fn this_process_is_seen_through_the_real_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let host = local_hostname();
        std::os::unix::fs::symlink(format!("{host}-{}", std::process::id()), dir.path().join(SINGLETON_LOCK)).unwrap();
        assert!(process_name(std::process::id()).is_some());
        assert_eq!(check(dir.path()), ElectronLock::Free);
        assert!(is_app_process("/Applications/OpenBot Code.app/Contents/MacOS/OpenBot Code"));
        assert!(is_app_process("C:\\Program Files\\OpenBot Code\\OpenBot Code.exe"));
        assert!(is_app_process("Electron"));
        assert!(!is_app_process("OpenBot Code Helper (Renderer)"));
    }
}
