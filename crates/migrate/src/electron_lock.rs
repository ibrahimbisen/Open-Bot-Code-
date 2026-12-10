//! Is the Electron app running on this data folder? Chromium's process singleton leaves its mark in `userData`:
//! - macOS and Linux: `SingletonLock`, a symbolic link to `<hostname>-<pid>` (`process_singleton_posix.cc`). A link
//!   whose process is gone, or is not the app, is stale (Chromium then takes the lock over).
//! - Windows: `lockfile`, held open without write sharing and deleted on close (`process_singleton_win.cc`). The
//!   migration asks for write access: a sharing violation means the app holds it.
//!
//! The folder of each server that runs on this computer (`local-servers/<id>/`) is the data folder of an Electron
//! process of its own, with its own lock: a server process left running counts as the app running.
//!
//! The check only reads: it never removes or changes a lock.
use std::path::Path;
use std::time::SystemTime;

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
    let mut folders = vec![user_data.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(user_data.join(crate::inventory::LOCAL_SERVERS_DIR)) {
        let mut servers: Vec<_> = entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
        servers.sort();
        folders.extend(servers);
    }
    let mut other_host = None;
    for folder in folders {
        match check_folder(&folder) {
            ElectronLock::Free => {}
            ElectronLock::Held(why) => return ElectronLock::Held(why),
            ElectronLock::OtherHost(why) => other_host = other_host.or(Some(why)),
        }
    }
    other_host.map_or(ElectronLock::Free, ElectronLock::OtherHost)
}

fn check_folder(folder: &Path) -> ElectronLock {
    #[cfg(windows)]
    {
        check_windows(folder)
    }
    #[cfg(not(windows))]
    {
        let rules = PosixRules {
            hostname: local_hostname(),
            own_pid: std::process::id(),
            booted_at: Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(sysinfo::System::boot_time())),
            process_started,
        };
        check_posix_with(folder, &rules, &|pid| process_name(pid))
    }
}

/// The facts of this computer that the POSIX rule needs.
#[derive(Debug, Clone)]
pub struct PosixRules {
    pub hostname: String,
    /// This process: a lock that names it is stale (its process id was used again).
    pub own_pid: u32,
    /// When this computer started: a lock made before is stale, also when it names another host name (macOS changes
    /// the host name with the network, so a lock left by a crash can name an old one).
    pub booted_at: Option<SystemTime>,
    /// When a process started (None: not known). A process that started after the lock was made does not own it: the
    /// lock is left by a crash and its process id was given to a new process.
    pub process_started: fn(u32) -> Option<SystemTime>,
}

/// The POSIX rule with the host name and the process lookup given (for tests).
pub fn check_posix(user_data: &Path, hostname: &str, process: &dyn Fn(u32) -> Option<String>) -> ElectronLock {
    let rules = PosixRules { hostname: hostname.to_owned(), own_pid: std::process::id(), booted_at: None, process_started: |_| None };
    check_posix_with(user_data, &rules, process)
}

/// Sysinfo gives the start in whole seconds; a clock can also move a little.
const START_SLACK: std::time::Duration = std::time::Duration::from_secs(2);

pub fn check_posix_with(user_data: &Path, rules: &PosixRules, process: &dyn Fn(u32) -> Option<String>) -> ElectronLock {
    let lock = user_data.join(SINGLETON_LOCK);
    let Ok(target) = std::fs::read_link(&lock) else {
        return ElectronLock::Free;
    };
    let target = target.to_string_lossy().into_owned();
    let Some((host, pid)) = target.rsplit_once('-') else {
        return ElectronLock::Free;
    };
    let Ok(pid) = pid.parse::<u32>() else {
        return ElectronLock::Free;
    };
    let made = std::fs::symlink_metadata(&lock).and_then(|m| m.modified()).ok();
    if made.zip(rules.booted_at).is_some_and(|(made, boot)| made < boot) {
        return ElectronLock::Free;
    }
    if host != rules.hostname {
        return ElectronLock::OtherHost(format!("{SINGLETON_LOCK} names the computer {host:?} (process {pid})"));
    }
    if pid == rules.own_pid {
        return ElectronLock::Free;
    }
    match process(pid) {
        Some(_) if made.zip((rules.process_started)(pid)).is_some_and(|(made, started)| started > made + START_SLACK) => ElectronLock::Free,
        Some(name) if is_app_process(&name) => ElectronLock::Held(format!("process {pid} ({name}) holds {}", lock.display())),
        _ => ElectronLock::Free,
    }
}

