// Records `tests/fixtures/date-parse.json`: what V8 (Node 24, the engine of the app's main process) answers for the
// time readers the turn loop and the routine prompt port (QA-RT bugs #3, #4, #9, #10):
// - `dateParses`: `Date.parse(text)` for timestamp spellings, in three time zones (a date-time that names no zone is
//   local time). `turn_lifecycle::util::{parse_iso, parse_any_iso, date_parse}` read `createdAt`, `startedAt` and Google
//   `quotaResetTimeStamp` values with it.
// - `isoStrings`: `new Date(ms).toISOString()` (`turn_lifecycle::util::iso`).
// - `localTimes`: the real `routineLocalTime` of src/backend/agent/delivery-content.ts (taken from the source, so the
//   recording follows it) for date and zone spellings, under TZ=UTC; only dates that name a zone (or a date alone).
// `tests/date_parse.rs` replays it.
//
// Run with Node 24 (not bun: JavaScriptCore reads dates differently):
//   PATH=$HOME/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH node crates/runtime/tools/record-date-parse.mjs
import { readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
const crate = resolve(dirname(fileURLToPath(import.meta.url)), "..");

if (!process.version.startsWith("v24.")) throw new Error(`Node 24 is needed, this is ${process.version}`);

// `routineLocalTime`, from the TS source.
const source = readFileSync(join(root, "src/backend/agent/delivery-content.ts"), "utf8");
const start = source.indexOf("export function routineLocalTime(");
if (start < 0) throw new Error("routineLocalTime is not in delivery-content.ts");
let depth = 0;
let end = -1;
for (let i = source.indexOf("{", source.indexOf(")", start)); i < source.length; i += 1) {
  if (source[i] === "{") depth += 1;
  if (source[i] === "}") depth -= 1;
  if (depth === 0) {
    end = i + 1;
    break;
  }
}
const functionText = source.slice(start, end).replace(/^export /, "");
if (!functionText.includes("new Intl.DateTimeFormat(") || !functionText.includes("new Date(scheduledFor)")) {
  throw new Error(`routineLocalTime changed:\n${functionText}`);
}
const routineLocalTime = new Function(`${stripTypeScriptTypes(functionText)}\nreturn routineLocalTime;`)();

const unique = (list) => [...new Set(list)];

// ---- Date.parse ----
const base = "2026-12-09T10:00:00";
const texts = [];
// Fraction digits: none, 1 to 12, a cut-off dot, a comma, a fraction before the seconds.
for (let digits = 1; digits <= 12; digits += 1) {
  texts.push(`${base}.${"123456789012".slice(0, digits)}Z`, `${base}.${"9".repeat(digits)}Z`, `${base}.${"0".repeat(digits)}1Z`);
}
texts.push(`${base}.Z`, `${base},5Z`, `${base}.5`, `${base}.123456`, "2026-12-09T10:00.5Z", `${base}.123456+05:30`);
// Hours, minutes and seconds at and past their limits.
for (const time of ["00:00:00", "23:59:59.999", "24:00:00", "24:00:00.000", "24:00:00.001", "24:00:01", "24:01", "23:59:60", "23:60:00", "25:00:00", "1:00:00", "10:0:00", "10:00:0", "10:00", "10"]) {
  texts.push(`2026-12-09T${time}Z`);
}
// Dates: day and month limits, leap years, rollover, short forms.
for (const date of [
  "2026-02-28", "2026-02-29", "2026-02-30", "2026-02-31", "2026-02-32", "2024-02-29", "2100-02-29", "2000-02-29",
  "2026-04-31", "2026-12-31", "2026-12-32", "2026-00-10", "2026-13-01", "2026-12-00", "2026-1-01", "2026-12-9",
]) {
  texts.push(`${date}T10:00:00Z`, date);
}
texts.push("2026-12", "2026", "202612", "2026-12-09T", "2026-12-09Tx", "2026-12-09Z");
// Offsets.
for (const offset of [
  "Z", "z", "+00:00", "-00:00", "+05:30", "-05:30", "+0530", "+05", "+5:30", "+23:59", "-23:59", "+24:00", "-24:00",
  "+23:60", "+05:30:00", "+05:3", "−05:00", " +05:30", " Z", "ZZ", "Z ", "+05:30Z", "UTC", " UTC", " GMT", " EST",
]) {
  texts.push(`${base}${offset}`);
}
// Separators and case.
texts.push("2026-12-09t10:00:00Z", "2026-12-09 10:00:00Z", "2026-12-09  10:00:00Z", "2026-12-09_10:00:00Z", "2026-12-09T10:00:00z");
// Expanded and edge years.
for (const year of ["+002026", "-002026", "+000000", "-000000", "-000001", "+010000", "+275760", "-271821", "+275761", "+2026", "02026", "0000", "0001", "9999"]) {
  texts.push(`${year}-12-09T10:00:00Z`);
}
texts.push(
  "+275760-09-13T00:00:00.000Z", "+275760-09-13T00:00:00.001Z", "+275760-09-12T23:59:59.999Z",
  "-271821-04-20T00:00:00.000Z", "-271821-04-19T23:59:59.999Z", "-271821-04-20", "+275760-09-13",
);
// What a provider, SQLite or a Rust clock may write, and what a regex capture of a Google error may hold.
texts.push(
  "2026-12-09T10:00:00.123456789Z", "2026-12-09T10:00:00.123456+00:00", "2026-12-09 10:00:00.123", "2026-12-09 10:00:00",
  "2026-12-09T10:00:00.000000Z", "2025-08-12T00:00:00Z", "2025-08-12T00:00:00Z\"", "2025-08-12T00:00:00Z,",
  "2025-08-12T00:00:00.123456Z\",", "2025-08-12T00:00:00Z}", "2025-08-12T00:00:00.000Z)", "2025-08-12T00:00:00Z.",
  "2025-08-12T07:00:00-07:00", "2025-08-12T00:00:00+00:00\\n",
);
// White space, unicode and junk.
texts.push(
  " 2026-12-09T10:00:00Z", "2026-12-09T10:00:00Z ", "\t2026-12-09T10:00:00Z\n", " 2026-12-09T10:00:00Z",
  "﻿2026-12-09T10:00:00Z", "２０２６-12-09T10:00:00Z", "2026-12-09T10:00:00Z\u0000",
  "2026-12-09T10:00:00Z🎉", "🎉2026-12-09T10:00:00Z", "2026‐12‐09T10:00:00Z", "", " ", "Z", "T", "-", "+",
  "nope", "Infinity", "NaN", "0", "1796810400000", "null",
);
// A NUL ends the text for V8 (its input reader uses 0 as the end mark).
texts.push(
  "\u0000", "\u0000Dec 9 2026", "2026-12-09T10:00:00Z\u0000\u0000", "2026-12-09\u0000xyz", "2026\u0000-12-09",
  "2026-12-09T10:00:00\u0000Z", "2026-12-09T10:00:00.5\u0000Z", "2026-12-09T10:00:00+01:00\u0000",
  "Dec 9 2026\u0000 garbage ((", "Dec 9 2026 10:00\u0000+0500", "Tue, 09 Dec 2026 10:00:00 GMT\u0000x",
);
// Legacy forms V8 reads.
texts.push(
  "Wed, 09 Dec 2026 10:00:00 GMT", "Wed, 9 Dec 2026 10:00:00 GMT", "wed, 09 dec 2026 10:00:00 gmt", "Wed, 09 Dec 2026 10:00:00 UTC",
  "Wed, 09 Dec 2026 10:00:00 +0000", "Wed, 09 Dec 2026 11:00:00 +0100", "Wednesday, 09-Dec-26 10:00:00 GMT",
  "Wed Dec  9 10:00:00 2026", "Wed Dec 09 2026 11:00:00 GMT+0100 (Central European Standard Time)",
  "Dec 9, 2026 10:00:00 GMT", "Dec 9 2026 10:00 AM GMT", "Dec 9 2026 10:00 PM GMT", "12/09/2026 10:00:00 GMT",
  "12/09/2026", "2026/12/09 10:00:00 GMT", "2026/12/09", "9 Dec 2026", "Wed, 09 Dec 2026", "2026-12-09T10:00:00+0100",
  "2026-12-09T10:00:00 GMT", "2026-12-09 10:00 GMT", "2026-12-09T10:00:00.5 GMT", "Wed, 09 Dec 2026 10:00:00 EST",
  "Wed, 09 Dec 2026 10:00:00 PDT", "Wed, 09 Dec 0000 10:00:00 GMT", "Sat, 13 Sep 275760 00:00:00 GMT",
  "Sat, 13 Sep 275760 00:00:01 GMT",
);
// Seeded variants of the ISO form, one part changed at a time.
let seed = 20261209;
const random = (n) => {
  seed = (seed * 1103515245 + 12345) & 0x7fffffff;
  return seed % n;
};
const parts = {
  year: ["2026", "1970", "1969", "0000", "+002026", "-000001", "+275760", "20266", "26"],
  month: ["12", "01", "02", "00", "13", "1", "123"],
  day: ["09", "01", "28", "29", "30", "31", "32", "00", "9"],
  sep: ["T", "t", " ", ""],
  time: ["10:00", "10:00:00", "10:00:00.1", "10:00:00.123", "10:00:00.1234567", "24:00:00", "23:59:60", "00:00:00.000"],
  zone: ["Z", "z", "", "+01:00", "-05:30", "+0100", "+24:00", " GMT", "+01"],
};
for (let i = 0; i < 400; i += 1) {
  const pick = (key, fallback) => (random(3) === 0 ? parts[key][random(parts[key].length)] : fallback);
  const sep = pick("sep", "T");
  const date = `${pick("year", "2026")}-${pick("month", "12")}-${pick("day", "09")}`;
  texts.push(sep === "" ? date : `${date}${sep}${pick("time", "10:00:00")}${pick("zone", "Z")}`);
}

const zones = ["UTC", "Asia/Kolkata", "America/New_York"];
const expectedOffset = { UTC: 0, "Asia/Kolkata": -330, "America/New_York": 300 };
const dateParses = [];
for (const text of unique(texts)) {
  const ms = [];
  for (const zone of zones) {
    process.env.TZ = zone;
    if (new Date(Date.UTC(2026, 11, 9)).getTimezoneOffset() !== expectedOffset[zone]) throw new Error(`TZ=${zone} did not take effect`);
    const parsed = Date.parse(text);
    ms.push(Number.isNaN(parsed) ? null : parsed);
  }
  dateParses.push({ text, ms });
}

// ---- toISOString ----
process.env.TZ = "UTC";
const isoStrings = [
  0, 1, -1, 999, 1_796_810_400_123, -62_167_219_200_000, -62_167_219_200_001, -62_135_596_800_000, 253_402_300_799_999,
  253_402_300_800_000, 8.64e15, -8.64e15, 8.64e15 - 1, -8.64e15 + 1, 951_782_400_000, 4_107_542_400_000, -2_208_988_800_000,
].map((ms) => ({ ms, iso: new Date(ms).toISOString() }));

// ---- routineLocalTime ----
const scheduled = [
  "2026-12-09T10:00:00.000Z", "2026-12-09T10:00:00.123456Z", "2026-12-09T23:30:00Z", "2026-12-09T10:00:00+05:30",
  "2026-12-09T10:00:00+0100", "2026-12-09T24:00:00Z", "2026-12-09T23:59:60Z", "2026-13-01T00:00:00Z", "2026-02-30",
  "2026-12-09", "2026-12", "2026", "Wed, 09 Dec 2026 10:00:00 GMT", "Wednesday, 09-Dec-26 10:00:00 GMT",
  "Wed, 09 Dec 2026 10:00:00 +0100", "Wed, 09 Dec 2026 10:00:00 EST", "2026-12-09T10:00:00 GMT",
  "0000-01-01T00:00:00Z", "0001-01-01T00:00:00Z", "-000001-01-01T00:00:00Z", "-000100-06-01T12:00:00Z",
  "-001000-03-01T00:00:00Z", "-271821-04-20T00:00:00Z", "-271821-04-20T12:00:00Z", "+010000-01-01T00:00:00Z",
  "9999-12-31T23:59:59.999Z", "+012345-06-15T08:00:00Z", "+100000-07-01T12:00:00Z", "+275760-09-13T00:00:00Z",
  "+275760-09-12T23:59:00Z", "+275760-09-13T00:00:00.001Z", "1970-01-01T00:00:00Z", "1883-11-18T17:00:00Z",
  "1900-01-01T00:00:00Z", "2038-01-19T03:14:08Z", "2100-07-01T12:00:00Z", "2400-07-01T12:00:00Z", "", "nope",
  // ICU's SystemV history: standard time before 1902-04-27, and the 1974 and 1975 dates.
  "1901-07-01T12:00:00Z", "1902-04-27T06:59:59Z", "1902-04-27T07:00:00Z", "1974-03-01T12:00:00Z", "1975-03-10T12:00:00Z",
];
const localZones = [
  "UTC", "utc", "Etc/UTC", "GMT", "Etc/GMT+5", "Etc/GMT-14", "America/New_York", "america/new_york", "AMERICA/NEW_YORK",
  "Asia/Kolkata", "Asia/Calcutta", "Asia/Kathmandu", "Australia/Lord_Howe", "Pacific/Chatham", "Pacific/Kiritimati",
  "Europe/Kyiv", "Europe/Kiev", "US/Pacific", "US/Pacific-New", "EST5EDT", "SystemV/EST5EDT", "systemv/pst8pdt", "SystemV/HST10", "ACT",
  "+05:30", "-05:30", "+0530", "+05", "−05:00", "−0500", "−05", "−00:00", "-00:00", "+00", "+23:59",
  "+24:00", "+05:3", "+5", "−", "Z", "z", "posixrules", "Factory", "localtime", "Etc/Unknown", "Local", "America/New_York ",
  " UTC", "Mars/Base", "",
];
const localTimes = [];
for (const at of scheduled) {
  // Only dates that name their zone (or a date alone): the Rust test runs in the zone of the computer.
  process.env.TZ = "Asia/Kolkata";
  const kolkata = Date.parse(at);
  process.env.TZ = "UTC";
  const utc = Date.parse(at);
  if (!(Number.isNaN(kolkata) && Number.isNaN(utc)) && kolkata !== utc) throw new Error(`${at} depends on the local zone`);
  for (const zone of localZones) localTimes.push({ scheduledFor: at, timeZone: zone, lines: routineLocalTime(at, zone) });
}
for (const at of ["2026-12-09T10:00:00Z", "-000001-01-01T00:00:00Z"]) localTimes.push({ scheduledFor: at, timeZone: null, lines: routineLocalTime(at, undefined) });

const out = { node: process.version, tz: process.versions.tz, function: functionText, zones, dateParses, isoStrings, localTimes };
writeFileSync(join(crate, "tests/fixtures/date-parse.json"), `${JSON.stringify(out, null, 0)}\n`);
console.log(`${dateParses.length} texts x ${zones.length} zones, ${isoStrings.length} ISO strings, ${localTimes.length} local times`);
