//! The texts the connector posts and reads: the English source texts of `@codebot/i18n` (`sourceText(key)`), and the
//! texts for which `chatFailureReason(text) !== null` (`messaging-types.ts`; the loop guard reads them).
//!
//! `source_texts.json` is recorded from the real TypeScript catalogue by `tools/record-texts.ts` (bun, no network).
//! Record it again when the catalogue changes; the tests check that every key the Rust code uses is in the file.
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use super::loop_guard::CodeBotPostTexts;

const RECORDED: &str = include_str!("source_texts.json");

/// The source texts the connector uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Text {
    Queued,
    Busy,
    Failed,
    NoAnswer,
    Delegated,
    NoAgent,
    ApprovalMenu,
    StopMenu,
    /// Has a `{code}` placeholder: use [`pairing_code_text`].
    PairingCode,
    PairingApproved,
    OwnChat,
    WelcomeOwn,
    WelcomeDedicated,
    OtherCodeBot,
    Paused,
    NotConnected,
    Unsupported,
    TooManySenders,
    NumberNotFound,
    SenderNotFound,
    RequestEnded,
}

impl Text {
    pub const ALL: [Text; 21] = [
        Text::Queued,
        Text::Busy,
        Text::Failed,
        Text::NoAnswer,
        Text::Delegated,
        Text::NoAgent,
        Text::ApprovalMenu,
        Text::StopMenu,
        Text::PairingCode,
        Text::PairingApproved,
        Text::OwnChat,
        Text::WelcomeOwn,
        Text::WelcomeDedicated,
        Text::OtherCodeBot,
        Text::Paused,
        Text::NotConnected,
        Text::Unsupported,
        Text::TooManySenders,
        Text::NumberNotFound,
        Text::SenderNotFound,
        Text::RequestEnded,
    ];

    /// The catalogue key.
    pub fn key(self) -> &'static str {
        match self {
            Text::Queued => "status.messaging.queued",
            Text::Busy => "status.messaging.busy",
            Text::Failed => "status.messaging.failed",
            Text::NoAnswer => "status.messaging.noAnswer",
            Text::Delegated => "status.messaging.delegated",
            Text::NoAgent => "status.messaging.whatsappNoAgent",
            Text::ApprovalMenu => "status.messaging.whatsappApprovalMenu",
            Text::StopMenu => "status.messaging.whatsappStopMenu",
            Text::PairingCode => "status.messaging.whatsappPairingCode",
            Text::PairingApproved => "status.messaging.whatsappPairingApproved",
            Text::OwnChat => "status.messaging.whatsappOwnChat",
            Text::WelcomeOwn => "status.messaging.whatsappWelcomeOwn",
            Text::WelcomeDedicated => "status.messaging.whatsappWelcomeDedicated",
            Text::OtherCodeBot => "status.messaging.whatsappOtherCodeBot",
            Text::Paused => "status.messaging.whatsappPaused",
            Text::NotConnected => "error.messaging.whatsappNotConnected",
            Text::Unsupported => "error.messaging.whatsappUnsupported",
            Text::TooManySenders => "error.messaging.whatsappTooManySenders",
            Text::NumberNotFound => "error.messaging.whatsappNumberNotFound",
            Text::SenderNotFound => "error.messaging.whatsappSenderNotFound",
            Text::RequestEnded => "error.messaging.whatsappRequestEnded",
        }
    }
}

struct Catalogue {
    texts: HashMap<String, String>,
    failures: HashSet<String>,
    posts: CodeBotPostTexts,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recorded {
    texts: HashMap<String, String>,
    failure_texts: Vec<String>,
}

fn catalogue() -> &'static Catalogue {
    static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        // The file is part of the crate; a test parses it, so this cannot fail in a build that passed its tests.
        let recorded: Recorded = serde_json::from_str(RECORDED).unwrap_or(Recorded {
            texts: HashMap::new(),
            failure_texts: Vec::new(),
        });
        let get = |text: Text| recorded.texts.get(text.key()).cloned().unwrap_or_default();
        let posts = CodeBotPostTexts {
            queued: get(Text::Queued),
            busy: get(Text::Busy),
            failed: get(Text::Failed),
            no_answer: get(Text::NoAnswer),
            delegated: get(Text::Delegated),
            whatsapp_no_agent: get(Text::NoAgent),
            whatsapp_welcome_own: get(Text::WelcomeOwn),
            whatsapp_welcome_dedicated: get(Text::WelcomeDedicated),
            whatsapp_other_codebot: get(Text::OtherCodeBot),
            whatsapp_paused: get(Text::Paused),
            whatsapp_stop_menu: get(Text::StopMenu),
            whatsapp_approval_menu: get(Text::ApprovalMenu),
        };
        Catalogue {
            failures: recorded.failure_texts.into_iter().collect(),
            texts: recorded.texts,
            posts,
        }
    })
}

/// `sourceText(key)` for a text without placeholders.
pub fn text(text: Text) -> &'static str {
    catalogue().texts.get(text.key()).map(String::as_str).unwrap_or("")
}

/// `sourceText("status.messaging.whatsappPairingCode", { code })`.
pub fn pairing_code_text(code: &str) -> String {
    text(Text::PairingCode).replacen("{code}", code, 1)
}

/// `chatFailureReason(text) !== null`.
pub fn is_chat_failure(text: &str) -> bool {
    !text.is_empty() && catalogue().failures.contains(text)
}

/// The texts `isOtherCodeBotPost` compares with.
pub fn codebot_post_texts() -> &'static CodeBotPostTexts {
    &catalogue().posts
}

/// `isOtherCodeBotPost(text)`.
pub fn is_other_codebot_post(text: &str) -> bool {
    super::loop_guard::is_other_codebot_post(text, codebot_post_texts(), is_chat_failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_used_key_was_recorded() {
        let recorded: Recorded = serde_json::from_str(RECORDED).expect("source_texts.json parses");
        for key in Text::ALL {
            let value = recorded.texts.get(key.key()).unwrap_or_else(|| panic!("{} is not recorded", key.key()));
            assert!(!value.is_empty(), "{}", key.key());
        }
        assert!(text(Text::PairingCode).contains("{code}"));
        assert!(!pairing_code_text("AB12CD").contains("{code}"));
        assert!(pairing_code_text("AB12CD").contains("AB12CD"));
    }

    #[test]
    fn failures_are_the_recorded_error_texts() {
        // Recorded from `chatFailureReason` of the TypeScript: error texts count, a status text and chat do not.
        assert!(is_chat_failure(text(Text::NotConnected)));
        assert!(is_chat_failure(text(Text::TooManySenders)));
        assert!(!is_chat_failure(text(Text::Queued)));
        assert!(!is_chat_failure("hello"));
        assert!(!is_chat_failure(""));
    }

    #[test]
    fn other_codebot_posts() {
        assert!(is_other_codebot_post(text(Text::Queued)));
        assert!(is_other_codebot_post(&format!("  {}  ", text(Text::Paused))));
        assert!(is_other_codebot_post(&format!("Answer\n\n{}", text(Text::StopMenu))));
        assert!(is_other_codebot_post(text(Text::NotConnected)));
        assert!(!is_other_codebot_post("Please summarise the meeting."));
    }
}
