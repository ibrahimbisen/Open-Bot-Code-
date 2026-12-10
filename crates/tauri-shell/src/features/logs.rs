//! The main log file: port of `startMainLog` (`src/main/provider-log.ts`), `appendRemoteDiagnosticLog`
//! (`src/main/remote-diagnostics.ts`), the line format of `createCodeBotLogger` (`packages/logging`) and the failure
//! report of `src/main/index.ts` (`reportMainProcessFailure`).
//!
//! - Place: `<userData>/logs/main/main.log` (Electron's main log). At 1 MiB the file moves to `main.log.1` (the older
//!   one goes) and a new file starts. The file is made with mode 0600 (owner only).
//! - Lines: `<ISO time> <LEVEL> [main] <message>` plus the event's fields, each line through `redactText` and the
//!   `token=...` rule of the diagnostic logs. Level from `CODEBOT_LOG_LEVEL` (trace, debug, info, warn, error;
//!   default info), as `createCodeBotLogger`.
//! - The log starts in `setup` (Electron: after the single-instance lock); lines before go to stderr only.
//! - A panic of the shell is logged as an error first (Electron: `Main process uncaughtException:`), then the
//!   previous panic hook runs.
//!
//! Crash dumps: Electron's Crashpad (`crashReporter.start({ uploadToServer: false })`, `<userData>/Crashpad`) has no
//! Tauri counterpart; the systems keep their own reports (macOS `~/Library/Logs/DiagnosticReports`, Windows Error
//! Reporting, Linux `systemd-coredump`).
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::Context;

/// `MAX_LOG_BYTES` of `remote-diagnostics.ts`.
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// `<userData>/logs/main/main.log`.
pub fn main_log_path(user_data: &Path) -> PathBuf {
    user_data.join("logs").join("main").join("main.log")
}

/// The open main log.
struct Open {
    path: PathBuf,
    file: Option<(File, u64)>,
}

static MAIN_LOG: Mutex<Option<Open>> = Mutex::new(None);

/// `startMainLog(join(userData, "logs"))`.
pub fn start(user_data: &Path) {
    *MAIN_LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(Open { path: main_log_path(user_data), file: None });
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("Main process panic: {info}");
        // Electron's `uncaughtException` during the start: the start failed.
        super::start_attempts::failed(super::start_attempts::Failure::Exception);
        previous(info);
    }));
}

/// Appends lines (each line redacted), with the move to `.1` at the size limit (`writeDiagnosticEffect`).
fn append(open: &mut Open, text: &str) -> std::io::Result<()> {
    if open.file.as_ref().is_none_or(|(_, size)| *size >= MAX_LOG_BYTES) {
        open.file = None;
        if let Some(directory) = open.path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        if std::fs::metadata(&open.path).is_ok_and(|meta| meta.len() >= MAX_LOG_BYTES) {
            let mut rotated = open.path.clone().into_os_string();
            rotated.push(".1");
            std::fs::rename(&open.path, rotated)?;
        }
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(&open.path)?;
        let size = file.metadata()?.len();
        open.file = Some((file, size));
    }
    let clean: String = text.split('\n').map(redact_line).collect::<Vec<_>>().join("\n");
    if let Some((file, size)) = open.file.as_mut() {
        file.write_all(clean.as_bytes())?;
        *size += clean.len() as u64;
    }
    Ok(())
}

/// `redactDiagnosticLine`: `redactText`, then `token[=: ]+[A-Za-z0-9._-]{8,}` (any case) becomes `[redacted]`.
pub fn redact_line(line: &str) -> String {
    token_rule(&codebot_runtime::redaction::redact_text(line))
}

/// `.replace(/token[=: ]+[A-Za-z0-9._-]{8,}/giu, "[redacted]")`.
fn token_rule(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    let mut index = 0;
    while index + 5 <= bytes.len() {
        if bytes[index..index + 5].eq_ignore_ascii_case(b"token") {
            let mut cursor = index + 5;
            while cursor < bytes.len() && matches!(bytes[cursor], b'=' | b':' | b' ') {
                cursor += 1;
            }
            let value_start = cursor;
            while cursor < bytes.len() && (bytes[cursor].is_ascii_alphanumeric() || matches!(bytes[cursor], b'.' | b'_' | b'-')) {
                cursor += 1;
            }
            if value_start > index + 5 && cursor - value_start >= 8 {
                out.push_str(&text[start..index]);
                out.push_str("[redacted]");
                start = cursor;
                index = cursor;
                continue;
            }
        }
        index += 1;
    }
    out.push_str(&text[start..]);
    out
}

/// `resolveLogLevel(process.env.CODEBOT_LOG_LEVEL)`.
pub fn threshold(raw: Option<&str>) -> Level {
    match raw {
        Some("trace") => Level::TRACE,
        Some("debug") => Level::DEBUG,
        Some("warn") => Level::WARN,
        Some("error") => Level::ERROR,
        _ => Level::INFO,
    }
}

