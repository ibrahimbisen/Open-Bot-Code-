//! `String.prototype.localeCompare` of the mailbox (no locale, no options): the ICU root collation, as V8 compares
//! with the default locale (the root order for English and the other locales that do not tailor Latin text).
use icu_collator::options::CollatorOptions;
use icu_collator::{Collator, CollatorBorrowed};
use std::cmp::Ordering;
use std::sync::LazyLock;

static ROOT: LazyLock<Option<CollatorBorrowed<'static>>> =
    LazyLock::new(|| Collator::try_new(Default::default(), CollatorOptions::default()).ok());

pub fn locale_compare(left: &str, right: &str) -> Ordering {
    match ROOT.as_ref() {
        Some(collator) => collator.compare(left, right),
        None => left.encode_utf16().cmp(right.encode_utf16()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_order() {
        assert_eq!(locale_compare("a", "B"), Ordering::Less);
        assert_eq!(locale_compare("2026-01-02T00:00:00.000Z", "2026-01-01T23:59:59.999Z"), Ordering::Greater);
        assert_eq!(locale_compare("x", "x"), Ordering::Equal);
    }
}
