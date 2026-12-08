// Records `!Number.isNaN(Date.parse(text))` for many generated texts into tests/fixtures/js-date.json
// (checked by src/jsdate.rs through tests/jsdate.rs). Run: bun crates/team/tests/ts/record-date.ts
import { writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dir, "../../../..");
const parts = ["2020", "2020-01", "2020-01-31", "2020-02-30", "2020-13-01", "2020-00-10", "+002020-01-01", "-000001-01-01", "+275760-09-13", "+275760-09-14", "-271821-04-20", "-271821-04-19", "-000000-01-01", "12", "1", "05", "99", "49", "50", "31", "32", "0", "00",
  "T", "t", " ", "  ", "-", "+", ":", ".", ",", "/", "(", ")", "(comment)", "Z", "z", "UTC", "GMT", "UT", "EST", "PDT", "cst", "AM", "pm", "am", "Jan", "January", "feb", "Sept", "may", "dec", "Mon", "Tuesday", "foo", "x", "12:30", "12:30:15", "12:30:15.5", "12:30:15.123456789", "24:00", "24:00:00", "24:00:01", "24:01", "23:59:60", "T12:30", "T12:30Z", "T12:30:00+01:00", "T12:30:00-0530", "T12:30:00+25:00", "T12:30:00+01", "+0100", "-8", "+10", "-12345", "::", "12::", "1.5", "000000000012", "1234567890123", "999999999", "9999999999999999999", " ", " ", "é", "😀", "T24:00:00.000", "T24:00:00.001", "T00:00:00.1", "T00:00:00.1234", "T00:00:00.", "T00:00:00,5"];
const out: [string, boolean][] = [];
const seen = new Set<string>();
const add = (text: string) => { if (seen.has(text) || text.length > 80) return; seen.add(text); out.push([text, !Number.isNaN(Date.parse(text))]); };
let seed = 12345;
const rnd = (n: number) => { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return seed % n; };
for (const p of parts) add(p);
for (const a of parts) for (const b of parts) { add(a + b); add(a + " " + b); }
for (let i = 0; i < 60000; i++) { const n = 1 + rnd(5); let t = ""; for (let k = 0; k < n; k++) t += parts[rnd(parts.length)] + (rnd(3) === 0 ? " " : ""); add(t); }
const samples = ["Thu, 01 Jan 1970 00:00:00 GMT", "Mon Jan 05 2026 10:00:00 GMT+0100 (CET)", "January 5, 2026", "5 January 2026 10:00 PM", "2026-01-05 10:00", "2026-01-05 10:00:00 +0100", "1/5/2026", "01/05/26 10:00 am", "2026/01/05", "Jan 5", "12/31/1999 23:59:59", "Sat, 15 Nov 2025 12:00:00 -0800", "2026-01-05T10:00:00.000+01:00", "2026-01-05T10:00:00.000Z", "2026-01-05T10:00:00", "2026-01-05T10:00", "20260105", "2026-1-5", "1 jan 2000 0:0:0", "Jan-05-2026", "5-Jan-2026"];
for (const s of samples) add(s);
writeFileSync(join(root, "crates/team/tests/fixtures/js-date.json"), JSON.stringify(out));
console.log(out.length, "texts,", out.filter((x) => x[1]).length, "valid");
