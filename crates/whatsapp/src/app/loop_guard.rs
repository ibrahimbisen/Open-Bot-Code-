//! Port of `whatsapp-loop-guard.ts`: recognises CodeBot's own posts and limits self-chat floods.
//!
//! The TypeScript reads its status texts through `sourceText(...)` and `chatFailureReason` from
//! `messaging-types.ts`. Neither is ported here: the caller supplies the texts in `CodeBotPostTexts` and the
//! failure check as a predicate.
use std::collections::HashSet;

use codebot_messaging::js::{is_js_space, js_trim};

/// `OLD_QUEUED`: the queued text of older CodeBot versions.
const OLD_QUEUED: &str = "Waiting: CodeBot is working on another request. The answer comes here.";
/// `OLD_SPACER` run length: eight braille blanks (U+2800) after a newline.
const SPACER_RUN: usize = 8;
const SELF_CHAT_SPAN_MS: i64 = 10_000;
/// `SELF_CHAT_LIMITS`: (window in ms, most spans allowed in that window).
const SELF_CHAT_LIMITS: [(i64, usize); 3] = [
    (10 * 60_000, 30),
    (60 * 60_000, 120),
    (6 * 60 * 60_000, 360),
];
const SELF_CHAT_KEPT_MS: i64 = 6 * 60 * 60_000;
const SELF_CHAT_PAUSE_MS: i64 = 10 * 60_000;

/// The `sourceText(...)` values that `isOtherCodeBotPost` reads (supplied by the caller).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CodeBotPostTexts {
    /// `status.messaging.queued`.
    pub queued: String,
    /// `status.messaging.busy`.
    pub busy: String,
    /// `status.messaging.failed`.
    pub failed: String,
    /// `status.messaging.noAnswer`.
    pub no_answer: String,
    /// `status.messaging.delegated`.
    pub delegated: String,
    /// `status.messaging.whatsappNoAgent`.
    pub whatsapp_no_agent: String,
    /// `status.messaging.whatsappWelcomeOwn`.
    pub whatsapp_welcome_own: String,
    /// `status.messaging.whatsappWelcomeDedicated`.
    pub whatsapp_welcome_dedicated: String,
    /// `status.messaging.whatsappOtherCodeBot`.
    pub whatsapp_other_codebot: String,
    /// `status.messaging.whatsappPaused`.
    pub whatsapp_paused: String,
    /// `status.messaging.whatsappStopMenu` (the menu is `"\n\n"` followed by this text).
    pub whatsapp_stop_menu: String,
    /// `status.messaging.whatsappApprovalMenu` (the menu is `"\n\n"` followed by this text).
    pub whatsapp_approval_menu: String,
}

/// `isOtherCodeBotPost`. `is_chat_failure` stands for `chatFailureReason(trimmed) !== null`.
pub fn is_other_codebot_post(
    text: &str,
    texts: &CodeBotPostTexts,
    is_chat_failure: impl Fn(&str) -> bool,
) -> bool {
    let trimmed = js_trim(text);
    let posts = [
        OLD_QUEUED,
        texts.queued.as_str(),
        texts.busy.as_str(),
        texts.failed.as_str(),
        texts.no_answer.as_str(),
        texts.delegated.as_str(),
        texts.whatsapp_no_agent.as_str(),
        texts.whatsapp_welcome_own.as_str(),
        texts.whatsapp_welcome_dedicated.as_str(),
        texts.whatsapp_other_codebot.as_str(),
        texts.whatsapp_paused.as_str(),
    ];
    let menus = [
        format!("\n\n{}", texts.whatsapp_stop_menu),
        format!("\n\n{}", texts.whatsapp_approval_menu),
    ];
    has_old_spacer(text)
        || posts.contains(&trimmed)
        || is_chat_failure(trimmed)
        || menus.iter().any(|menu| trimmed.ends_with(menu.as_str()))
}

/// `OLD_SPACER.test(text)`: `/\n⠀{8,}\s*$/u`.
fn has_old_spacer(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    for (index, c) in chars.iter().enumerate() {
        if *c != '\n' {
            continue;
        }
        let run_start = index + 1;
        let mut run_end = run_start;
        while run_end < n && chars[run_end] == '\u{2800}' {
            run_end += 1;
        }
        if run_end - run_start >= SPACER_RUN && chars[run_end..].iter().all(|c| is_js_space(*c)) {
            return true;
        }
    }
    false
}

