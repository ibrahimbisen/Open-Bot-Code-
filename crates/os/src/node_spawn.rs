//! Child processes started the way Node's `child_process.spawn` starts them on Windows, for the servers on this
//! computer (crates/workspace/src/children.rs).
//!
//! Node (libuv) gives a child its `stdio` entries above 2 through the handle inheritance of the C runtime:
//! `STARTUPINFO.lpReserved2` carries a table of CRT flags and inheritable handles, and the C runtime of the child
//! opens them as its own file descriptors at startup. The server child of the app reads its control lines from
//! descriptor 3 like that (`openLocalServerControl` in src/main/local-server-child.ts: `new Socket({ fd: 3 })`), so
//! the Rust core passes that table exactly like `uv_spawn` (libuv src/win/process.c, process-stdio.c, pipe.c), and the
//! child stays unchanged. Rust's `std::process::Command` cannot set `lpReserved2`, so the Windows part calls
//! `CreateProcessW` itself (node_spawn/windows.rs, the only `unsafe` of this module).
//!
//! The rules around that call are plain functions here that run (and are tested) on every platform:
//! - [`crt_handle_table`] and [`crt_flags`]: the `lpReserved2` bytes and the flag of each descriptor.
//! - [`quote_arg`] and [`command_line`]: libuv's `quote_cmd_arg` and `make_program_args`.
//! - [`environment_block`]: Node's `normalizeSpawnArguments` (names sorted, one per name in any case) and libuv's
//!   `make_program_env` (block sorted by name, the variables Windows needs taken from this process when missing).
//! - [`program_candidates`]: libuv's `search_path` for a program given with its folder.
//!
//! What the child gets is what Node gives it for the same options. For `stdio: ["ignore", "pipe", "pipe", "pipe"]`
//! and `windowsHide: true` (`LocalServers` on Windows):
//! - descriptor 0 is the `NUL` device opened for reading (CRT flags `FOPEN | FDEV`);
//! - descriptors 1, 2 and 3 are named pipes, duplex, byte mode; the child's end is synchronous and has
//!   `GENERIC_READ | GENERIC_WRITE | WRITE_DAC` (CRT flags `FOPEN | FPIPE`), the parent's end is overlapped;
//! - `STARTF_USESTDHANDLES` with descriptors 0 to 2, `STARTF_USESHOWWINDOW` with `SW_HIDE`, `CREATE_NO_WINDOW` and
//!   `CREATE_UNICODE_ENVIRONMENT`;
//! - the child joins a job object of this process with `KILL_ON_JOB_CLOSE`, `BREAKAWAY_OK`, `SILENT_BREAKAWAY_OK`
//!   and `DIE_ON_UNHANDLED_EXCEPTION`, like every child that libuv does not start detached: it ends with this process.
//!
//! Differences that the child cannot see: the child inherits only its own descriptors (a
//! `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`; libuv lets it inherit every inheritable handle, which in a multi-threaded
//! process could hand it the pipe of another child that starts at the same moment), and its handles become
//! inheritable only for the `CreateProcessW` call.
use std::cmp::Ordering;
use std::io;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Child, inherited_fd, spawn};

/// CRT flag of an open descriptor (the `osfile` byte of the C runtime, as libuv sets it).
pub const FOPEN: u8 = 0x01;
/// CRT flag of a pipe.
pub const FPIPE: u8 = 0x08;
/// CRT flag of a device (the `NUL` of an ignored descriptor).
pub const FDEV: u8 = 0x40;
/// The most descriptors one child gets, like libuv (`uv__stdio_create`).
pub const MAX_FDS: usize = 255;

/// The variables that libuv puts into the environment of every child when the given one lacks them (taken from this
/// process): `required_vars` of libuv's src/win/process.c, sorted.
pub const REQUIRED_VARIABLES: [&str; 11] = [
    "HOMEDRIVE",
    "HOMEPATH",
    "LOGONSERVER",
    "PATH",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "USERDOMAIN",
    "USERNAME",
    "USERPROFILE",
    "WINDIR",
];

/// One file descriptor of the child: an entry of Node's `stdio` option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stdio {
    /// `"ignore"`: descriptor 0 gets the `NUL` device for reading, 1 and 2 get it for writing, higher ones stay
    /// closed.
    Ignore,
    /// `"pipe"`: a pipe whose other end the parent keeps.
    Pipe,
}

