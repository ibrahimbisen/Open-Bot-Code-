//! The DevTools pipe of the agents' browser (`--remote-debugging-pipe`): CDP runs over two anonymous pipes that only
//! this host and the browser hold, so no TCP port is open and no other process on the computer can reach the browser
//! (a `--remote-debugging-port` has no sign-in: any local program could read every page and cookie through it).
//!
//! The browser reads commands from its fd 3 and writes replies and events to its fd 4; every message is JSON ended by a
//! NUL byte. On Windows there are no inherited fds 3 and 4 for a program started here, so the two pipe handles are made
//! inheritable and named by `--remote-debugging-io-pipes=<read>,<write>` (the switch ChromeDriver uses there).
//!
//! The Windows part could not be run where it was written (macOS): it follows the documented calls (`CreatePipe`,
//! `SetHandleInformation`) and Chromium's switch. While the two handles are inheritable, another program this host
//! starts at the same moment could inherit them too; `SPAWN` keeps the browser starts of this host apart, and a kill
//! command that inherits them only delays the end-of-pipe until it exits.
#![allow(unsafe_code)]

use std::{fs::File, io::Read};

/// Messages larger than this end the connection (a reply that big is a fault; Chrome's own limit is 100 MiB).
pub const MAX_MESSAGE: usize = 256 << 20;

/// The browser's ends of the two pipes, until the browser is started; then only this host's ends stay open.
pub struct BrowserPipes {
    /// Commands to the browser (this host writes).
    pub to_browser: File,
    /// Replies and events from the browser (this host reads).
    pub from_browser: File,
    #[cfg(unix)]
    theirs: Option<(std::os::fd::OwnedFd, std::os::fd::OwnedFd)>,
    #[cfg(windows)]
    theirs: Option<(std::os::windows::io::OwnedHandle, std::os::windows::io::OwnedHandle)>,
}

#[cfg(windows)]
static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl BrowserPipes {
    /// Two new pipes: the browser reads the first and writes the second.
    pub fn new() -> std::io::Result<BrowserPipes> {
        #[cfg(unix)]
        {
            let (their_read, to_browser) = std::io::pipe()?;
            let (from_browser, their_write) = std::io::pipe()?;
            // Above 4, so the two `dup2` calls in the child cannot overwrite each other; close-on-exec, so no other
            // program this host starts gets them (the child's copies at 3 and 4 are made after the fork).
            let theirs = (unix::dup_high(std::os::fd::OwnedFd::from(their_read))?, unix::dup_high(std::os::fd::OwnedFd::from(their_write))?);
            Ok(BrowserPipes {
                to_browser: File::from(std::os::fd::OwnedFd::from(to_browser)),
                from_browser: File::from(std::os::fd::OwnedFd::from(from_browser)),
                theirs: Some(theirs),
            })
        }
        #[cfg(windows)]
        {
            let (their_read, to_browser) = win::pipe()?;
            let (from_browser, their_write) = win::pipe()?;
            Ok(BrowserPipes { to_browser: File::from(to_browser), from_browser: File::from(from_browser), theirs: Some((their_read, their_write)) })
        }
    }

    /// The browser arguments that turn the pipe on.
    pub fn args(&self) -> Vec<String> {
        #[allow(unused_mut)]
        let mut args = vec!["--remote-debugging-pipe".to_string()];
        #[cfg(windows)]
        if let Some((r, w)) = &self.theirs {
            use std::os::windows::io::AsRawHandle;
            args.push(format!("--remote-debugging-io-pipes={},{}", r.as_raw_handle() as usize, w.as_raw_handle() as usize));
        }
        args
    }

    /// Start `cmd` (which has `args`) with the browser's pipe ends, then close them here: the browser holds the only
    /// copies, so the pipe ends when the browser does.
    pub fn spawn(&mut self, cmd: &mut tokio::process::Command) -> std::io::Result<tokio::process::Child> {
        let Some(theirs) = self.theirs.take() else {
            return Err(std::io::Error::other("the browser pipes were already used"));
        };
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let (r, w) = (theirs.0.as_raw_fd(), theirs.1.as_raw_fd());
            // SAFETY: runs in the child between fork and exec and only calls `dup2`, which is async-signal-safe. `r` and
            // `w` are open (owned by `theirs` until after the spawn) and above 4, so neither call closes the other.
            unsafe {
                cmd.pre_exec(move || {
                    if libc::dup2(r, 3) < 0 || libc::dup2(w, 4) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child = cmd.spawn();
            drop(theirs);
            child
        }
        #[cfg(windows)]
        {
            let _one_at_a_time = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
            win::inheritable(&theirs.0, true)?;
            win::inheritable(&theirs.1, true)?;
            let child = cmd.spawn();
            drop(theirs);
            child
        }
    }
}

/// Read NUL-ended messages from `from` and give each to `deliver` until the pipe ends, a message is larger than `max`,
/// or `deliver` returns false. Text that is not UTF-8 is read with U+FFFD in its place (Chrome writes UTF-8).
pub fn read_messages(mut from: impl Read, max: usize, mut deliver: impl FnMut(String) -> bool) {
    let mut pending: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = match from.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        };
        let mut start = 0;
        for (i, b) in chunk[..n].iter().enumerate() {
            if *b == 0 {
                pending.extend_from_slice(&chunk[start..i]);
                let text = String::from_utf8(std::mem::take(&mut pending)).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
                if !deliver(text) {
                    return;
                }
                start = i + 1;
            }
        }
        pending.extend_from_slice(&chunk[start..n]);
        if pending.len() > max {
            return;
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    /// A close-on-exec copy of `fd` numbered 10 or more (the original is closed).
    pub fn dup_high(fd: OwnedFd) -> std::io::Result<OwnedFd> {
        // SAFETY: `fd` is open for the whole call; `F_DUPFD_CLOEXEC` returns a new descriptor this code then owns.
        let copy = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10) };
        if copy < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `copy` is a fresh descriptor owned by nobody else.
        Ok(unsafe { OwnedFd::from_raw_fd(copy) })
    }
}

