// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: test doubles and parsed fixtures: the stubs hold only the members the test reads.
// QA-RT: the V8 truth for `routineLocalTime` (src/backend/agent/delivery-content.ts), which the Rust port
// crates/runtime/src/delivery/local_time.rs must match. RT-A2's fixture was recorded under bun (JavaScriptCore); the app
// runs it in Electron (V8), so this file records the same function under Node 24 / V8.
// Cases: every UTC-offset change between 2024 and 2031 (and 2037 to 2039, past the explicit tz tables) of zones with
// unusual rules, each probed 1 minute, 1 ms and 0 ms around the change; plus date and zone spellings the app can meet.
// `QA_RECORD=1 vitest run src/main/rust-bridge/qa-runtime-local-time.test.ts` rewrites
// crates/runtime/tests/fixtures/qa-local-time.json; a plain run checks that the fixture is still what V8 answers.
// The Rust side is crates/runtime/tests/qa_local_time.rs.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { routineLocalTime } from "../../backend/agent/delivery-content";

const FIXTURE = join(__dirname, "..", "..", "..", "crates", "runtime", "tests", "fixtures", "qa-local-time.json");

const DST_ZONES = [
  "America/New_York",
  "America/Los_Angeles",
  "America/St_Johns",
  "America/Havana",
  "America/Santiago",
  "America/Asuncion",
  "America/Nuuk",
  "America/Scoresbysund",
  "America/Mexico_City",
  "America/Ciudad_Juarez",
  "Europe/Berlin",
  "Europe/London",
  "Europe/Dublin",
  "Europe/Chisinau",
  "Europe/Kyiv",
  "Africa/Casablanca",
  "Africa/Cairo",
  "Asia/Gaza",
  "Asia/Beirut",
  "Asia/Tehran",
  "Asia/Almaty",
  "Australia/Sydney",
  "Australia/Lord_Howe",
  "Pacific/Chatham",
  "Pacific/Auckland",
  "Antarctica/Troll",
];

function offsetAt(ms: number, zone: string): string {
  const parts = new Intl.DateTimeFormat("en-US", { timeZone: zone, timeZoneName: "longOffset" }).formatToParts(
    new Date(ms),
  );
  return parts.find((part) => part.type === "timeZoneName")?.value ?? "";
}

/** Every instant (ms) in [from, to) at which the zone's offset changes, found by a 6-hour scan and a bisection. */
function transitions(zone: string, from: number, to: number): number[] {
  const step = 6 * 3_600_000;
  const found: number[] = [];
  let before = offsetAt(from, zone);
  for (let at = from + step; at < to; at += step) {
    const now = offsetAt(at, zone);
    if (now !== before) {
      let lo = at - step;
      let hi = at;
      while (hi - lo > 1) {
        const mid = Math.floor((lo + hi) / 2);
        if (offsetAt(mid, zone) === before) lo = mid;
        else hi = mid;
      }
      found.push(hi);
      before = now;
    }
  }
  return found;
}

interface Case {
  scheduledFor: string;
  timeZone: string | null;
  lines: string[];
}

function buildCases(): Case[] {
  const cases: Case[] = [];
  const push = (scheduledFor: string, timeZone: string | null) =>
    cases.push({ scheduledFor, timeZone, lines: routineLocalTime(scheduledFor, timeZone ?? undefined) });
  const ranges: Array<[number, number]> = [
    [Date.UTC(2024, 0, 1), Date.UTC(2031, 0, 1)],
    [Date.UTC(2037, 0, 1), Date.UTC(2040, 0, 1)],
  ];
  for (const zone of DST_ZONES)
    for (const [from, to] of ranges)
      for (const at of transitions(zone, from, to))
        for (const delta of [-60_000, -1, 0, 1, 60_000, 3_600_000]) push(new Date(at + delta).toISOString(), zone);

  // Date spellings: ISO forms the app writes or may read back, and edge values of the JS Date range.
  const dates = [
    "2026-12-09T10:00:00.000Z",
    "2026-12-09T10:00:00Z",
    "2026-12-09T10:00Z",
    "2026-12-09T10:00:00.123456Z",
    "2026-12-09T10:00:00.5Z",
    "2026-12-09T10:00:00+05:30",
    "2026-12-09T10:00:00-00:00",
    "2026-12-09T10:00:00+0100",
    "2026-12-09T24:00:00Z",
    "2026-12-09T10:00:60Z",
    "2026-02-29T12:00:00Z",
    "2026-02-30",
    "2026-02-31T10:00:00Z",
    "2026-12-09",
    "2026-12",
    "2026",
    "+002026-12-09T10:00:00Z",
    "-000001-01-01T00:00:00Z",
    "0000-01-01T00:00:00Z",
    "+275760-09-13T00:00:00Z",
    "+275760-09-13T00:00:00.001Z",
    "2026-12-09t10:00:00z",
    "2026-12-09 10:00:00Z",
    "Wed, 09 Dec 2026 10:00:00 GMT",
    "2026-12-09T10:00:00.Z",
    " 2026-12-09T10:00:00Z",
    "",
    "not a date",
  ];
  for (const date of dates) for (const zone of ["UTC", "Asia/Kolkata", "America/Los_Angeles"]) push(date, zone);

  // Zone spellings: links, legacy names, letter case, offset forms, names Intl rejects.
  const zones = [
    null,
    "",
    "UTC",
    "utc",
    "Etc/UTC",
    "GMT",
    "GMT0",
    "Etc/GMT+5",
    "Etc/GMT-14",
    "Etc/GMT+13",
    "EST5EDT",
    "CET",
    "US/Pacific",
    "us/pacific",
    "AMERICA/NEW_YORK",
    "Asia/Calcutta",
    "Europe/Kiev",
    "Asia/Riyadh",
    "+05:30",
    "+0530",
    "+05",
    "-00:00",
    "+14:00",
    "+24:00",
    "+5:30",
    "−05:00",
    "+05:30:00",
    "Z",
    "Etc/Unknown",
    "posixrules",
    "localtime",
    "Factory",
    "right/UTC",
    "posix/Europe/Berlin",
    "Europe/../UTC",
    "Etc/UTC ",
    " Etc/UTC",
    "Mars/Olympus",
  ];
  for (const zone of zones) push("2026-07-01T12:34:56.789Z", zone);
  return cases;
}

