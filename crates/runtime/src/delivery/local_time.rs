//! `routineLocalTime(scheduledFor, timeZone)` of `delivery-content.ts`: the line that tells a routine run its local
//! time, written like `Intl.DateTimeFormat("en-US", { weekday: "long", year: "numeric", month, day, hour, minute:
//! "2-digit", hourCycle: "h23", timeZoneName: "longOffset" })` does in V8.
//!
//! The code is `codebot_workflows::local_time`, the one port of this TS function (the workflow schedule output calls
//! it too), on the shared V8 readers of that crate:
//! - dates: `new Date(text)` is `jsdate::parse_local`, the whole V8 `Date.parse` (the ISO forms with any number of
//!   fraction digits, then the legacy forms such as `Wed, 09 Dec 2026 10:00:00 GMT` or a `+0100` offset; a date-time that
//!   names no zone is local time of this computer; JS day rollover, `2026-02-30` is March 2), up to ±8.64e15 ms;
//! - zones: `zone::Zone`, the names V8's ICU accepts in any letter case (not the tz file names `posixrules`, `Factory`
//!   or `localtime`), the ECMA-402 offset zones `±HH`, `±HHMM` and `±HH:MM` with `+`, `-` or U+2212 MINUS SIGN, and the
//!   rules of the system time zone database through jiff (a bundled copy on Windows), moved by 400-year cycles past
//!   jiff's years ±9999 so that every `Date` gets an offset;
//! - years before 1 are printed as era years, as Intl does (year 0 is `1`, year -1 is `2`).
//!
//! Replayed here by `tests/turn_context.rs` (`localTimes` of `tests/fixtures/turn-context.json`), `tests/qa_local_time.rs`
//! (QA's Node 24 recording) and `tests/date_parse.rs` (`tests/fixtures/date-parse.json`, `tools/record-date-parse.mjs`).
pub use codebot_workflows::local_time::{parse_date, routine_local_time};