/// `new Date().toISOString()` of a time.
pub fn iso_time(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since.as_secs() as i64;
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Civil date of a day count (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60,
        since.subsec_millis()
    )
}

/// The label of a level (`formatLine`).
fn label(level: &Level) -> &'static str {
    match *level {
        Level::TRACE => "TRACE",
        Level::DEBUG => "DEBUG",
        Level::INFO => "INFO",
        Level::WARN => "WARN",
        Level::ERROR => "ERROR",
    }
}

/// The message and the fields of an event.
#[derive(Default)]
struct Line {
    message: String,
    fields: String,
}

impl Visit for Line {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            let _ = write!(self.fields, " {}={value}", field.name());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            let _ = write!(self.fields, " {}={value:?}", field.name());
        }
    }
}

/// `formatLine(level, "main", message, params)`.
pub fn format_line(time: SystemTime, level: &Level, message: &str, fields: &str) -> String {
    let head = if message.is_empty() { String::new() } else { format!(" {message}") };
    format!("{} {} [main]{head}{fields}", iso_time(time), label(level))
}

/// The tracing layer that writes the main log.
pub struct MainLogLayer {
    threshold: Level,
}

/// The layer for `init_logging` (level from `CODEBOT_LOG_LEVEL`).
pub fn layer() -> MainLogLayer {
    MainLogLayer { threshold: threshold(std::env::var("CODEBOT_LOG_LEVEL").ok().as_deref()) }
}

impl<S: Subscriber> tracing_subscriber::Layer<S> for MainLogLayer {
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
        let level = event.metadata().level();
        if *level > self.threshold {
            return;
        }
        let mut guard = MAIN_LOG.lock().unwrap_or_else(|e| e.into_inner());
        let Some(open) = guard.as_mut() else { return };
        let mut line = Line::default();
        event.record(&mut line);
        let text = format_line(SystemTime::now(), level, &line.message, &line.fields);
        if append(open, &format!("{text}\n")).is_err() {
            open.file = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_line_has_the_electron_format() {
        let time = UNIX_EPOCH + Duration::from_millis(1_765_324_800_123);
        assert_eq!(iso_time(time), "2025-12-10T00:00:00.123Z");
        assert_eq!(iso_time(UNIX_EPOCH + Duration::from_secs(951_782_400)), "2000-02-29T00:00:00.000Z");
        assert_eq!(format_line(time, &Level::WARN, "Keeping this computer awake.", ""), "2025-12-10T00:00:00.123Z WARN [main] Keeping this computer awake.");
        assert_eq!(format_line(time, &Level::INFO, "", " code=3"), "2025-12-10T00:00:00.123Z INFO [main] code=3");
        let logging = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/logging/src/index.ts")).unwrap();
        assert!(logging.contains("return `${new Date().toISOString()} ${level} [${prefix}]${head ? ` ${head}` : \"\"}${tail ? ` ${tail}` : \"\"}`;"));
        assert_eq!(threshold(Some("debug")), Level::DEBUG);
        assert_eq!(threshold(Some("verbose")), Level::INFO);
    }

    #[test]
    fn tokens_are_redacted() {
        assert_eq!(token_rule("auth token=abcdefgh123 next"), "auth [redacted] next");
        assert_eq!(token_rule("TOKEN: abc.def_ghi-j"), "[redacted]");
        assert_eq!(token_rule("a Token =: 12345678/x"), "a [redacted]/x");
        assert_eq!(token_rule("token=short"), "token=short");
        assert_eq!(token_rule("tokens are fine"), "tokens are fine");
        assert!(!redact_line("auth token=abcdefgh123 next").contains("abcdefgh123"));
        assert!(!redact_line("Bearer sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789").contains("abcdefghijklmnop"));
        let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../src/main/remote-diagnostics.ts")).unwrap();
        assert!(source.contains("return redactText(line).replace(/token[=: ]+[A-Za-z0-9._-]{8,}/giu, \"[redacted]\");"));
        assert!(source.contains("const MAX_LOG_BYTES = 1024 * 1024;"));
        assert!(source.contains("appendFile(path, clean, { encoding: \"utf8\", mode: 0o600 })"));
        let main = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../src/main/provider-log.ts")).unwrap();
        assert!(main.contains("const directory = join(logsDirectory, \"main\");"));
        assert!(main.contains("appendRemoteDiagnosticLog(directory, \"main\", `${line}\\n`)"));
    }

    #[test]
    fn the_file_moves_at_the_limit() {
        let folder = tempfile::tempdir().unwrap();
        let path = main_log_path(folder.path());
        assert!(path.ends_with("logs/main/main.log"));
        let mut open = Open { path: path.clone(), file: None };
        append(&mut open, "first\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let big = "x".repeat(MAX_LOG_BYTES as usize);
        append(&mut open, &big).unwrap();
        append(&mut open, "after\n").unwrap();
        let rotated = std::fs::read_to_string(folder.path().join("logs/main/main.log.1")).unwrap();
        assert!(rotated.starts_with("first\n") && rotated.len() as u64 > MAX_LOG_BYTES);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "after\n");
    }
}
