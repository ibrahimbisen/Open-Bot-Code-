use icu_collator::options::CollatorOptions;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use icu_locale_core::Locale;
use std::cmp::Ordering;
use std::sync::LazyLock;

static ROOT: LazyLock<Option<CollatorBorrowed<'static>>> = LazyLock::new(|| Collator::try_new(Default::default(), CollatorOptions::default()).ok());

pub fn locale_compare(left: &str, right: &str) -> Ordering {
    match ROOT.as_ref() {
        Some(collator) => collator.compare(left, right),
        None => left.encode_utf16().cmp(right.encode_utf16()),
    }
}

pub struct LocaleCollator {
    collator: Option<CollatorBorrowed<'static>>,
}

impl LocaleCollator {
    pub fn new(locale: Option<&str>) -> Self {
        let collator = locale
            .and_then(|text| text.parse::<Locale>().ok())
            .and_then(|locale| Collator::try_new(CollatorPreferences::from(&locale), CollatorOptions::default()).ok());
        Self { collator }
    }

    pub fn compare(&self, left: &str, right: &str) -> Ordering {
        match &self.collator {
            Some(collator) => collator.compare(left, right),
            None => locale_compare(left, right),
        }
    }
}
