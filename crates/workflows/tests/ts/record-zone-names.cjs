// Records every time zone name that the app's JavaScript engine accepts in `new Intl.DateTimeFormat("en-US",
// { timeZone })`, with the name it resolves to, into crates/workflows/data/v8-time-zones.txt (`name canonical` lines).
// Candidates: every ASCII and UTF-16 word of the ICU data file, the zoneinfo folder of this computer and a few legacy
// names. ECMA-402 offset zones (`+01:00`) are not listed: `src/zone.rs` reads them itself.
//
// Run with the app's Electron as node (the ICU data and tz rules of the shipped app):
//   ELECTRON_RUN_AS_NODE=1 "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron" \
//     crates/workflows/tests/ts/record-zone-names.cjs
const fs = require("node:fs");
const path = require("node:path");

const repo = path.resolve(__dirname, "..", "..", "..", "..");
const icuData =
  process.argv[2] ??
  path.join(
    repo,
    "node_modules/electron/dist/Electron.app/Contents/Frameworks/Electron Framework.framework/Resources/icudtl.dat",
  );
const names = new Set(Intl.supportedValuesOf("timeZone"));
const word = /[A-Za-z][A-Za-z0-9_+-]*(?:\/[A-Za-z0-9_+-]+){0,3}/g;
const bytes = fs.readFileSync(icuData);
for (const text of [bytes.toString("latin1"), bytes.toString("utf16le"), bytes.subarray(1).toString("utf16le")]) {
  for (const match of text.matchAll(word)) if (match[0].length <= 64) names.add(match[0]);
}
function walk(dir, prefix) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const name = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) walk(path.join(dir, entry.name), name);
    else names.add(name);
  }
}
if (fs.existsSync("/usr/share/zoneinfo")) walk("/usr/share/zoneinfo", "");
for (const legacy of ["US/Pacific-New", "Canada/East-Saskatchewan", "SystemV/EST5"]) names.add(legacy);

const accepted = new Map();
for (const name of names) {
  let resolved;
  try {
    resolved = new Intl.DateTimeFormat("en-US", { timeZone: name }).resolvedOptions().timeZone;
  } catch {
    continue;
  }
  if (/^[+\-−]/.test(name)) continue;
  const key = name.toLowerCase();
  // Keep the spelling ICU itself uses when a candidate only differs in case.
  const kept = accepted.get(key);
  if (!kept || name === resolved || (kept[0] !== kept[1] && /[A-Z]/.test(name) && !/[A-Z]/.test(kept[0])))
    accepted.set(key, [name, resolved]);
}
const lines = [...accepted.values()].sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0)).map((p) => p.join(" "));
const header = `# V8 ${process.versions.v8} ICU ${process.versions.icu} tz ${process.versions.tz}: name, then the name it resolves to`;
fs.writeFileSync(path.join(repo, "crates/workflows/data/v8-time-zones.txt"), `${header}\n${lines.join("\n")}\n`);
console.log("names", lines.length, "tz", process.versions.tz, "icu", process.versions.icu);