/// The executable names of the Electron app: the packaged app ("OpenBot Code"), a dev run ("Electron"), and the
/// app's old names.
pub fn is_app_process(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let base = name.rsplit(['/', '\\']).next().unwrap_or(&name);
    let base = base.strip_suffix(".exe").unwrap_or(base);
    ["openbot code", "electron", "codebot", "openbot-code"].contains(&base)
}

#[cfg(not(windows))]
fn local_hostname() -> String {
    nix::unistd::gethostname().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(not(windows))]
fn process_started(pid: u32) -> Option<SystemTime> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let mut system = System::new();
    let pid = Pid::from_u32(pid);
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
    let started = system.process(pid)?.start_time();
    (started > 0).then(|| SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(started))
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
    #[test]
    fn a_lock_of_this_process_or_from_before_the_start_of_the_computer_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let app = |_| Some("OpenBot Code".to_owned());
        std::os::unix::fs::symlink("mac-77", dir.path().join(SINGLETON_LOCK)).unwrap();
        let now = SystemTime::now();
        let rules = |own_pid, booted_at| PosixRules { hostname: "mac".into(), own_pid, booted_at, process_started: |_| None };
        assert!(matches!(check_posix_with(dir.path(), &rules(1, Some(now - std::time::Duration::from_secs(60))), &app), ElectronLock::Held(_)));
        assert_eq!(check_posix_with(dir.path(), &rules(77, None), &app), ElectronLock::Free);
        assert_eq!(check_posix_with(dir.path(), &rules(1, Some(now + std::time::Duration::from_secs(60))), &app), ElectronLock::Free);
        let renamed = PosixRules { hostname: "mac-2".into(), own_pid: 1, booted_at: Some(now + std::time::Duration::from_secs(60)), process_started: |_| None };
        assert_eq!(check_posix_with(dir.path(), &renamed, &app), ElectronLock::Free, "a crash before a restart, then a new host name");
        let renamed_now = PosixRules { booted_at: Some(now - std::time::Duration::from_secs(60)), ..renamed };
        assert!(matches!(check_posix_with(dir.path(), &renamed_now, &app), ElectronLock::OtherHost(_)));
    }

    #[test]
    fn a_running_server_process_of_the_electron_app_holds_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let server = dir.path().join("local-servers").join("srv-1");
        std::fs::create_dir_all(&server).unwrap();
        let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let host = local_hostname();
        std::os::unix::fs::symlink(format!("{host}-{}", child.id()), server.join(SINGLETON_LOCK)).unwrap();
        assert_eq!(check(dir.path()), ElectronLock::Free, "sleep is not the app");
        let rules = PosixRules { hostname: host.clone(), own_pid: std::process::id(), booted_at: None, process_started };
        let child_pid = child.id();
        let as_app = |pid| (pid == child_pid).then(|| "OpenBot Code".to_owned());
        assert!(matches!(check_posix_with(&server, &rules, &as_app), ElectronLock::Held(_)));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_lock_older_than_its_process_was_left_by_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join(SINGLETON_LOCK);
        std::os::unix::fs::symlink("mac-77", &lock).unwrap();
        let app = |_| Some("OpenBot Code".to_owned());
        let rules = |process_started| PosixRules { hostname: "mac".into(), own_pid: 1, booted_at: None, process_started };
        assert_eq!(check_posix_with(dir.path(), &rules(|_| Some(SystemTime::now() + std::time::Duration::from_secs(600))), &app), ElectronLock::Free);
        assert!(matches!(check_posix_with(dir.path(), &rules(|_| Some(SystemTime::now() - std::time::Duration::from_secs(600))), &app), ElectronLock::Held(_)));
        assert!(matches!(check_posix_with(dir.path(), &rules(|_| Some(SystemTime::now())), &app), ElectronLock::Held(_)), "within the slack");
        assert!(matches!(check_posix_with(dir.path(), &rules(|_| None), &app), ElectronLock::Held(_)));
        let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let started = process_started(child.id()).expect("a start time");
        assert!(started <= SystemTime::now() && started + std::time::Duration::from_secs(60) > SystemTime::now(), "{started:?}");
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
