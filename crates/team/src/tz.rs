//! Whether `new Intl.DateTimeFormat("en", { timeZone: name })` accepts a time zone name (V8 / ICU).

/// V8 accepts every IANA name and link, in any letter case.
pub fn is_valid_time_zone(name: &str) -> bool {
    chrono_tz::Tz::from_str_insensitive(name).is_ok() || system_v(name)
}

/// ICU still knows the 13 `SystemV/` zones that tzdata dropped.
fn system_v(name: &str) -> bool {
    const KNOWN: &[&str] = &[
        "ast4", "ast4adt", "cst6", "cst6cdt", "est5", "est5edt", "hst10", "mst7", "mst7mdt", "pst8", "pst8pdt", "yst9", "yst9ydt",
    ];
    name.to_ascii_lowercase().strip_prefix("systemv/").is_some_and(|rest| KNOWN.contains(&rest))
}