/// What `spawn` starts (Windows only; the rules are checked by [`prepare`] on every platform).
#[derive(Clone, Debug, Default)]
pub struct SpawnOptions {
    /// The program with its folder (there is no PATH search): tried as given when its name has an extension, then
    /// with `.com` and `.exe` added, like libuv. It is also the first word of the command line.
    pub program: String,
    pub args: Vec<String>,
    /// The whole environment of the child, like Node's `env`.
    pub env: Vec<(String, String)>,
    /// The working folder; this process's own when `None`.
    pub cwd: Option<String>,
    /// Descriptor `i` of the child is `stdio[i]`; descriptors 0 to 2 that are missing are `Ignore`.
    pub stdio: Vec<Stdio>,
    /// Node's `windowsHide`: no console window and `SW_HIDE`.
    pub hide_windows: bool,
}

/// What `CreateProcessW` gets besides handles, worked out from [`SpawnOptions`] like Node and libuv do it.
#[derive(Debug, PartialEq, Eq)]
pub struct Prepared {
    /// The files tried for the program, in order (see [`program_candidates`]).
    pub programs: Vec<String>,
    /// NUL-terminated UTF-16.
    pub command_line: Vec<u16>,
    /// The environment block: NUL-terminated entries, then one more NUL.
    pub environment: Vec<u16>,
    /// NUL-terminated UTF-16.
    pub cwd: Option<Vec<u16>>,
    /// At least 3 entries.
    pub stdio: Vec<Stdio>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_owned())
}

/// Checks `options` like Node does before it spawns (no NUL character anywhere) and builds the command line, the
/// environment block and the descriptor list. `inherited` reads a variable of this process, as UTF-16, for
/// [`REQUIRED_VARIABLES`].
pub fn prepare(options: &SpawnOptions, inherited: impl Fn(&str) -> Option<Vec<u16>>) -> io::Result<Prepared> {
    if options.program.contains('\0') || options.args.iter().any(|arg| arg.contains('\0')) {
        return Err(invalid("The program and its arguments must not contain a NUL character."));
    }
    if options.env.iter().any(|(name, value)| name.contains('\0') || value.contains('\0')) {
        return Err(invalid("The environment must not contain a NUL character."));
    }
    if options.cwd.as_deref().is_some_and(|cwd| cwd.is_empty() || cwd.contains('\0')) {
        return Err(invalid("The working folder must not be empty or contain a NUL character."));
    }
    if options.stdio.len() > MAX_FDS {
        return Err(invalid("A child gets at most 255 file descriptors."));
    }
    let programs = program_candidates(&options.program);
    if programs.is_empty() {
        return Err(invalid("The program must be given with its folder."));
    }
    let mut stdio = options.stdio.clone();
    stdio.resize(stdio.len().max(3), Stdio::Ignore);
    Ok(Prepared {
        programs,
        command_line: command_line(&options.program, &options.args),
        environment: environment_block(options.env.iter().map(|(name, value)| (name.as_str(), value.as_str())), inherited),
        cwd: options.cwd.as_deref().map(|cwd| cwd.encode_utf16().chain([0]).collect()),
        stdio,
    })
}

/// The CRT flags of descriptor `fd` in the inheritance table (libuv `uv__stdio_create`).
pub fn crt_flags(fd: usize, stdio: Stdio) -> u8 {
    match stdio {
        Stdio::Pipe => FOPEN | FPIPE,
        Stdio::Ignore if fd <= 2 => FOPEN | FDEV,
        Stdio::Ignore => 0,
    }
}

/// The `lpReserved2` table of the C runtime for `fds` (CRT flags, raw handle value) in descriptor order: a 32-bit
/// count, then one flag byte per descriptor, then one pointer-sized handle per descriptor, packed without padding.
/// A closed descriptor has flags 0 and `INVALID_HANDLE_VALUE` (`usize::MAX`). Windows is little-endian everywhere.
pub fn crt_handle_table(fds: &[(u8, usize)]) -> Vec<u8> {
    let count = u32::try_from(fds.len()).unwrap_or(u32::MAX);
    let mut table = Vec::with_capacity(4 + fds.len() * (1 + size_of::<usize>()));
    table.extend_from_slice(&count.to_le_bytes());
    table.extend(fds.iter().map(|(flags, _)| *flags));
    for (_, handle) in fds {
        table.extend_from_slice(&handle.to_le_bytes());
    }
    table
}

const QUOTE: u16 = b'"' as u16;
const BACKSLASH: u16 = b'\\' as u16;
const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;
const EQUALS: u16 = b'=' as u16;

