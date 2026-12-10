//! A voice host on its own: `codebot-voice-host transcription|speech`. The app starts its own executable with
//! `--codebot-voice-host` instead; this binary serves the tests.
fn main() {
    let kind = match std::env::args().nth(1).as_deref() {
        Some("transcription") => codebot_voice::host::HostKind::Transcription,
        Some("speech") => codebot_voice::host::HostKind::Speech,
        _ => {
            eprintln!("usage: codebot-voice-host transcription|speech");
            std::process::exit(2);
        }
    };
    codebot_voice::host::run(kind);
}
