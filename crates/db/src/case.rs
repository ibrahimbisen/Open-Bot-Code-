//! Lowercasing that follows the same locale rules as the TypeScript side's `String.prototype.toLocaleLowerCase()`.
//!
//! TS lowercases searched text with `toLocaleLowerCase()` (the SQL function `codebot_lowercase` of database-core.ts and
//! the typed query in project-chat-queries.ts / conversation-queries.ts), i.e. with the default locale of the app
//! process. ICU (which V8 uses) has locale rules for lowercasing in three languages only: Turkish and Azeri (`I` -> `ı`,
//! `İ` -> `i`) and Lithuanian (a dot above is kept on `i`/`j` that carry more accents). Everywhere else the full default
//! mapping applies, which is what `str::to_lowercase` does (final sigma included). The rules below are ICU's
//! `ucase_toFullLower` for those locales (Unicode SpecialCasing.txt, conditions `After_I`, `Before_Dot`, `More_Above`).
//!
//! The TS side tells which rules its `toLocaleLowerCase()` follows with each request (`caseLocale`, see
//! `src/main/rust-bridge/db-sync.ts`); [`with_case_locale`] makes them the rules of the calling thread for that request.
//! Without one, `CODEBOT_CASE_LOCALE` (a BCP 47 tag) is the default, else the root rules.
use std::cell::Cell;
use std::sync::OnceLock;
use unicode_normalization::char::canonical_combining_class;

/// The lowercasing rules of a locale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaseLocale {
    /// The default (root) rules of every other locale.
    #[default]
    Root,
    /// Turkish and Azeri (`tr`, `az`).
    Turkic,
    /// Lithuanian (`lt`).
    Lithuanian,
}

impl CaseLocale {
    /// The rules of a BCP 47 / POSIX locale name (`tr`, `tr-TR`, `az_AZ.UTF-8`, `lt`): its language decides.
    pub fn from_tag(tag: &str) -> CaseLocale {
        let language = tag.split(['-', '_', '.', '@']).next().unwrap_or("").to_ascii_lowercase();
        match language.as_str() {
            "tr" | "az" => CaseLocale::Turkic,
            "lt" => CaseLocale::Lithuanian,
            _ => CaseLocale::Root,
        }
    }
}

thread_local! {
    static CURRENT: Cell<Option<CaseLocale>> = const { Cell::new(None) };
}

fn process_default() -> CaseLocale {
    static DEFAULT: OnceLock<CaseLocale> = OnceLock::new();
    *DEFAULT.get_or_init(|| std::env::var("CODEBOT_CASE_LOCALE").map(|tag| CaseLocale::from_tag(&tag)).unwrap_or_default())
}

/// The rules for this thread now: the request's own (`with_case_locale`), else the process default.
pub fn current() -> CaseLocale {
    CURRENT.with(Cell::get).unwrap_or_else(process_default)
}

/// Runs `work` with `locale` as this thread's lowercasing rules (`None`: the process default), then restores the earlier
/// rules (also when `work` panics).
pub fn with_case_locale<T>(locale: Option<CaseLocale>, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<CaseLocale>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.with(|cell| cell.set(self.0));
        }
    }
    let _restore = Restore(CURRENT.with(|cell| cell.replace(locale)));
    work()
}

/// `text.toLocaleLowerCase()` with the rules of [`current`].
pub fn lowercase(text: &str) -> String {
    lowercase_in(text, current())
}

/// ICU's dot type of a character: what the conditions look at.
#[derive(PartialEq)]
enum Dot {
    /// Combining class 0: a base character (ends the search).
    Base,
    /// Combining class 230 (Above).
    Above,
    /// Any other combining class: skipped by the search.
    OtherAccent,
}

fn dot(c: char) -> Dot {
    match canonical_combining_class(c) {
        0 => Dot::Base,
        230 => Dot::Above,
        _ => Dot::OtherAccent,
    }
}

