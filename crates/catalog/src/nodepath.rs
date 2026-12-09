const WINDOWS_RESERVED_NAMES: [&str; 28] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4",
    "LPT5", "LPT6", "LPT7", "LPT8", "LPT9", "COM\u{b9}", "COM\u{b2}", "COM\u{b3}", "LPT\u{b9}", "LPT\u{b2}", "LPT\u{b3}",
];

fn is_posix_separator(byte: u8) -> bool {
    byte == b'/'
}

fn is_separator(byte: u8) -> bool {
    byte == b'/' || byte == b'\\'
}

fn is_device_root(byte: u8) -> bool {
    byte.is_ascii_alphabetic()
}

fn is_reserved_name(path: &str, colon: Option<usize>) -> bool {
    let device = match colon {
        Some(index) => &path[..index],
        None => match path.chars().last() {
            None => "",
            Some(last) if last.len_utf16() == 2 => return false,
            Some(last) => &path[..path.len() - last.len_utf8()],
        },
    };
    let upper = device.to_uppercase();
    WINDOWS_RESERVED_NAMES.contains(&upper.as_str())
}

fn normalize_string(path: &str, allow_above_root: bool, separator: char, is_sep: fn(u8) -> bool) -> String {
    let bytes = path.as_bytes();
    let mut res = String::new();
    let mut last_segment_length: usize = 0;
    let mut last_slash: Option<usize> = None;
    let mut dots: i32 = 0;
    let mut code: u8 = 0;
    for i in 0..=bytes.len() {
        if i < bytes.len() {
            code = bytes[i];
        } else if is_sep(code) {
            break;
        } else {
            code = b'/';
        }
        if !is_sep(code) {
            dots = if code == b'.' && dots != -1 { dots + 1 } else { -1 };
            continue;
        }
        let start = last_slash.map_or(0, |at| at + 1);
        let noop = start == i || dots == 1;
        if !noop && dots == 2 {
            let ends_with_dots = res.len() >= 2 && last_segment_length == 2 && res.ends_with("..");
            if !ends_with_dots && !res.is_empty() {
                match res.len().checked_sub(last_segment_length + 1).filter(|_| res.len() > 2) {
                    Some(index) => {
                        res.truncate(index);
                        last_segment_length = res.rfind(separator).map_or(res.len(), |at| res.len() - 1 - at);
                    }
                    None => {
                        res.clear();
                        last_segment_length = 0;
                    }
                }
            } else if allow_above_root {
                if !res.is_empty() {
                    res.push(separator);
                }
                res.push_str("..");
                last_segment_length = 2;
            }
        } else if !noop {
            if !res.is_empty() {
                res.push(separator);
            }
            res.push_str(&path[start..i]);
            last_segment_length = i - start;
        }
        last_slash = Some(i);
        dots = 0;
    }
    res
}

pub fn posix_normalize(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let absolute = path.starts_with('/');
    let trailing = path.ends_with('/');
    let mut normalized = normalize_string(path, !absolute, '/', is_posix_separator);
    if normalized.is_empty() {
        if absolute {
            return "/".to_owned();
        }
        return if trailing { "./".to_owned() } else { ".".to_owned() };
    }
    if trailing {
        normalized.push('/');
    }
    if absolute { format!("/{normalized}") } else { normalized }
}

pub fn posix_join(parts: &[&str]) -> String {
    let kept: Vec<&str> = parts.iter().copied().filter(|part| !part.is_empty()).collect();
    if kept.is_empty() {
        return ".".to_owned();
    }
    posix_normalize(&kept.join("/"))
}

