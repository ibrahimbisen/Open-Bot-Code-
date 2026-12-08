//! Windows short (8.3) path, port of `windowsShortPath` in src/main/windows-short-path.ts.
//! Sunshine cannot open some non-ASCII paths on Windows, so any non-ASCII path is replaced by its 8.3 form when that form is
//! ASCII. On other platforms, and for ASCII paths, the path is returned unchanged.

/// `/[^\p{ASCII}]/u` is false: every character is ASCII.
pub fn is_ascii(value: &str) -> bool {
    value.is_ascii()
}

/// The rule, with the system call injected. `query` returns the short path, or `None` when Windows has none (TS: size 0, or a
/// result that does not fit the buffer, or an error).
pub fn short_path_with(path: &str, windows: bool, query: impl FnOnce(&str) -> Option<String>) -> String {
    if !windows || is_ascii(path) {
        return path.to_string();
    }
    match query(path) {
        Some(short) if is_ascii(&short) && !short.is_empty() => short,
        _ => path.to_string(),
    }
}

pub fn short_path(path: &str) -> String {
    short_path_with(path, cfg!(windows), system_short_path)
}

#[cfg(windows)]
#[allow(unsafe_code)] // one Win32 call, see the SAFETY note
fn system_short_path(path: &str) -> Option<String> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetShortPathNameW(long_path: *const u16, short_path: *mut u16, length: u32) -> u32;
    }
    let wide: Vec<u16> = std::ffi::OsStr::new(path).encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is NUL-terminated and outlives both calls; the second call passes a buffer of exactly `size` units.
    unsafe {
        let size = GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0);
        if size == 0 {
            return None;
        }
        let mut buffer = vec![0u16; size as usize];
        let length = GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), size);
        if length == 0 || length >= size {
            return None;
        }
        Some(std::ffi::OsString::from_wide(&buffer[..length as usize]).to_string_lossy().into_owned())
    }
}

#[cfg(not(windows))]
fn system_short_path(_path: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_and_other_platforms_pass_through() {
        assert_eq!(short_path_with("C:\\Users\\a", true, |_| panic!("no query for ASCII")), "C:\\Users\\a");
        assert_eq!(short_path_with("C:\\Üser", false, |_| panic!("no query off Windows")), "C:\\Üser");
    }

    #[test]
    fn short_form_is_used_only_when_ascii() {
        assert_eq!(short_path_with("C:\\Üser\\x", true, |_| Some("C:\\USER~1\\x".into())), "C:\\USER~1\\x");
        assert_eq!(short_path_with("C:\\Üser\\x", true, |_| Some("C:\\Üs~1".into())), "C:\\Üser\\x");
        assert_eq!(short_path_with("C:\\Üser\\x", true, |_| None), "C:\\Üser\\x");
    }
}