/// `CANCEL_TEXT`: `/^(cancel|stop)$/i`, tested on the text as given (the caller trims it).
pub fn is_cancel_text(text: &str) -> bool {
    text.eq_ignore_ascii_case("cancel") || text.eq_ignore_ascii_case("stop")
}

/// The result of `WhatsAppSelfChatLimit.check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfChatVerdict {
    /// The message may pass.
    Allow,
    /// This message starts a pause (the limit was passed).
    Pause,
    /// A pause is running; the message is dropped.
    Paused,
}

/// `WhatsAppSelfChatLimit`. The clock is passed to `check` as `at_ms`.
#[derive(Debug, Default)]
pub struct WhatsAppSelfChatLimit {
    spans: HashSet<i64>,
    paused_until: i64,
}

impl WhatsAppSelfChatLimit {
    /// `new WhatsAppSelfChatLimit()`.
    pub fn new() -> Self {
        Self::default()
    }

    /// `WhatsAppSelfChatLimit.check`.
    pub fn check(&mut self, at_ms: i64, text: &str) -> SelfChatVerdict {
        if is_cancel_text(js_trim(text)) {
            return SelfChatVerdict::Allow;
        }
        if at_ms < self.paused_until {
            return SelfChatVerdict::Paused;
        }
        let span_of = |ms_ago: i64| (at_ms - ms_ago).div_euclid(SELF_CHAT_SPAN_MS);
        let kept_after = span_of(SELF_CHAT_KEPT_MS);
        self.spans.retain(|kept| *kept > kept_after);
        self.spans.insert(at_ms.div_euclid(SELF_CHAT_SPAN_MS));
        let over = SELF_CHAT_LIMITS.iter().any(|&(window_ms, max_spans)| {
            let oldest = span_of(window_ms);
            self.spans.iter().filter(|kept| **kept > oldest).count() > max_spans
        });
        if !over {
            return SelfChatVerdict::Allow;
        }
        self.spans.clear();
        self.paused_until = at_ms + SELF_CHAT_PAUSE_MS;
        SelfChatVerdict::Pause
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A start time on a span boundary (divisible by 10 000 ms).
    const BASE: i64 = 1_000_000_000_000;

    fn texts() -> CodeBotPostTexts {
        CodeBotPostTexts {
            queued: "queued text".into(),
            busy: "busy text".into(),
            failed: "failed text".into(),
            no_answer: "no answer text".into(),
            delegated: "delegated text".into(),
            whatsapp_no_agent: "no agent text".into(),
            whatsapp_welcome_own: "welcome own text".into(),
            whatsapp_welcome_dedicated: "welcome dedicated text".into(),
            whatsapp_other_codebot: "other codebot text".into(),
            whatsapp_paused: "paused text".into(),
            whatsapp_stop_menu: "stop menu".into(),
            whatsapp_approval_menu: "approval menu".into(),
        }
    }

    fn no_failure(_: &str) -> bool {
        false
    }

    fn spacer(run: usize) -> String {
        format!("hi\n{}\n", "\u{2800}".repeat(run))
    }

    #[test]
    fn recognises_old_and_current_status_posts() {
        let t = texts();
        assert!(is_other_codebot_post(OLD_QUEUED, &t, no_failure));
        assert!(is_other_codebot_post("  queued text  ", &t, no_failure));
        assert!(!is_other_codebot_post("whatsapp paused", &t, no_failure));
        assert!(is_other_codebot_post("paused text", &t, no_failure));
        assert!(!is_other_codebot_post("Something a person wrote", &t, no_failure));
    }

    #[test]
    fn failure_predicate_is_used_on_trimmed_text() {
        let t = texts();
        let is_failure = |text: &str| text == "Sign in expired";
        assert!(is_other_codebot_post(" Sign in expired \n", &t, is_failure));
        assert!(!is_other_codebot_post("Sign in", &t, is_failure));
    }

    #[test]
    fn old_spacer_needs_newline_eight_blanks_and_only_space_after() {
        let t = texts();
        assert!(is_other_codebot_post(&spacer(8), &t, no_failure));
        assert!(!is_other_codebot_post(&spacer(7), &t, no_failure));
        assert!(!is_other_codebot_post("\u{2800}".repeat(8).as_str(), &t, no_failure));
        assert!(!is_other_codebot_post(format!("\nx{}", "\u{2800}".repeat(8)).as_str(), &t, no_failure));
        let trailing_text = format!("{}z", spacer(8));
        assert!(!is_other_codebot_post(&trailing_text, &t, no_failure));
    }

    #[test]
    fn menus_must_follow_a_blank_line() {
        let t = texts();
        assert!(is_other_codebot_post("Choose:\n\nstop menu", &t, no_failure));
        assert!(is_other_codebot_post("x\n\napproval menu  ", &t, no_failure));
        assert!(!is_other_codebot_post("stop menu", &t, no_failure));
        assert!(!is_other_codebot_post("Choose:\nstop menu", &t, no_failure));
    }

    #[test]
    fn cancel_text_is_exact_and_case_insensitive() {
        assert!(is_cancel_text("cancel"));
        assert!(is_cancel_text("STOP"));
        assert!(!is_cancel_text("cancel now"));
        assert!(!is_cancel_text(" stop"));
        assert!(!is_cancel_text("stopping"));
    }

    #[test]
    fn same_span_counts_once() {
        let mut limit = WhatsAppSelfChatLimit::new();
        for _ in 0..100 {
            assert_eq!(limit.check(BASE + 1, "hello"), SelfChatVerdict::Allow);
        }
    }

    #[test]
    fn ten_minute_window_allows_thirty_spans_then_pauses() {
        let mut limit = WhatsAppSelfChatLimit::new();
        for k in 0..30 {
            assert_eq!(limit.check(BASE + k * 10_000, "hi"), SelfChatVerdict::Allow, "message {k}");
        }
        let pause_at = BASE + 30 * 10_000;
        assert_eq!(limit.check(pause_at, "hi"), SelfChatVerdict::Pause);
        let until = pause_at + SELF_CHAT_PAUSE_MS;
        assert_eq!(limit.check(pause_at + 10_000, "hi"), SelfChatVerdict::Paused);
        assert_eq!(limit.check(until - 1, "hi"), SelfChatVerdict::Paused);
        assert_eq!(limit.check(until, "hi"), SelfChatVerdict::Allow);
    }

    #[test]
    fn cancel_passes_during_a_pause_and_does_not_extend_it() {
        let mut limit = WhatsAppSelfChatLimit::new();
        for k in 0..31 {
            limit.check(BASE + k * 10_000, "hi");
        }
        let pause_at = BASE + 30 * 10_000;
        assert_eq!(limit.check(pause_at + 1, " CANCEL\n"), SelfChatVerdict::Allow);
        assert_eq!(limit.check(pause_at + 2, "hi"), SelfChatVerdict::Paused);
    }

    #[test]
    fn hour_window_allows_120_then_pauses() {
        // One message every 20 s: at most 30 in any 10 minutes, but 121 in the hour.
        let mut limit = WhatsAppSelfChatLimit::new();
        for k in 0..120 {
            assert_eq!(limit.check(BASE + k * 20_000, "hi"), SelfChatVerdict::Allow, "message {k}");
        }
        assert_eq!(limit.check(BASE + 120 * 20_000, "hi"), SelfChatVerdict::Pause);
    }

    #[test]
    fn six_hour_window_allows_360_then_pauses() {
        // One message every 50 s: at most 12 in 10 minutes and 72 in an hour, but 361 in six hours.
        let mut limit = WhatsAppSelfChatLimit::new();
        for k in 0..360 {
            assert_eq!(limit.check(BASE + k * 50_000, "hi"), SelfChatVerdict::Allow, "message {k}");
        }
        assert_eq!(limit.check(BASE + 360 * 50_000, "hi"), SelfChatVerdict::Pause);
    }

    #[test]
    fn old_spans_are_forgotten() {
        let mut limit = WhatsAppSelfChatLimit::new();
        for k in 0..30 {
            limit.check(BASE + k * 10_000, "hi");
        }
        // Seven hours later the old spans are gone, so the next message is alone in its window.
        let later = BASE + 7 * 60 * 60_000;
        assert_eq!(limit.check(later, "hi"), SelfChatVerdict::Allow);
        assert_eq!(limit.spans.len(), 1);
    }
}
