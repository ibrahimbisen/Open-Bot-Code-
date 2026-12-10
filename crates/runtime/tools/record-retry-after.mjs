// Records `tests/fixtures/retry-after.json`: what the real `parseRetryAfterSeconds` of src/main/central-auth-manager.ts
// answers under Node 24 (V8, the engine of the app's main process) for many `Retry-After` texts, at a fixed "now", in a
// few time zones (a date that names no zone is local time in `Date.parse`). Each case also keeps `Date.parse(trimmed)`
// itself. `tests/retry_after.rs` replays it against `feedback_http::parse_retry_after_seconds_in` (QA-RT bug #8).
//
// Run with Node 24 (not bun: JavaScriptCore reads dates differently):
//   PATH=$HOME/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH node crates/runtime/tools/record-retry-after.mjs
import { readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
const crate = resolve(dirname(fileURLToPath(import.meta.url)), "..");

if (!process.version.startsWith("v24.")) throw new Error(`Node 24 is needed, this is ${process.version}`);

// The function itself, taken from the TS source so that the recording follows it.
const source = readFileSync(join(root, "src/main/central-auth-manager.ts"), "utf8");
const start = source.indexOf("function parseRetryAfterSeconds(");
if (start < 0) throw new Error("parseRetryAfterSeconds is not in central-auth-manager.ts");
let depth = 0;
let end = -1;
for (let i = source.indexOf("{", start); i < source.length; i += 1) {
  if (source[i] === "{") depth += 1;
  if (source[i] === "}") depth -= 1;
  if (depth === 0) {
    end = i + 1;
    break;
  }
}
const functionText = source.slice(start, end);
if (!functionText.includes("Date.parse(trimmed)") || !functionText.includes("Date.now()")) {
  throw new Error(`parseRetryAfterSeconds changed:\n${functionText}`);
}

// 2026-12-09T10:00:00.000Z, as in QA's `qa_net_tools.rs`.
const NOW = Date.UTC(2026, 11, 9, 10, 0, 0, 0);
class FixedDate extends Date {
  static now() {
    return NOW;
  }
}
const parseRetryAfterSeconds = new Function(
  "Date",
  `${stripTypeScriptTypes(functionText)}\nreturn parseRetryAfterSeconds;`,
)(FixedDate);

// ---- the texts ----
const texts = [];
const seen = new Set();
const add = (text) => {
  if (!seen.has(text)) {
    seen.add(text);
    texts.push(text);
  }
};

// Seconds, and texts that only look like seconds.
for (const text of [
  "120", "00120", "1", "0", "000", "-1", "+1", "-0", "1.5", "120.0", "1e3", "0x10", "0b1", "1_000", "12 0", "120s",
  "999999999999999999999", "18446744073709551616", "9007199254740993", "", " ", "\t120\n", " 120 ", " 120",
  "﻿120", " 120 ", "　120", "​120", "１２０", "١٢٠",
]) {
  add(text);
}

// The IMF-fixdate base (two minutes after now), changed one part at a time.
const base = { weekday: "Wed,", day: "09", month: "Dec", year: "2026", time: "10:02:00", zone: "GMT" };
const form = (parts) =>
  [parts.weekday, parts.day, parts.month, parts.year, parts.time, parts.zone].filter((part) => part !== "").join(" ");
const variants = {
  weekday: ["Wed,", "wed,", "WED,", "Wed", "Wednesday,", "Thu,", "Xyz,", "W,", ""],
  day: ["09", "9", "009", "10", "08", "31", "32", "0"],
  month: ["Dec", "dec", "DEC", "December", "decem", "Decx", "De", "Nov", "Jan", "12"],
  year: ["2026", "26", "1926", "49", "50", "02026", "+2026", "99999"],
  time: ["10:02:00", "10:02", "10:2:0", "10:02:00.5", "10:02:00.999", "10:02:60", "10:60:00", "24:00:00", "10", "10:02 AM", "10:02 PM", "10:02:00 am", "12:02 PM"],
  zone: [
    "GMT", "gmt", "Gmt", "UTC", "utc", "UT", "Z", "z", "+0000", "-0000", "+00:00", "+0100", "+01:00", "+01", "+1",
    "-0800", "-08:00", "+0530", "+2400", "+9999", "EST", "EDT", "CST", "CDT", "MST", "MDT", "PST", "PDT", "est",
    "CET", "BST", "XYZ", "GMT+0100", "GMT-0800", "GMT+1", "UTC+01:00", "UTC-0800", "(comment)", "GMT (UTC)", "",
  ],
};
for (const [key, values] of Object.entries(variants)) {
  for (const value of values) add(form({ ...base, [key]: value }));
}

// The same instant in other zones (zone, local time), as servers write it.
for (const [zone, time, day] of [
  ["+0100", "11:02:00", "09"], ["+01:00", "11:02:00", "09"], ["-0800", "02:02:00", "09"], ["+0530", "15:32:00", "09"],
  ["EST", "05:02:00", "09"], ["EDT", "06:02:00", "09"], ["CST", "04:02:00", "09"], ["MST", "03:02:00", "09"],
  ["PST", "02:02:00", "09"], ["PDT", "03:02:00", "09"], ["GMT+0100", "11:02:00", "09"], ["GMT-0800", "02:02:00", "09"],
  ["+1400", "00:02:00", "10"], ["-1200", "22:02:00", "08"],
]) {
  add(form({ ...base, day, time, zone }));
}

// Seeded mixes of the parts.
let seed = 20261209;
const random = (n) => {
  seed = (seed * 1103515245 + 12345) & 0x7fffffff;
  return seed % n;
};
for (let i = 0; i < 700; i += 1) {
  const parts = {};
  for (const [key, values] of Object.entries(variants)) {
    parts[key] = random(3) === 0 ? values[random(values.length)] : base[key];
  }
  add(form(parts));
}

// Other spellings of HTTP and JS dates.
for (const text of [
  // RFC 850 (obsolete, RFC 9110 asks recipients to read it) and asctime.
  "Wednesday, 09-Dec-26 10:02:00 GMT", "Wednesday, 09-Dec-2026 10:02:00 GMT", "wednesday, 09-dec-26 10:02:00 gmt",
  "Wednesday, 9-Dec-26 10:02:00 GMT", "Wednesday, 09-Dec-26 10:02:00 UTC", "Wednesday, 09-Dec-26 11:02:00 +0100",
  "Wednesday, 09-Dec-26 10:02:00", "Wed, 09-Dec-26 10:02:00 GMT", "09-Dec-26 10:02:00 GMT",
  "Wed Dec  9 10:02:00 2026", "Wed Dec 9 10:02:00 2026", "Wed Dec  9 10:02:00 2026 GMT", "Wed Dec 09 10:02:00 2026",
  // `Date.prototype.toString` and `toUTCString`.
  "Wed Dec 09 2026 11:02:00 GMT+0100 (Central European Standard Time)", "Wed Dec 09 2026 02:02:00 GMT-0800 (PST)",
  "Wed Dec 09 2026 10:02:00 GMT+0000 (Coordinated Universal Time)", "Wed, 09 Dec 2026 10:02:00 GMT",
  // ISO 8601 and near misses.
  "2026-12-09T10:02:00.000Z", "2026-12-09T10:02:00Z", "2026-12-09T10:02Z", "2026-12-09T10:02:00.5Z",
  "2026-12-09T10:02:00.123456Z", "2026-12-09T10:02:00,5Z", "2026-12-09t10:02:00z", "2026-12-09 10:02:00Z",
  "2026-12-09T10:02:00+00:00", "2026-12-09T11:02:00+01:00", "2026-12-09T11:02:00+0100", "2026-12-09T11:02:00+01",
  "2026-12-09T02:02:00-08:00", "2026-12-09T10:02:00-00:00", "2026-12-09T10:02:00", "2026-12-09T10:02",
  "2026-12-09 10:02:00", "2026-12-09T10:02:00 GMT", "2026-12-09T10:02:00 UTC", "2026-12-09 10:02 GMT",
  "2026-12-09", "2026-12-10", "2026-12", "2026", "+002026-12-09T10:02:00Z", "-002026-12-09T10:02:00Z",
  "+275760-09-13T00:00:00.000Z", "+275760-09-13T00:00:00.001Z", "2026-12-09T24:00:00Z", "2026-12-09T24:00:01Z",
  "2026-12-09T10:02:60Z", "2026-02-30T10:00:00Z", "2026-13-01T00:00:00Z", "2026-12-09T10:02:00ZZ",
  "2026-12-9T10:02:00Z", "20261209T100200Z", "2026/12/09 10:02:00 GMT", "2026/12/09 10:02:00",
  // Other legacy forms.
  "12/09/2026 10:02:00 GMT", "12/09/2026 10:02:00", "12/10/2026", "12/09/2026", "12-09-2026 10:02:00 GMT",
  "Dec 9, 2026 10:02:00 GMT", "Dec 9 2026 10:02 AM GMT", "Dec 9, 2026 10:02 PM GMT", "9 Dec 2026 10:02:00 GMT",
  "December 9, 2026 10:02:00 UTC", "2026 Dec 9 10:02:00 GMT", "Dec 2026 10:02:00 GMT", "Wed, 09 Dec 2026",
  "Wed, 10 Dec 2026", "10 Dec 2026", "Thu Dec 10 2026", "Wed, 09 Dec 2026 10:02:00 GMT garbage",
  "garbage Wed, 09 Dec 2026 10:02:00 GMT", "Wed, 09 Dec 2026 10:02:00 GMT (Coordinated Universal Time)",
  "Wed, 09 Dec 2026 10:02:00 GMT)", "Wed, 09 Dec 2026 10:02:00 (GMT", "Wed,09 Dec 2026 10:02:00 GMT",
  "Wed, 09 Dec 2026 10:02:00 GMT+01:00", "Wed, 09 Dec 2026 10:02:00 +01:00:00", "Wed, 09 Dec 2026 10:02:00 Z+0100",
  "Wed, 09 Dec 2026 10:02:00 GMT GMT", "Wed, 09 Dec 2026 10:02:00 -", "Wed, 09 Dec 2026 10:02:00 +",
  "Wed, 09 Dec 2026 10.02.00 GMT", "Wed, 09 Dec 2026 T10:02:00 GMT", "10:02:00", "10:02:00 GMT", "Dec", "soon",
  "later", "tomorrow", "now", "Infinity", "NaN", "null", "undefined", "true",
  // Around now: past, now, a few milliseconds and seconds later, far later.
  "Wed, 09 Dec 2026 09:59:59 GMT", "Wed, 09 Dec 2026 10:00:00 GMT", "Wed, 09 Dec 2026 10:00:01 GMT",
  "2026-12-09T10:00:00.000Z", "2026-12-09T10:00:00.001Z", "2026-12-09T10:00:00.999Z", "2026-12-09T10:00:01.000Z",
  "2026-12-09T10:00:01.001Z", "2026-12-09T09:59:59.999Z", "Fri, 31 Dec 9999 23:59:59 GMT", "Thu, 01 Jan 1970 00:00:00 GMT",
  "Sat, 13 Sep 275760 00:00:00 GMT", "Sat, 13 Sep 275760 00:00:01 GMT", "Wed, 09 Dec 0026 10:02:00 GMT",
]) {
  add(text);
}

// ---- the recording ----
// Zones: none of them changed its rules near 2026 (Node bundles its own copy of the tz data, the Rust side reads the
// system's), with a half-hour offset and one east of UTC.
const zones = ["UTC", "America/Los_Angeles", "Asia/Kolkata", "Europe/Berlin"];
const cases = [];
for (const zone of zones) {
  process.env.TZ = zone;
  if (new Date(Date.UTC(2026, 11, 9)).getTimezoneOffset() !== { UTC: 0, "America/Los_Angeles": 480, "Asia/Kolkata": -330, "Europe/Berlin": -60 }[zone]) {
    throw new Error(`TZ=${zone} did not take effect`);
  }
  for (const text of texts) {
    const parsed = Date.parse(text.trim());
    const answer = parseRetryAfterSeconds(text);
    cases.push([text, zone, Number.isNaN(parsed) ? null : parsed, answer === undefined ? null : answer]);
  }
}
const out = { node: process.version, now: NOW, function: functionText, zones, cases };
writeFileSync(join(crate, "tests/fixtures/retry-after.json"), `${JSON.stringify(out)}\n`);
const answered = cases.filter((c) => c[3] !== null).length;
console.log(`${texts.length} texts x ${zones.length} zones = ${cases.length} cases, ${answered} with a wait`);
