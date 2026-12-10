// Records the UTC offsets of ICU's 13 `SystemV/` zones as the JavaScript engine gives them (`Intl.DateTimeFormat`
// with `timeZoneName: "longOffset"`) into crates/workflows/tests/fixtures/system-v.json: every change from 1890 to 2040
// to the second, and the offset on 15 January and 1 July of far years. `src/zone.rs` builds these zones itself (they
// are not in tzdata), so `tests/zone.rs` checks them against this table.
//
// Run with Node 24 (ICU 78, the same SystemV data as Electron 45):
//   PATH=$HOME/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH node crates/workflows/tests/ts/record-system-v.cjs
const fs = require("node:fs");
const path = require("node:path");

const zones = [
  "SystemV/AST4", "SystemV/AST4ADT", "SystemV/CST6", "SystemV/CST6CDT", "SystemV/EST5", "SystemV/EST5EDT",
  "SystemV/HST10", "SystemV/MST7", "SystemV/MST7MDT", "SystemV/PST8", "SystemV/PST8PDT", "SystemV/YST9",
  "SystemV/YST9YDT",
];
const formats = new Map();
function minutes(zone, ms) {
  if (!formats.has(zone)) formats.set(zone, new Intl.DateTimeFormat("en-US", { timeZone: zone, timeZoneName: "longOffset" }));
  const name = formats.get(zone).formatToParts(new Date(ms)).find((part) => part.type === "timeZoneName").value;
  const match = /^GMT(?:([+-])(\d\d):(\d\d))?$/.exec(name);
  if (!match) throw new Error(`${zone}: ${name}`);
  return match[1] ? (match[1] === "-" ? -1 : 1) * (Number(match[2]) * 60 + Number(match[3])) : 0;
}
const DAY = 86_400_000;
const from = Date.UTC(1890, 0, 1);
const to = Date.UTC(2040, 0, 1);
const farYears = [-271820, -100, 1, 1000, 1800, 1901, 2100, 2500, 9999, 10000, 100000, 275759];
const out = { node: process.version, icu: process.versions.icu, tz: process.versions.tz, from, to, zones: {} };
for (const zone of zones) {
  const start = minutes(zone, from);
  const changes = [];
  let previous = start;
  for (let t = from + DAY; t <= to; t += DAY) {
    const now = minutes(zone, t);
    if (now === previous) continue;
    let lo = t - DAY;
    let hi = t;
    while (hi - lo > 1000) {
      const mid = lo + Math.floor((hi - lo) / 2000) * 1000;
      if (minutes(zone, mid) === previous) lo = mid;
      else hi = mid;
    }
    changes.push([hi, now]);
    previous = now;
  }
  const far = [];
  for (const year of farYears) {
    for (const month of [0, 6]) {
      const d = new Date(0);
      d.setUTCFullYear(year, month, month === 0 ? 15 : 1);
      d.setUTCHours(12, 0, 0, 0);
      far.push([d.getTime(), minutes(zone, d.getTime())]);
    }
  }
  out.zones[zone] = { start, changes, far };
}
const file = path.resolve(__dirname, "..", "fixtures", "system-v.json");
fs.writeFileSync(file, `${JSON.stringify(out)}\n`);
console.log(file, Object.entries(out.zones).map(([z, e]) => `${z}:${e.changes.length}`).join(" "));
