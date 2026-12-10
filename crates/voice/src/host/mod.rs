//! The voice hosts: the child processes that run the speech engine (voice-transcription-host.ts,
//! voice-speech-host.ts). The app starts its own executable with [`FLAG`] and the host kind; requests and answers
//! are JSON lines on stdin and stdout, handled one at a time in order. The host ends when stdin closes, as the
//! Electron host ends when its parent disconnects.
pub mod sherpa;
pub mod signal;
pub mod speech;
pub mod transcription;

use serde_json::{Map, Value};
use std::io::{BufRead, Write};

/// The first argument that makes the app executable a voice host.
pub const FLAG: &str = "--codebot-voice-host";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKind {
    Transcription,
    Speech,
}

impl HostKind {
    pub fn name(self) -> &'static str {
        match self {
            HostKind::Transcription => "transcription",
            HostKind::Speech => "speech",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "transcription" => Some(HostKind::Transcription),
            "speech" => Some(HostKind::Speech),
            _ => None,
        }
    }
}

/// The failures that a host answers with (`VoiceTranscriptionFailure`, `VoiceSpeechFailure`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    RuntimeUnavailable,
    ModelLoadFailed,
    InferenceFailed,
}

impl Failure {
    pub fn name(self) -> &'static str {
        match self {
            Failure::RuntimeUnavailable => "runtime-unavailable",
            Failure::ModelLoadFailed => "model-load-failed",
            Failure::InferenceFailed => "inference-failed",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "runtime-unavailable" => Some(Failure::RuntimeUnavailable),
            "model-load-failed" => Some(Failure::ModelLoadFailed),
            "inference-failed" => Some(Failure::InferenceFailed),
            _ => None,
        }
    }
}

/// Set once `main` has called [`run_if_requested`]: only then may the app start its own executable as a host.
static HOOKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True when this process's `main` runs hosts ([`run_if_requested`] was called).
pub fn hooked() -> bool {
    HOOKED.load(std::sync::atomic::Ordering::SeqCst)
}

/// Runs a voice host when the process was started as one (`<exe> --codebot-voice-host <kind>`), and says so; the
/// caller's `main` returns at once then. Call it first in `main`.
pub fn run_if_requested() -> bool {
    HOOKED.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut arguments = std::env::args().skip(1);
    if arguments.next().as_deref() != Some(FLAG) {
        return false;
    }
    match arguments.next().as_deref().and_then(HostKind::from_name) {
        Some(kind) => run(kind),
        None => eprintln!("unknown voice host"),
    }
    true
}

/// The host loop: one answer line for each valid request line, until stdin closes.
pub fn run(kind: HostKind) {
    let mut output = protocol_output();
    let mut transcriber = transcription::Host::default();
    let mut speaker = speech::Host::default();
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(Value::Object(request)) = serde_json::from_str::<Value>(&line) else { continue };
        let answer = match kind {
            HostKind::Transcription => transcriber.accept(&request),
            HostKind::Speech => speaker.accept(&request),
        };
        let Some(answer) = answer else { continue };
        let written = writeln!(output, "{}", Value::Object(answer)).and_then(|()| output.flush());
        if written.is_err() {
            break;
        }
    }
}

/// The answers go to the real stdout; anything the engine libraries print to stdout goes to stderr instead, so it
/// cannot break the protocol.
#[cfg(unix)]
fn protocol_output() -> Box<dyn Write> {
    let stdout = std::io::stdout();
    match nix::unistd::dup(&stdout) {
        Ok(protocol) => {
            if nix::unistd::dup2_stdout(std::io::stderr()).is_err() {
                return Box::new(stdout);
            }
            Box::new(std::io::LineWriter::new(std::fs::File::from(protocol)))
        }
        Err(_) => Box::new(stdout),
    }
}

#[cfg(not(unix))]
fn protocol_output() -> Box<dyn Write> {
    Box::new(std::io::stdout())
}

/// `id` of a request: a JSON number, given back in the answer.
fn request_id(request: &Map<String, Value>) -> Option<Value> {
    request.get("id").filter(|id| id.is_number()).cloned()
}

fn string<'a>(request: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    request.get(key).and_then(Value::as_str)
}

/// `Number.isInteger(value) && minimum <= value <= maximum`.
fn integer(request: &Map<String, Value>, key: &str, minimum: f64, maximum: f64) -> Option<i64> {
    let value = request.get(key)?.as_f64()?;
    (value.fract() == 0.0 && value >= minimum && value <= maximum).then_some(value as i64)
}

fn pcm(request: &Map<String, Value>) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(string(request, "pcm")?).ok()
}

/// `SESSION_CONFIG_PATTERN`: empty, or a `.cfg` file name of lowercase letters, digits and dashes.
fn is_session_config(value: &str) -> bool {
    value.is_empty()
        || value.strip_suffix(".cfg").is_some_and(|name| {
            !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
}

const MAXIMUM_THREADS: f64 = 64.0;

/// `providerFor(addonPath, sessionConfig)`: the session config next to the library when it is there (the host then
/// runs in that folder, so the engine finds it), else `cpu`.
fn provider_for(library: &str, session_config: &str) -> String {
    if session_config.is_empty() {
        return "cpu".to_owned();
    }
    let directory = std::path::Path::new(library).parent().unwrap_or(std::path::Path::new(""));
    if !directory.join(session_config).exists() {
        return "cpu".to_owned();
    }
    if std::env::set_current_dir(directory).is_err() {
        return "cpu".to_owned();
    }
    format!("cpu:{session_config}")
}

/// The loaded C API libraries, by path. A library stays loaded for the life of the host, as a Node addon does.
#[derive(Default)]
struct Libraries(Vec<(String, &'static sherpa::Api)>);

impl Libraries {
    fn load(&mut self, path: &str) -> Result<&'static sherpa::Api, Failure> {
        if let Some((_, api)) = self.0.iter().find(|(loaded, _)| loaded == path) {
            return Ok(api);
        }
        let api: &'static sherpa::Api =
            Box::leak(Box::new(sherpa::Api::load(std::path::Path::new(path)).ok_or(Failure::RuntimeUnavailable)?));
        self.0.push((path.to_owned(), api));
        Ok(api)
    }
}

fn answer(id: Value, fields: impl IntoIterator<Item = (&'static str, Value)>) -> Map<String, Value> {
    let mut answer = Map::new();
    answer.insert("id".to_owned(), id);
    for (key, value) in fields {
        answer.insert(key.to_owned(), value);
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_configs_follow_the_pattern() {
        for valid in ["", "no-arena.cfg", "a1-b.cfg"] {
            assert!(is_session_config(valid), "{valid}");
        }
        for invalid in [".cfg", "A.cfg", "a_b.cfg", "a.cfg.cfg", "../a.cfg", "a.txt", "a b.cfg"] {
            assert!(!is_session_config(invalid), "{invalid}");
        }
    }
}