pub fn win32_normalize(path: &str) -> String {
    let bytes = path.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return ".".to_owned();
    }
    if path.encode_utf16().nth(1).is_none() {
        return if is_posix_separator(bytes[0]) { "\\".to_owned() } else { path.to_owned() };
    }
    let mut root_end = 0;
    let mut device: Option<String> = None;
    let mut absolute = false;
    if is_separator(bytes[0]) {
        absolute = true;
        if is_separator(bytes[1]) {
            let mut j = 2;
            let mut last = j;
            while j < len && !is_separator(bytes[j]) {
                j += 1;
            }
            if j < len && j != last {
                let first_part = &path[last..j];
                last = j;
                while j < len && is_separator(bytes[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !is_separator(bytes[j]) {
                        j += 1;
                    }
                    if j == len || j != last {
                        if first_part == "." || first_part == "?" {
                            device = Some(format!("\\\\{first_part}"));
                            root_end = 4;
                            let end = path.find(':').map_or(0, |colon| colon + 1);
                            let possible = if end > 4 { &path[4..end] } else { "" };
                            if !possible.is_empty() && is_reserved_name(possible, Some(possible.len() - 1)) {
                                device = Some(format!("\\\\?\\{possible}"));
                                root_end = 4 + possible.len();
                            }
                        } else if j == len {
                            return format!("\\\\{first_part}\\{}\\", &path[last..]);
                        } else {
                            device = Some(format!("\\\\{first_part}\\{}", &path[last..j]));
                            root_end = j;
                        }
                    }
                }
            }
        } else {
            root_end = 1;
        }
    } else if let Some(colon) = path.find(':').filter(|colon| *colon > 0) {
        if is_device_root(bytes[0]) && colon == 1 {
            device = Some(path[..2].to_owned());
            root_end = 2;
            if len > 2 && is_separator(bytes[2]) {
                absolute = true;
                root_end = 3;
            }
        } else if is_reserved_name(path, Some(colon)) {
            device = Some(path[..=colon].to_owned());
            root_end = colon + 1;
        }
    }
    let mut tail = if root_end < len { normalize_string(&path[root_end..], !absolute, '\\', is_separator) } else { String::new() };
    if tail.is_empty() && !absolute {
        tail.push('.');
    }
    if !tail.is_empty() && is_separator(bytes[len - 1]) {
        tail.push('\\');
    }
    if !absolute && device.is_none() && path.contains(':') {
        let tail_bytes = tail.as_bytes();
        if tail_bytes.len() >= 2 && is_device_root(tail_bytes[0]) && tail_bytes[1] == b':' {
            return format!(".\\{tail}");
        }
        for (index, _) in path.match_indices(':') {
            if index == len - 1 || is_separator(bytes[index + 1]) {
                return format!(".\\{tail}");
            }
        }
    }
    if is_reserved_name(path, path.find(':')) {
        return format!(".\\{}{tail}", device.unwrap_or_default());
    }
    match (device, absolute) {
        (None, true) => format!("\\{tail}"),
        (None, false) => tail,
        (Some(device), true) => format!("{device}\\{tail}"),
        (Some(device), false) => format!("{device}{tail}"),
    }
}

pub fn win32_join(parts: &[&str]) -> String {
    let kept: Vec<&str> = parts.iter().copied().filter(|part| !part.is_empty()).collect();
    let Some(first) = kept.first().map(|part| part.as_bytes()) else {
        return ".".to_owned();
    };
    let mut joined = kept.join("\\");
    let unc_first = first.len() > 2 && is_separator(first[0]) && is_separator(first[1]) && !is_separator(first[2]);
    if !unc_first {
        let slashes = joined.bytes().take_while(|byte| is_separator(*byte)).count();
        if slashes >= 2 {
            joined = format!("\\{}", &joined[slashes..]);
        }
    }
    let reserved = joined.split('\\').filter(|part| !part.is_empty()).any(|part| part.find(':').is_some_and(|colon| is_reserved_name(part, Some(colon))));
    if reserved {
        return joined.replace('/', "\\");
    }
    win32_normalize(&joined)
}

pub fn join(parts: &[&str]) -> String {
    if cfg!(windows) { win32_join(parts) } else { posix_join(parts) }
}