/// Appends `arg` to a command line the way libuv's `quote_cmd_arg` writes it, so that the C runtime of the child
/// (and `CommandLineToArgvW`) reads it back unchanged: no quotes when it has no space, tab or quote; plain quotes
/// around it when it has no quote or backslash; otherwise quotes, with every quote escaped and the backslashes
/// before a quote or before the closing quote doubled.
pub fn quote_arg(arg: &[u16], out: &mut Vec<u16>) {
    if arg.is_empty() {
        out.extend([QUOTE, QUOTE]);
        return;
    }
    if !arg.iter().any(|&unit| unit == SPACE || unit == TAB || unit == QUOTE) {
        out.extend_from_slice(arg);
        return;
    }
    if !arg.iter().any(|&unit| unit == QUOTE || unit == BACKSLASH) {
        out.push(QUOTE);
        out.extend_from_slice(arg);
        out.push(QUOTE);
        return;
    }
    // libuv writes the argument backwards, so it knows whether a backslash comes before a quote, then reverses it.
    out.push(QUOTE);
    let start = out.len();
    let mut quote_hit = true;
    for &unit in arg.iter().rev() {
        out.push(unit);
        if quote_hit && unit == BACKSLASH {
            out.push(BACKSLASH);
        } else if unit == QUOTE {
            quote_hit = true;
            out.push(BACKSLASH);
        } else {
            quote_hit = false;
        }
    }
    out[start..].reverse();
    out.push(QUOTE);
}

/// The NUL-terminated command line of libuv's `make_program_args`: the program as it was given (Node's `file`, the
/// child's `argv[0]`) and each argument, quoted by [`quote_arg`] and separated by one space.
pub fn command_line(program: &str, args: &[String]) -> Vec<u16> {
    let mut line = Vec::new();
    for (index, arg) in std::iter::once(program).chain(args.iter().map(String::as_str)).enumerate() {
        if index > 0 {
            line.push(SPACE);
        }
        let wide: Vec<u16> = arg.encode_utf16().collect();
        quote_arg(&wide, &mut line);
    }
    line.push(0);
    line
}

/// A UTF-16 unit in upper case the way `CompareStringOrdinal(.., bIgnoreCase = TRUE)` compares it: its simple
/// uppercase mapping, or the unit itself (surrogates, and letters whose uppercase is not one BMP character).
fn upcase(unit: u16) -> u16 {
    char::from_u32(u32::from(unit))
        .and_then(|letter| {
            let mut upper = letter.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(single), None) => u16::try_from(u32::from(single)).ok(),
                _ => None,
            }
        })
        .unwrap_or(unit)
}

/// The name of an entry `NAME=value`: the units before the first `=` (libuv `env_strncmp`).
fn entry_name(entry: &[u16]) -> &[u16] {
    let end = entry.iter().position(|&unit| unit == EQUALS).unwrap_or(entry.len());
    &entry[..end]
}

/// Orders names like libuv's `env_strncmp`: `CompareStringOrdinal` ignoring case.
fn compare_names(left: &[u16], right: &[u16]) -> Ordering {
    left.iter().map(|&unit| upcase(unit)).cmp(right.iter().map(|&unit| upcase(unit)))
}