/**
 * `Date.parse` of timestamp spellings, for the Rust ports of it (`parse_date`, `turn_lifecycle::util::parse_iso`,
 * `parse_any_iso`, `routine_timer::parse_iso`). `iso`: an ISO form with an explicit offset (or a date-only form, which
 * is UTC), so the answer does not depend on the machine's time zone.
 */
function buildDateParses(): Array<{ text: string; iso: boolean; ms: number | null }> {
  const texts: Array<[string, boolean]> = [
    ["2026-12-09T10:00:00.000Z", true],
    ["2026-12-09T10:00:00Z", true],
    ["2026-12-09T10:00Z", true],
    ["2026-12-09T10:00:00.1Z", true],
    ["2026-12-09T10:00:00.12Z", true],
    ["2026-12-09T10:00:00.1234Z", true],
    ["2026-12-09T10:00:00.123456Z", true],
    ["2026-12-09T10:00:00.999999999Z", true],
    ["2026-12-09T10:00:00.123+02:00", true],
    ["2026-12-09T10:00:00.123456-05:30", true],
    ["2026-12-09T24:00:00Z", true],
    ["2026-12-09T24:00:00.001Z", true],
    ["2026-12-09T23:59:60Z", true],
    ["2026-13-01T00:00:00Z", true],
    ["2026-02-30T00:00:00Z", true],
    ["2026-12-09T10:00:00+24:00", true],
    ["2026-12-09T10:00:00z", true],
    ["2026-12-09t10:00:00Z", true],
    ["2026-12-09 10:00:00Z", true],
    ["+2026-12-09T10:00:00Z", true],
    ["2026-12-9T10:00:00Z", true],
    ["2026-12-09", true],
    ["2026-12", true],
    ["2026", true],
    ["Wed, 09 Dec 2026 10:00:00 GMT", false],
    ["Wed, 9 Dec 2026 10:00:00 GMT", false],
    ["Wed, 09 Dec 2026 10:00:00 UTC", false],
    ["Wed, 09 Dec 2026 10:00:00 +0000", false],
    ["Wednesday, 09-Dec-26 10:00:00 GMT", false],
    ["wed, 09 dec 2026 10:00:00 gmt", false],
    ["2026-12-09T10:00:00+0100", false],
  ];
  return texts.map(([text, iso]) => {
    const ms = Date.parse(text);
    return { text, iso, ms: Number.isNaN(ms) ? null : ms };
  });
}

describe("QA-RT routineLocalTime under V8", () => {
  it("matches the recorded fixture (QA_RECORD=1 rewrites it)", () => {
    const cases = buildCases();
    const dateParses = buildDateParses();
    expect(cases.length).toBeGreaterThan(1000);
    if (process.env.QA_RECORD === "1" || !existsSync(FIXTURE)) {
      writeFileSync(
        FIXTURE,
        `${JSON.stringify({ engine: `node ${process.versions.node} tz ${process.versions.tz}`, cases, dateParses })}\n`,
      );
      return;
    }
    const recorded = JSON.parse(readFileSync(FIXTURE, "utf8")) as { cases: Case[]; dateParses: unknown };
    expect(cases).toEqual(recorded.cases);
    expect(dateParses).toEqual(recorded.dateParses);
    // About 12 s of Intl formatting on an idle computer: the default 20 s limit is too short when the computer is busy.
  }, 180_000);
});
