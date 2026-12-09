//! Whether `new Intl.DateTimeFormat("en", { timeZone: name })` accepts a time zone name (V8 / ICU of the app's Electron).
//!
//! The names come from `codebot_workflows::zone` (one list for the routine schedules and the team codecs, recorded from
//! the engine): IANA names and links in any letter case, ICU's legacy ids (`US/Pacific-New`, `ACT`, the `SystemV/`
//! zones) and the ECMA-402 offset zones (`+01:00`, `+0100`, `+01`, also with U+2212), which V8 accepts since 12.x.

/// V8 accepts every IANA name and link, in any letter case, and the offset zones.
pub fn is_valid_time_zone(name: &str) -> bool {
    codebot_workflows::zone::is_valid(name)
}