#[cfg(windows)]
mod win {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation},
        System::Pipes::CreatePipe,
    };

    /// An anonymous pipe `(read end, write end)`; neither end is inheritable.
    pub fn pipe() -> std::io::Result<(OwnedHandle, OwnedHandle)> {
        let (mut read, mut write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: both output slots are valid; no security attributes (not inheritable); default buffer size.
        if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: on success both handles are new and owned by nobody else.
        Ok(unsafe { (OwnedHandle::from_raw_handle(read), OwnedHandle::from_raw_handle(write)) })
    }

    /// Let a program started from now on inherit `h` (or not).
    pub fn inheritable(h: &OwnedHandle, on: bool) -> std::io::Result<()> {
        // SAFETY: `h` is an open handle for the whole call.
        if unsafe { SetHandleInformation(h.as_raw_handle(), HANDLE_FLAG_INHERIT, if on { HANDLE_FLAG_INHERIT } else { 0 }) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader that hands out at most `step` bytes per read (messages split anywhere).
    struct Trickle<'a> {
        data: &'a [u8],
        step: usize,
    }
    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.step.min(buf.len()).min(self.data.len());
            buf[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            Ok(n)
        }
    }

    fn all(data: &[u8], step: usize, max: usize) -> Vec<String> {
        let mut out = vec![];
        read_messages(Trickle { data, step }, max, |m| {
            out.push(m);
            true
        });
        out
    }

    #[test]
    fn messages_end_at_nul_however_the_bytes_arrive() {
        let data = "{\"id\":1}\0{\"method\":\"a\",\"params\":{\"t\":\"\u{2028}é\"}}\0{\"id\":2}\0".as_bytes();
        let want = vec!["{\"id\":1}".to_string(), "{\"method\":\"a\",\"params\":{\"t\":\"\u{2028}é\"}}".to_string(), "{\"id\":2}".to_string()];
        for step in [1, 2, 3, 7, 64, 1 << 20] {
            assert_eq!(all(data, step, MAX_MESSAGE), want, "step {step}");
        }
        // A message cut off by the end of the pipe is not delivered.
        assert_eq!(all(b"{\"id\":1}\0{\"id\":", 5, MAX_MESSAGE), vec!["{\"id\":1}".to_string()]);
    }

    #[test]
    fn a_message_over_the_limit_ends_the_reading() {
        assert_eq!(all(b"{\"id\":1}\0aaaaaaaaaaaaaaaaaaaa\0{\"id\":2}\0", 4, 10), vec!["{\"id\":1}".to_string()]);
    }

    #[test]
    fn the_reader_stops_when_nobody_listens() {
        let mut seen = 0;
        read_messages(&b"a\0b\0c\0"[..], MAX_MESSAGE, |_| {
            seen += 1;
            seen < 2
        });
        assert_eq!(seen, 2);
    }

    #[test]
    fn the_browser_is_told_to_use_the_pipe() {
        let pipes = BrowserPipes::new().unwrap();
        let args = pipes.args();
        assert_eq!(args[0], "--remote-debugging-pipe");
        assert!(!args.iter().any(|a| a.starts_with("--remote-debugging-port")));
        assert_eq!(args.len(), if cfg!(windows) { 2 } else { 1 });
    }

    // A stand-in browser (sh) that echoes fd 3 to fd 4: what this host writes comes back, and nothing else holds the pipe.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_started_program_reads_fd_3_and_writes_fd_4() {
        use std::io::Write;
        let mut pipes = BrowserPipes::new().unwrap();
        let mut cmd = tokio::process::Command::new("/bin/sh");
        cmd.args(["-c", "cat <&3 >&4"]).stdin(std::process::Stdio::null()).kill_on_drop(true);
        let mut child = pipes.spawn(&mut cmd).unwrap();
        let BrowserPipes { mut to_browser, from_browser, .. } = pipes;
        to_browser.write_all(b"{\"id\":1}\0{\"id\":2}\0").unwrap();
        drop(to_browser);
        let got = tokio::task::spawn_blocking(move || {
            let mut out = vec![];
            read_messages(from_browser, MAX_MESSAGE, |m| {
                out.push(m);
                true
            });
            out
        })
        .await
        .unwrap();
        assert_eq!(got, vec!["{\"id\":1}".to_string(), "{\"id\":2}".to_string()]);
        assert!(child.wait().await.unwrap().success());
    }
}