/// `Before_Dot`: U+0307 follows, with only accents of other classes between.
fn followed_by_dot_above(rest: &[char]) -> bool {
    for &c in rest {
        if c == '\u{307}' {
            return true;
        }
        if dot(c) != Dot::OtherAccent {
            return false;
        }
    }
    false
}

/// `More_Above`: an accent of class 230 follows, with only accents of other classes between.
fn followed_by_more_above(rest: &[char]) -> bool {
    for &c in rest {
        match dot(c) {
            Dot::Above => return true,
            Dot::OtherAccent => {}
            Dot::Base => return false,
        }
    }
    false
}

/// `After_I`: an uppercase `I` comes before, with only accents of other classes between.
fn preceded_by_capital_i(before: &[char]) -> bool {
    for &c in before.iter().rev() {
        if c == 'I' {
            return true;
        }
        if dot(c) != Dot::OtherAccent {
            return false;
        }
    }
    false
}

/// The locale mapping of `chars[at]`, when a rule of `locale` applies there (None: the default mapping).
fn special(locale: CaseLocale, chars: &[char], at: usize) -> Option<&'static str> {
    let (before, rest) = (&chars[..at], &chars[at + 1..]);
    match (locale, chars[at]) {
        (CaseLocale::Turkic, '\u{130}') => Some("i"),
        (CaseLocale::Turkic, '\u{307}') if preceded_by_capital_i(before) => Some(""),
        (CaseLocale::Turkic, 'I') if !followed_by_dot_above(rest) => Some("\u{131}"),
        (CaseLocale::Lithuanian, 'I') if followed_by_more_above(rest) => Some("i\u{307}"),
        (CaseLocale::Lithuanian, 'J') if followed_by_more_above(rest) => Some("j\u{307}"),
        (CaseLocale::Lithuanian, '\u{12E}') if followed_by_more_above(rest) => Some("\u{12F}\u{307}"),
        (CaseLocale::Lithuanian, '\u{CC}') => Some("i\u{307}\u{300}"),
        (CaseLocale::Lithuanian, '\u{CD}') => Some("i\u{307}\u{301}"),
        (CaseLocale::Lithuanian, '\u{128}') => Some("i\u{307}\u{303}"),
        _ => None,
    }
}

