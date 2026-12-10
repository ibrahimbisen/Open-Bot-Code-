//! The crash note: the part of Electron's `crashReporter.start({ uploadToServer: false })` that the start attempts and
//! the run marker read.
//!
//! Electron writes a minidump to `<data>/Crashpad` when the main process crashes; the next start counts the `.dmp`
//! files made since the last heartbeat (`run_marker::count_crash_dumps`) and so tells a crash from a stop. The Tauri
//! shell has no Crashpad. On a fatal signal (macOS, Linux: `SIGSEGV`, `SIGBUS`, `SIGILL`, `SIGFPE`, `SIGABRT`) or an
//! unhandled exception (Windows), it writes one note file, `<data>/Crashpad/completed/codebot-<pid>-<time>.dmp` (a line
//! of text, not a minidump), then the crash goes on as before: the handler that was there before (Rust's stack
//! overflow report, the default action, the system's crash report) runs. The note is written with calls that are safe
//! in a signal handler (`open`, `write`, `close`), to a path that was made at the start.
use std::path::Path;

/// The text of the note.
const NOTE: &[u8] = b"CodeBot native crash note (not a minidump).\n";

/// Starts the note for this run (the app that holds the data folder, at its start).
pub fn install(user_data: &Path) {
    let directory = user_data.join(super::run_marker::CRASH_DUMPS_FOLDER).join("completed");
    if let Err(error) = std::fs::create_dir_all(&directory) {
        tracing::warn!(%error, "the crash note folder could not be made");
        return;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let path = directory.join(format!("codebot-{}-{}.dmp", std::process::id(), super::run_marker::now_millis() as u64));
    platform::install(&path);
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod platform {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::Path;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    const SIGNALS: [libc::c_int; 5] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGABRT];
    /// `si_code` of a signal that a process sent (`kill`, `raise`).
    #[cfg(target_vendor = "apple")]
    const SI_USER: libc::c_int = 0x10001;
    #[cfg(not(target_vendor = "apple"))]
    const SI_USER: libc::c_int = libc::SI_USER;

    static PATH: OnceLock<CString> = OnceLock::new();
    static PREVIOUS: OnceLock<[libc::sigaction; SIGNALS.len()]> = OnceLock::new();
    static WRITTEN: AtomicBool = AtomicBool::new(false);

    pub fn install(path: &Path) {
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else { return };
        if PATH.set(path).is_err() {
            return;
        }
        // SAFETY: `sigaction` with a zeroed struct, an empty mask and a handler of the `SA_SIGINFO` form; the previous
        // actions are kept for the handler.
        let previous = SIGNALS.map(|signal| unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as *const () as usize;
            action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
            libc::sigemptyset(&raw mut action.sa_mask);
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(signal, &raw const action, &raw mut old);
            old
        });
        let _ = PREVIOUS.set(previous);
    }

    /// Writes the note once, gives the signal back to the previous action and lets it run.
    extern "C" fn on_signal(signal: libc::c_int, info: *mut libc::siginfo_t, _context: *mut libc::c_void) {
        if !WRITTEN.swap(true, Ordering::SeqCst)
            && let Some(path) = PATH.get()
        {
            // SAFETY: async-signal-safe calls on a C string made before; the file is new (O_EXCL).
            unsafe {
                let file = libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC, 0o600 as libc::c_uint);
                if file >= 0 {
                    let _ = libc::write(file, super::NOTE.as_ptr().cast(), super::NOTE.len());
                    let _ = libc::close(file);
                }
            }
        }
        let Some(index) = SIGNALS.iter().position(|known| *known == signal) else { return };
        let Some(previous) = PREVIOUS.get() else { return };
        // SAFETY: the previous action of this signal, kept at the install; `info` is the kernel's.
        unsafe {
            let code = if info.is_null() { SI_USER } else { (*info).si_code };
            if code <= 0 || code == SI_USER {
                // A sent signal does not come again by itself: it is sent again, with the default action.
                libc::signal(signal, libc::SIG_DFL);
                libc::raise(signal);
            } else {
                // A fault comes again when the handler returns, to the previous action.
                libc::sigaction(signal, &raw const previous[index], std::ptr::null_mut());
            }
        }
    }

    #[cfg(test)]
    pub(super) fn path() -> Option<&'static CString> {
        PATH.get()
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod platform {
    use std::os::windows::ffi::OsStrExt as _;
    use std::path::Path;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_NONE, WriteFile};
    use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, LPTOP_LEVEL_EXCEPTION_FILTER, SetUnhandledExceptionFilter};
    use windows::core::PCWSTR;

    static PATH: OnceLock<Vec<u16>> = OnceLock::new();
    static PREVIOUS: OnceLock<LPTOP_LEVEL_EXCEPTION_FILTER> = OnceLock::new();
    static WRITTEN: AtomicBool = AtomicBool::new(false);
    /// `EXCEPTION_CONTINUE_SEARCH`: the system's crash handling goes on.
    const CONTINUE_SEARCH: i32 = 0;

    pub fn install(path: &Path) {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        if PATH.set(wide).is_err() {
            return;
        }
        // SAFETY: the filter is a plain function for the life of the process.
        let previous = unsafe { SetUnhandledExceptionFilter(Some(on_exception)) };
        let _ = PREVIOUS.set(previous);
    }

    unsafe extern "system" fn on_exception(pointers: *const EXCEPTION_POINTERS) -> i32 {
        if !WRITTEN.swap(true, Ordering::SeqCst)
            && let Some(path) = PATH.get()
        {
            // SAFETY: a NUL-terminated wide path made at the install; the file is new.
            unsafe {
                if let Ok(file) = CreateFileW(PCWSTR(path.as_ptr()), FILE_GENERIC_WRITE.0, FILE_SHARE_NONE, None, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, None) {
                    let _ = WriteFile(file, Some(super::NOTE), None, None);
                    let _ = CloseHandle(file);
                }
            }
        }
        match PREVIOUS.get().copied().flatten() {
            // SAFETY: the filter that was there before, with the same arguments.
            Some(previous) => unsafe { previous(pointers) },
            None => CONTINUE_SEARCH,
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    pub fn install(_path: &std::path::Path) {}
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The child: a process that installs the note and then crashes. It runs only as the child of the test below.
    #[test]
    fn crash_child() {
        let Some(folder) = std::env::var_os("CODEBOT_CRASH_NOTE_CHILD") else { return };
        install(Path::new(&folder));
        assert!(platform::path().is_some());
        if std::env::var_os("CODEBOT_CRASH_NOTE_ABORT").is_some() {
            std::process::abort();
        }
        #[allow(unsafe_code)]
        // SAFETY: the crash (a write to address 0) is the purpose of this child process.
        unsafe {
            std::ptr::null_mut::<u8>().write_volatile(1);
        }
        unreachable!("the signal ends the process");
    }

    #[test]
    fn a_sent_signal_also_leaves_a_note() {
        let folder = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "features::crash_note::tests::crash_child", "--nocapture", "--test-threads=1"])
            .env("CODEBOT_CRASH_NOTE_CHILD", folder.path())
            .env("CODEBOT_CRASH_NOTE_ABORT", "1")
            .output()
            .unwrap();
        {
            use std::os::unix::process::ExitStatusExt as _;
            assert_eq!(output.status.signal(), Some(libc::SIGABRT), "{output:?}");
        }
        let notes = std::fs::read_dir(folder.path().join(crate::features::run_marker::CRASH_DUMPS_FOLDER).join("completed")).unwrap().count();
        assert_eq!(notes, 1);
    }

    #[test]
    fn a_crash_leaves_one_note_that_the_next_start_counts() {
        let folder = tempfile::tempdir().unwrap();
        let before = crate::features::run_marker::now_millis() - 1_000.0;
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "features::crash_note::tests::crash_child", "--nocapture", "--test-threads=1"])
            .env("CODEBOT_CRASH_NOTE_CHILD", folder.path())
            .output()
            .unwrap();
        {
            use std::os::unix::process::ExitStatusExt as _;
            assert!(matches!(output.status.signal(), Some(libc::SIGSEGV | libc::SIGBUS)), "{output:?}");
        }
        let dumps = folder.path().join(crate::features::run_marker::CRASH_DUMPS_FOLDER);
        let notes: Vec<_> = std::fs::read_dir(dumps.join("completed")).unwrap().flatten().collect();
        assert_eq!(notes.len(), 1);
        assert_eq!(std::fs::read(notes[0].path()).unwrap(), NOTE);
        let after = crate::features::run_marker::now_millis() + 1_000.0;
        assert_eq!(crate::features::run_marker::count_crash_dumps(&dumps, before, after), 1);
    }
}