/// The environment block that Node and libuv give a child for `env`:
/// 1. Node (`normalizeSpawnArguments` on Windows): the names sorted by UTF-16 units, and of names that are equal in
///    upper case (`toUpperCase`) only the first is kept; each pair becomes `name=value`.
/// 2. libuv (`make_program_env`): the entries sorted by name ignoring case; each of [`REQUIRED_VARIABLES`] that is
///    missing is added at its place with the value `inherited` gives (it is left out when this process has none
///    either); every entry ends with a NUL and the block with one more (two NULs for an empty block).
pub fn environment_block<'a>(
    env: impl IntoIterator<Item = (&'a str, &'a str)>,
    inherited: impl Fn(&str) -> Option<Vec<u16>>,
) -> Vec<u16> {
    let mut pairs: Vec<(&str, &str)> = env.into_iter().collect();
    pairs.sort_by(|left, right| left.0.encode_utf16().cmp(right.0.encode_utf16()));
    let mut seen = std::collections::HashSet::new();
    pairs.retain(|(name, _)| seen.insert(name.to_uppercase()));
    let mut entries: Vec<Vec<u16>> =
        pairs.iter().map(|(name, value)| format!("{name}={value}").encode_utf16().collect()).collect();
    entries.sort_by(|left, right| compare_names(entry_name(left), entry_name(right)));

    let mut block = Vec::new();
    let mut given = entries.iter().peekable();
    let mut required = REQUIRED_VARIABLES.iter().peekable();
    loop {
        let order = match (required.peek(), given.peek()) {
            (None, None) => break,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(name), Some(entry)) => {
                let name: Vec<u16> = name.encode_utf16().collect();
                compare_names(&name, entry_name(entry))
            }
        };
        if order == Ordering::Less {
            let name = required.next().expect("peeked");
            if let Some(value) = inherited(name) {
                block.extend(name.encode_utf16());
                block.push(EQUALS);
                block.extend(value);
                block.push(0);
            }
            continue;
        }
        if order == Ordering::Equal {
            required.next();
        }
        block.extend_from_slice(given.next().expect("peeked"));
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// The files that libuv's `search_path` tries for a program given with its folder, in order: the path as given when
/// the name has an extension (a dot that is not its last character), then the path with `.com`, then with `.exe` (no
/// dot is added after a name that ends with one). Empty when `program` has no folder (libuv would search PATH;
/// `spawn` takes paths only), or when the name is empty or `.`.
pub fn program_candidates(program: &str) -> Vec<String> {
    let Some(separator) = program.rfind(['\\', '/', ':']) else { return Vec::new() };
    let name = &program[separator + 1..];
    if name.is_empty() || name == "." {
        return Vec::new();
    }
    let has_extension = name.find('.').is_some_and(|dot| dot + 1 < name.len());
    let dot = if name.ends_with('.') { "" } else { "." };
    let mut candidates = Vec::with_capacity(3);
    if has_extension {
        candidates.push(program.to_owned());
    }
    candidates.extend(["com", "exe"].map(|extension| format!("{program}{dot}{extension}")));
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn quoted(arg: &str) -> String {
        let mut out = Vec::new();
        quote_arg(&wide(arg), &mut out);
        String::from_utf16(&out).unwrap()
    }

    /// The C runtime's reading of a command line (the rules of `CommandLineToArgvW` for every word but the first):
    /// words split at spaces and tabs outside quotes; 2n backslashes and a quote give n backslashes and toggle the
    /// quotes; 2n+1 backslashes and a quote give n backslashes and a quote; other backslashes stay.
    fn split_words(line: &str) -> Vec<String> {
        let chars: Vec<char> = line.chars().collect();
        let mut words = Vec::new();
        let mut index = 0;
        while index < chars.len() {
            while index < chars.len() && (chars[index] == ' ' || chars[index] == '\t') {
                index += 1;
            }
            if index == chars.len() {
                break;
            }
            let (mut word, mut quoted) = (String::new(), false);
            while index < chars.len() && (quoted || (chars[index] != ' ' && chars[index] != '\t')) {
                let mut backslashes = 0;
                while index < chars.len() && chars[index] == '\\' {
                    backslashes += 1;
                    index += 1;
                }
                if index < chars.len() && chars[index] == '"' {
                    word.extend(std::iter::repeat_n('\\', backslashes / 2));
                    if backslashes % 2 == 1 {
                        word.push('"');
                    } else {
                        quoted = !quoted;
                    }
                    index += 1;
                } else {
                    word.extend(std::iter::repeat_n('\\', backslashes));
                    if index < chars.len() && (quoted || (chars[index] != ' ' && chars[index] != '\t')) {
                        word.push(chars[index]);
                        index += 1;
                    }
                }
            }
            words.push(word);
        }
        words
    }

    #[test]
    fn quotes_arguments_like_libuv() {
        // The examples of libuv's quote_cmd_arg.
        assert_eq!(quoted(r#"hello"world"#), r#""hello\"world""#);
        assert_eq!(quoted(r#"hello""world"#), r#""hello\"\"world""#);
        assert_eq!(quoted(r"hello\world"), r"hello\world");
        assert_eq!(quoted(r"hello\\world"), r"hello\\world");
        assert_eq!(quoted(r#"hello\"world"#), r#""hello\\\"world""#);
        assert_eq!(quoted(r#"hello\\"world"#), r#""hello\\\\\"world""#);
        assert_eq!(quoted(r"hello world\"), r#""hello world\\""#);
        // The other branches: empty, nothing to quote, spaces without quotes or backslashes.
        assert_eq!(quoted(""), r#""""#);
        assert_eq!(quoted("--user-data-dir=C:\\Users\\a\\x"), "--user-data-dir=C:\\Users\\a\\x");
        assert_eq!(quoted("two words\tand a tab"), "\"two words\tand a tab\"");
        assert_eq!(quoted(r"C:\Program Files\App\x"), r#""C:\Program Files\App\x""#);
    }

    #[test]
    fn the_child_reads_every_argument_back() {
        let args: Vec<String> = [
            "",
            "plain",
            "two words",
            r#"say "hi""#,
            r"trailing\",
            r"trailing space\ ",
            r#"back\"quote"#,
            r#"\\"\\"#,
            r"C:\Program Files\CodeBot\",
            "--user-data-dir=C:\\Users\\Ada Lovelace\\AppData\\Roaming\\CodeBot\\local-servers\\x",
            "caf\u{e9} \u{1f600}",
        ]
        .map(String::from)
        .to_vec();
        let line = command_line(r"C:\Program Files\CodeBot\CodeBot.exe", &args);
        assert_eq!(line.last(), Some(&0), "NUL-terminated");
        let text = String::from_utf16(&line[..line.len() - 1]).unwrap();
        assert!(text.starts_with(r#""C:\Program Files\CodeBot\CodeBot.exe" "#), "{text}");
        assert_eq!(split_words(&text)[1..], args[..]);
        assert_eq!(String::from_utf16(&command_line(r"C:\app.exe", &[])).unwrap(), "C:\\app.exe\0");
    }

    #[test]
    fn builds_the_crt_table_like_libuv() {
        // Node's ["ignore", "pipe", "pipe", "pipe"]: NUL, then three pipe ends.
        let stdio = [Stdio::Ignore, Stdio::Pipe, Stdio::Pipe, Stdio::Pipe];
        let flags: Vec<u8> = stdio.iter().enumerate().map(|(fd, kind)| crt_flags(fd, *kind)).collect();
        assert_eq!(flags, [FOPEN | FDEV, FOPEN | FPIPE, FOPEN | FPIPE, FOPEN | FPIPE]);
        assert_eq!((FOPEN | FDEV, FOPEN | FPIPE), (0x41, 0x09));
        let handles = [0x10usize, 0x24, 0x38, 0x4c];
        let fds: Vec<(u8, usize)> = flags.iter().copied().zip(handles).collect();
        let table = crt_handle_table(&fds);
        let width = size_of::<usize>();
        assert_eq!(table.len(), 4 + 4 + 4 * width, "count, 4 flag bytes, 4 handles, no padding");
        assert_eq!(table[..4], [4, 0, 0, 0]);
        assert_eq!(table[4..8], [0x41, 0x09, 0x09, 0x09]);
        for (fd, handle) in handles.iter().enumerate() {
            let at = 8 + fd * width;
            assert_eq!(table[at..at + width], handle.to_le_bytes()[..], "handle of descriptor {fd}");
        }
        // An ignored descriptor above 2 is closed: flags 0 and INVALID_HANDLE_VALUE.
        assert_eq!(crt_flags(4, Stdio::Ignore), 0);
        let closed = crt_handle_table(&[(FOPEN | FDEV, 1), (FOPEN | FPIPE, 2), (FOPEN | FPIPE, 3), (0, usize::MAX)]);
        assert_eq!(closed[7], 0);
        assert!(closed[8 + 3 * width..].iter().all(|&byte| byte == 0xff));
    }

    fn block_entries(block: &[u16]) -> Vec<String> {
        assert!(block.ends_with(&[0, 0]), "a block ends with two NULs");
        let body = &block[..block.len() - 1];
        body.split(|&unit| unit == 0).filter(|entry| !entry.is_empty()).map(|entry| String::from_utf16(entry).unwrap()).collect()
    }

    #[test]
    fn builds_the_environment_like_node_and_libuv() {
        let parent = |name: &str| match name {
            "SYSTEMROOT" => Some(wide(r"C:\Windows")),
            "WINDIR" => Some(wide(r"C:\Windows")),
            "TEMP" => Some(wide("")),
            "USERPROFILE" => Some(wide(r"C:\Users\Ada")),
            _ => None,
        };
        let env = [
            ("Path", r"C:\bin"),
            ("PATH", r"C:\other"),
            ("zeta", "last"),
            ("CODEBOT_LOCAL_SERVER_CHILD", "1"),
            ("UserProfile", r"D:\Profile"),
            ("a=b", "c"),
        ];
        let entries = block_entries(&environment_block(env, parent));
        assert_eq!(
            entries,
            [
                // "a=b" is the variable "a" with the value "b=c", as Windows reads "a=b=c".
                "a=b=c",
                "CODEBOT_LOCAL_SERVER_CHILD=1",
                // "PATH" sorts before "Path" (by UTF-16 unit) and wins; PATH is not taken from this process.
                r"PATH=C:\other",
                r"SYSTEMROOT=C:\Windows",
                "TEMP=",
                // Given in another case: kept as given, not taken from this process.
                r"UserProfile=D:\Profile",
                r"WINDIR=C:\Windows",
                "zeta=last",
            ]
        );
        assert_eq!(environment_block([], |_| None), [0, 0], "an empty block");
        let sorted = block_entries(&environment_block([("b", "2"), ("C", "3"), ("a", "1")], |_| None));
        assert_eq!(sorted, ["a=1", "b=2", "C=3"], "the block is sorted ignoring case");
        let unicode = block_entries(&environment_block([("\u{e9}t\u{e9}", "x"), ("\u{c9}T\u{c9}", "y")], |_| None));
        assert_eq!(unicode, ["\u{c9}T\u{c9}=y"], "Node keeps one of two names that are equal in upper case");
    }

    #[test]
    fn finds_the_program_files_like_libuv() {
        assert_eq!(program_candidates(r"C:\Apps\CodeBot.exe"), [r"C:\Apps\CodeBot.exe", r"C:\Apps\CodeBot.exe.com", r"C:\Apps\CodeBot.exe.exe"]);
        assert_eq!(program_candidates(r"C:\Apps\codebot"), [r"C:\Apps\codebot.com", r"C:\Apps\codebot.exe"]);
        assert_eq!(program_candidates(r"C:\Apps\codebot."), [r"C:\Apps\codebot.com", r"C:\Apps\codebot.exe"]);
        assert_eq!(program_candidates(r"\\server\share\v1.2\run.cmd"), [r"\\server\share\v1.2\run.cmd", r"\\server\share\v1.2\run.cmd.com", r"\\server\share\v1.2\run.cmd.exe"]);
        assert_eq!(program_candidates("C:/Apps/node"), ["C:/Apps/node.com", "C:/Apps/node.exe"]);
        assert!(program_candidates("codebot.exe").is_empty(), "no folder: libuv would search PATH");
        assert!(program_candidates(r"C:\Apps\").is_empty() && program_candidates(r"C:\Apps\.").is_empty());
    }

    #[test]
    fn prepares_a_spawn_like_node() {
        let options = SpawnOptions {
            program: r"C:\Apps\CodeBot.exe".into(),
            args: vec!["--user-data-dir=C:\\data".into()],
            env: vec![("A".into(), "1".into())],
            cwd: Some(r"C:\work".into()),
            stdio: vec![Stdio::Ignore, Stdio::Pipe, Stdio::Pipe, Stdio::Pipe],
            hide_windows: true,
        };
        let prepared = prepare(&options, |_| None).unwrap();
        assert_eq!(prepared.programs[0], r"C:\Apps\CodeBot.exe");
        assert_eq!(String::from_utf16(&prepared.command_line).unwrap(), "C:\\Apps\\CodeBot.exe --user-data-dir=C:\\data\0");
        assert_eq!(prepared.environment, wide("A=1\0\0"));
        assert_eq!(prepared.cwd, Some(wide("C:\\work\0")));
        assert_eq!(prepared.stdio.len(), 4);
        let short = prepare(&SpawnOptions { stdio: vec![Stdio::Pipe], ..options.clone() }, |_| None).unwrap();
        assert_eq!(short.stdio, [Stdio::Pipe, Stdio::Ignore, Stdio::Ignore], "descriptors 0 to 2 always exist");

        let refused = |options: SpawnOptions| prepare(&options, |_| None).unwrap_err().kind();
        assert_eq!(refused(SpawnOptions { program: "CodeBot.exe".into(), ..options.clone() }), io::ErrorKind::InvalidInput);
        assert_eq!(refused(SpawnOptions { args: vec!["a\0b".into()], ..options.clone() }), io::ErrorKind::InvalidInput);
        assert_eq!(refused(SpawnOptions { env: vec![("A".into(), "\0".into())], ..options.clone() }), io::ErrorKind::InvalidInput);
        assert_eq!(refused(SpawnOptions { cwd: Some(String::new()), ..options.clone() }), io::ErrorKind::InvalidInput);
        assert_eq!(refused(SpawnOptions { stdio: vec![Stdio::Ignore; 256], ..options }), io::ErrorKind::InvalidInput);
    }
}