/// Lowercase `text` with the rules of `locale` (ICU `u_strToLower`).
pub fn lowercase_in(text: &str, locale: CaseLocale) -> String {
    let maybe_special = |c: char| matches!(c, 'I' | 'J' | '\u{130}' | '\u{12E}' | '\u{CC}' | '\u{CD}' | '\u{128}' | '\u{307}');
    if locale == CaseLocale::Root || !text.chars().any(maybe_special) {
        return text.to_lowercase();
    }
    let chars: Vec<char> = text.chars().collect();
    let specials: Vec<Option<&'static str>> = (0..chars.len()).map(|at| special(locale, &chars, at)).collect();
    // Everything else gets the default mapping. Only final sigma depends on its context (cased letters and
    // case-ignorable characters around it), so the default mapping runs over a copy in which each special character
    // stands as a character with the same properties ('A': cased; U+0301: case-ignorable) that maps to one character.
    let stand_in: String = chars
        .iter()
        .zip(&specials)
        .map(|(&c, s)| match s {
            Some(_) if c == '\u{307}' => '\u{301}',
            Some(_) => 'A',
            None => c,
        })
        .collect();
    let lowered = stand_in.to_lowercase();
    let mut lower = lowered.chars();
    let mut out = String::with_capacity(text.len());
    for (&c, s) in chars.iter().zip(&specials) {
        // How many characters the default mapping wrote for `c`: one for sigma (σ or ς), else its own mapping.
        let written = match s {
            Some(_) => 1,
            None if c == '\u{3A3}' => 1,
            None => c.to_lowercase().count(),
        };
        let mapped: String = lower.by_ref().take(written).collect();
        out.push_str(s.unwrap_or(&mapped));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected values are what V8 (ICU 77) gives for `text.toLocaleLowerCase(locale)`.
    #[test]
    fn turkish_and_azeri_rules() {
        let tr = CaseLocale::from_tag("tr-TR");
        assert_eq!(tr, CaseLocale::Turkic);
        assert_eq!(CaseLocale::from_tag("az_AZ.UTF-8"), CaseLocale::Turkic);
        assert_eq!(lowercase_in("IŞIK Planı", tr), "ışık planı");
        assert_eq!(lowercase_in("İSTANBUL", tr), "istanbul");
        // I followed by a combining dot above is `i`, and the dot goes away (also with another accent in between).
        assert_eq!(lowercase_in("I\u{307}", tr), "i");
        assert_eq!(lowercase_in("I\u{316}\u{307}x", tr), "i\u{316}x");
        // A dot above after anything but I stays; a class-230 accent between I and the dot keeps both apart.
        assert_eq!(lowercase_in("A\u{307}", tr), "a\u{307}");
        assert_eq!(lowercase_in("I\u{300}\u{307}", tr), "\u{131}\u{300}\u{307}");
        // Root rules for comparison.
        assert_eq!(lowercase_in("IŞIK Planı", CaseLocale::Root), "işik planı");
        assert_eq!(lowercase_in("İ", CaseLocale::Root), "i\u{307}");
    }

    #[test]
    fn lithuanian_rules() {
        let lt = CaseLocale::from_tag("lt");
        assert_eq!(lowercase_in("\u{CC}\u{CD}\u{128}", lt), "i\u{307}\u{300}i\u{307}\u{301}i\u{307}\u{303}");
        assert_eq!(lowercase_in("I\u{301}", lt), "i\u{307}\u{301}");
        assert_eq!(lowercase_in("J\u{303}", lt), "j\u{307}\u{303}");
        assert_eq!(lowercase_in("\u{12E}\u{301}", lt), "\u{12F}\u{307}\u{301}");
        // Without an accent above: plain lowercase.
        assert_eq!(lowercase_in("IJĮ", lt), "ijį");
        assert_eq!(lowercase_in("I\u{328}", lt), "i\u{328}");
    }

    #[test]
    fn other_locales_and_final_sigma_use_the_default_rules() {
        assert_eq!(CaseLocale::from_tag("en-US"), CaseLocale::Root);
        assert_eq!(CaseLocale::from_tag(""), CaseLocale::Root);
        assert_eq!(lowercase_in("ΟΔΟΣ", CaseLocale::Root), "οδος");
        // Final sigma next to the Turkish letters: the context counts them as the cased letters they are.
        assert_eq!(lowercase_in("ΟΔΟΣ I", CaseLocale::Turkic), "οδος ı");
        assert_eq!(lowercase_in("ΟΔΟΣI", CaseLocale::Turkic), "οδοσı");
        assert_eq!(lowercase_in("ΑΣ\u{307}", CaseLocale::Turkic), "ας\u{307}");
        // Characters that map to more than one (U+0130 in the root rules, ß stays) keep their place.
        assert_eq!(lowercase_in("İIẞ", CaseLocale::Lithuanian), "i\u{307}iß");
        assert_eq!(lowercase_in("ẞI", CaseLocale::Turkic), "ßı");
    }

    #[test]
    fn the_request_rules_apply_on_this_thread_only_and_are_restored() {
        assert_eq!(lowercase("I"), "i");
        let inner = with_case_locale(Some(CaseLocale::Turkic), || {
            let other = std::thread::spawn(|| lowercase("I")).join().unwrap();
            (lowercase("I"), other)
        });
        assert_eq!(inner, ("\u{131}".to_string(), "i".to_string()));
        assert_eq!(lowercase("I"), "i");
    }
}
