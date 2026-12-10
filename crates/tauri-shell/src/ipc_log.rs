//! The record of the renderer's IPC calls in the test mode (`shell::test_mode`): one line on stderr per `ipc_invoke`,
//! from the first call of the page, so the end-to-end harness can list the channels that the real renderer calls and
//! the ones that the shell refuses. The line is `[ipc-result] ` and a JSON object: `window` (the label of the calling
//! window), `channel`, `outcome` (`answered`, `not_implemented` or `failed`), `ms` and, for `failed`, `message`. The
//! arguments and the answers are not written.
use std::time::Duration;

use serde_json::{Value, json};

/// The start of the error of a channel that the shell does not have.
pub const NOT_IMPLEMENTED: &str = "channel not implemented in the Rust shell: ";

/// The line of one call.
pub fn line(window: &str, channel: &str, result: &Result<Value, String>, elapsed: Duration) -> String {
    let ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    let entry = match result {
        Ok(_) => json!({ "window": window, "channel": channel, "outcome": "answered", "ms": ms }),
        Err(message) if message.starts_with(NOT_IMPLEMENTED) => {
            json!({ "window": window, "channel": channel, "outcome": "not_implemented", "ms": ms })
        }
        Err(message) => {
            json!({ "window": window, "channel": channel, "outcome": "failed", "ms": ms, "message": message })
        }
    };
    format!("[ipc-result] {entry}")
}

/// Writes the line of one call.
pub fn record(window: &str, channel: &str, result: &Result<Value, String>, elapsed: Duration) {
    eprintln!("{}", line(window, channel, result, elapsed));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Value {
        serde_json::from_str(line.strip_prefix("[ipc-result] ").expect("the prefix")).expect("a JSON object")
    }

    #[test]
    fn each_outcome_has_its_line_and_no_arguments_or_answers() {
        let answered = line("main", "app:get-info", &Ok(json!({ "secret": "answer" })), Duration::from_millis(3));
        assert_eq!(
            parsed(&answered),
            json!({ "window": "main", "channel": "app:get-info", "outcome": "answered", "ms": 3 })
        );
        assert!(!answered.contains("secret"));
        let missing = format!("{NOT_IMPLEMENTED}projects:list");
        assert_eq!(
            parsed(&line("main", "projects:list", &Err(missing), Duration::ZERO)),
            json!({ "window": "main", "channel": "projects:list", "outcome": "not_implemented", "ms": 0 })
        );
        let failed = line("chat-local-a", "velm:connect-info", &Err("Velm is off".into()), Duration::from_micros(1500));
        assert_eq!(
            parsed(&failed),
            json!({
                "window": "chat-local-a", "channel": "velm:connect-info", "outcome": "failed", "ms": 1,
                "message": "Velm is off"
            })
        );
        assert!(!failed.contains('\n'), "one line per call");
    }
}
