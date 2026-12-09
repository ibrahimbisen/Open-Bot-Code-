//! velmd's machine lines on stdout in sidecar mode (Velm `docs/embed/sidecar.md`, worker VB). Everything else velmd
//! writes goes to stderr; a stdout line that is not one of these is ignored.
//!
//! ```text
//! {"velmd":"ready","port":P,"pid":N,"version":"1.1.0","sha":"<40 hex>","url":"http://127.0.0.1:P","api":2}
//! {"velmd":"error","code":"data-locked"|"usage"|"startup","message":"..."}
//! {"velmd":"stopped","reason":"stdin-eof"|"parent-exit"|"signal"|"shutdown-route"}
//! ```
use serde_json::Value;

/// The sidecar API version this host speaks. A velmd without `api`, or with a lower one, is too old.
pub const MIN_API: u64 = 2;

/// Exit code: bad arguments, missing token, refused folder. Retrying cannot help.
pub const EXIT_USAGE: i32 = 64;
/// Exit code: another velmd holds the data folder's lock. It can clear, so the supervisor retries.
pub const EXIT_DATA_LOCKED: i32 = 75;
/// Exit code: any other start failure (cannot bind the port, I/O).
pub const EXIT_STARTUP: i32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ready {
    pub port: u16,
    pub pid: Option<u32>,
    pub version: Option<String>,
    pub sha: Option<String>,
    pub url: Option<String>,
    pub api: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Ready(Ready),
    /// `code` is `data-locked`, `usage` or `startup` (others are kept as they are).
    Error {
        code: String,
        message: String,
    },
    Stopped {
        reason: String,
    },
    /// Not a velmd machine line.
    Other,
    /// A `"velmd":"ready"` line that cannot be used (no valid port). Treated as a failed start.
    BadReady(String),
}

/// Reads one stdout line.
pub fn parse_line(line: &str) -> Line {
    let line = line.trim();
    if !line.starts_with('{') {
        return Line::Other;
    }
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(line) else {
        return Line::Other;
    };
    let text = |key: &str| map.get(key).and_then(Value::as_str).map(str::to_owned);
    match map.get("velmd").and_then(Value::as_str) {
        Some("ready") => {
            let port = map
                .get("port")
                .and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
                .filter(|p| *p != 0);
            match port {
                Some(port) => Line::Ready(Ready {
                    port,
                    pid: map
                        .get("pid")
                        .and_then(Value::as_u64)
                        .and_then(|p| u32::try_from(p).ok()),
                    version: text("version"),
                    sha: text("sha"),
                    url: text("url"),
                    api: map.get("api").and_then(Value::as_u64),
                }),
                None => Line::BadReady("the ready line has no valid port".to_owned()),
            }
        }
        Some("error") => Line::Error {
            code: text("code").unwrap_or_else(|| "unknown".to_owned()),
            message: text("message").unwrap_or_default(),
        },
        Some("stopped") => Line::Stopped {
            reason: text("reason").unwrap_or_default(),
        },
        _ => Line::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ready_line_gives_the_port_and_the_build() {
        let line = r#"{"velmd":"ready","port":54321,"pid":77,"version":"1.1.0","sha":"0123456789abcdef0123456789abcdef01234567","url":"http://127.0.0.1:54321","api":2}"#;
        assert_eq!(
            parse_line(line),
            Line::Ready(Ready {
                port: 54321,
                pid: Some(77),
                version: Some("1.1.0".into()),
                sha: Some("0123456789abcdef0123456789abcdef01234567".into()),
                url: Some("http://127.0.0.1:54321".into()),
                api: Some(2),
            })
        );
    }

    #[test]
    fn a_ready_line_needs_a_real_port() {
        assert!(matches!(parse_line(r#"{"velmd":"ready"}"#), Line::BadReady(_)));
        assert!(matches!(parse_line(r#"{"velmd":"ready","port":0}"#), Line::BadReady(_)));
        assert!(matches!(
            parse_line(r#"{"velmd":"ready","port":70000}"#),
            Line::BadReady(_)
        ));
        assert!(matches!(
            parse_line(r#"{"velmd":"ready","port":"80"}"#),
            Line::BadReady(_)
        ));
    }

    #[test]
    fn error_and_stopped_lines_are_read() {
        assert_eq!(
            parse_line(r#"{"velmd":"error","code":"data-locked","message":"held by pid 9"}"#),
            Line::Error {
                code: "data-locked".into(),
                message: "held by pid 9".into()
            }
        );
        assert_eq!(
            parse_line(r#"{"velmd":"error"}"#),
            Line::Error {
                code: "unknown".into(),
                message: String::new()
            }
        );
        assert_eq!(
            parse_line(r#"  {"velmd":"stopped","reason":"stdin-eof"}  "#),
            Line::Stopped {
                reason: "stdin-eof".into()
            }
        );
    }

    #[test]
    fn other_lines_are_ignored() {
        for line in [
            "velmd 1.1.0 (abc) — serving 3 board(s)",
            "",
            "{not json",
            "[1,2]",
            r#"{"event":"ready","port":1}"#,
            r#"{"velmd":"banner"}"#,
        ] {
            assert_eq!(parse_line(line), Line::Other, "{line}");
        }
    }
}
