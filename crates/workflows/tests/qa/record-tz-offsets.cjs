// QA recorder (QA-WT). Records, for every time zone V8 lists, the UTC offset changes between 2025 and 2031 as V8/ICU
// (the runtime of the TypeScript code) sees them, into qa/tz-offsets.json. `qa_schedule.rs` replays them through
// chrono-tz (the tz data of the Rust port). Run with node 24 (V8 13.6, ICU 78.3, tzdata 2026e):
//   node crates/workflows/tests/qa/record-tz-offsets.cjs
const fs = require("node:fs");
const path = require("node:path");

const formatters = new Map();
function offsetMinutes(zone, ms) {
  let f = formatters.get(zone);
  if (!f) {
    f = new Intl.DateTimeFormat("en-US", {
      timeZone: zone, year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit",
      second: "2-digit", hourCycle: "h23",
    });
    formatters.set(zone, f);
  }
  const p = Object.fromEntries(f.formatToParts(new Date(ms)).map((x) => [x.type, x.value]));
  const local = Date.UTC(Number(p.year), Number(p.month) - 1, Number(p.day), Number(p.hour), Number(p.minute), Number(p.second));
  return Math.round((local - Math.floor(ms / 1000) * 1000) / 60000);
}

const START = Date.UTC(2025, 0, 1);
const END = Date.UTC(2031, 0, 1);
const STEP = 6 * 3600_000;
const zones = {};
for (const zone of Intl.supportedValuesOf("timeZone")) {
  const changes = [];
  let previous = offsetMinutes(zone, START);
  for (let t = START + STEP; t <= END; t += STEP) {
    const current = offsetMinutes(zone, t);
    if (current === previous) continue;
    // Binary search the first minute with the new offset.
    let lo = t - STEP;
    let hi = t;
    while (hi - lo > 60_000) {
      const mid = lo + Math.floor((hi - lo) / 120_000) * 60_000;
      if (offsetMinutes(zone, mid) === previous) lo = mid;
      else hi = mid;
    }
    changes.push([hi, previous, current]);
    previous = current;
  }
  zones[zone] = { start: offsetMinutes(zone, START), changes };
}
const out = { node: process.version, icu: process.versions.icu, tz: process.versions.tz, zones };
fs.writeFileSync(path.join(__dirname, "tz-offsets.json"), JSON.stringify(out));
console.log("zones", Object.keys(zones).length, "tz", process.versions.tz);
