//! `first.localeCompare(second, undefined, { sensitivity: "base", numeric: true })`, the order of the folder browser:
//! ICU collation at the primary strength (base letters only: case and accents are equal) with numeric ordering
//! (`a2` before `a10`). `undefined` is the default locale of the process (Electron: the system's language); the root
//! collation when the host names none. Compiled ICU4X data; the same algorithm as the ICU of V8.
use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use icu_locale_core::Locale;
use std::cmp::Ordering;

pub struct FolderOrder {
    collator: Option<CollatorBorrowed<'static>>,
}

impl FolderOrder {
    /// `locale`: a BCP 47 tag (`en-US`, `sv`); `None` or an unknown tag: the root collation.
    pub fn new(locale: Option<&str>) -> Self {
        let mut preferences = locale
            .and_then(|tag| tag.parse::<Locale>().ok())
            .map(|locale| CollatorPreferences::from(&locale))
            .unwrap_or_default();
        preferences.numeric_ordering = Some(CollationNumericOrdering::True);
        let mut options = CollatorOptions::default();
        options.strength = Some(Strength::Primary);
        Self { collator: Collator::try_new(preferences, options).ok() }
    }

    pub fn compare(&self, first: &str, second: &str) -> Ordering {
        match &self.collator {
            Some(collator) => collator.compare(first, second),
            None => first.encode_utf16().cmp(second.encode_utf16()),
        }
    }

    /// `names.sort(compare)`: stable, as `Array.prototype.sort`.
    pub fn sort(&self, names: &mut [String]) {
        names.sort_by(|first, second| self.compare(first, second));
    }
}

impl Default for FolderOrder {
    fn default() -> Self {
        Self::new(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_letters_and_numbers() {
        let order = FolderOrder::default();
        assert_eq!(order.compare("a", "A"), Ordering::Equal);
        assert_eq!(order.compare("é", "e"), Ordering::Equal);
        assert_eq!(order.compare("file2", "file10"), Ordering::Less);
        assert_eq!(order.compare("b", "a"), Ordering::Greater);
        let mut names: Vec<String> = ["b", "B", "a10", "a2", "A2"].iter().map(|name| (*name).to_owned()).collect();
        order.sort(&mut names);
        assert_eq!(names, ["a2", "A2", "a10", "b", "B"]);
    }
}
