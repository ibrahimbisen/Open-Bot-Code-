//! QA (QA-WT): `tz::is_valid_time_zone` against the engine the app ships. `tests/fixtures/tz-names.json` was recorded
//! with node 20; Electron 45.3.0 (Node 24.22.2, V8 15.6, ICU 78.2, tzdata 2026e) and Node 24.24 differ from it in the
//! ECMA-402 offset time zones only: `new Intl.DateTimeFormat("en", { timeZone: "+01:00" })` works there. The team
//! codecs drop a message time zone the check refuses (`v4_adapter.rs` `message_timezone`) and refuse analytics ranges
//! ("Invalid analytics time zone.", `ipc.rs`). QA bug #2, fixed during the QA run: these are regression tests now.
use codebot_team::tz::is_valid_time_zone;

#[test]
fn offset_time_zones_that_electron_45_accepts() {
    for zone in ["+01", "+0100", "+01:00", "-00:00", "-05:30", "+2359", "-23:59", "\u{2212}01:00"] {
        assert!(is_valid_time_zone(zone), "{zone:?}");
    }
}

#[test]
fn offset_like_names_that_electron_45_refuses() {
    for zone in ["+24:00", "+1:00", "UTC+1", "+01:00:00", "+23:60", "", "Local", "America/New York", "Mars/Olympus"] {
        assert!(!is_valid_time_zone(zone), "{zone:?}");
    }
}

#[test]
fn names_in_any_letter_case_and_system_v_links() {
    for zone in ["america/new_york", "AMERICA/NEW_YORK", "utc", "SystemV/EST5", "systemv/est5", "Etc/GMT+5"] {
        assert!(is_valid_time_zone(zone), "{zone:?}");
    }
}
