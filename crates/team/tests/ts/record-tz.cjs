// Records which time zone names V8 (`new Intl.DateTimeFormat("en", { timeZone })`) accepts, into
// tests/fixtures/tz-names.json. Run with the app's Electron as node (its V8 and ICU), not bun:
//   ELECTRON_RUN_AS_NODE=1 node_modules/electron/dist/Electron.app/Contents/MacOS/Electron crates/team/tests/ts/record-tz.cjs
const fs = require("node:fs");
const path = require("node:path");
const names = new Set([...Intl.supportedValuesOf("timeZone")]);
function walk(dir, prefix) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (["posix", "right", "Factory", "localtime", "posixrules"].includes(entry.name)) continue;
    const full = path.join(dir, entry.name);
    const name = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) walk(full, name);
    else if (/^[A-Za-z]/.test(name)) names.add(name);
  }
}
walk("/usr/share/zoneinfo", "");
for (const extra of ["\u221201:00", "+2359", "-23:59", "+23:60", "+01:00:00", "ACT", "AET", "US/Pacific-New", "Canada/East-Saskatchewan", "UTC", "GMT", "Z", "z", "utc", "gmt", "Etc/UTC", "Etc/GMT+12", "Etc/GMT-14", "Etc/GMT+13", "Etc/GMT-15", "GMT+1", "GMT-1", "GMT+0", "UTC+1", "+01:00", "-05:30", "+0100", "+01", "-00:00", "+24:00", "EST", "MST", "HST", "CET", "EET", "WET", "MET", "PST8PDT", "EST5EDT", "CST6CDT", "MST7MDT", "", " ", "x", "Local", "local", "Etc/Unknown", "Mars/Base", "America/", "/UTC", "UTC ", " UTC", "America//New_York", "Asia/Katmandu", "Asia/Rangoon", "Europe/Kiev", "Europe/Kyiv", "America/Godthab", "Pacific/Kanton", "America/Ciudad_Juarez", "America/Coyhaique", "Asia/Qostanay", "İstanbul", "ıstanbul", "Europe/İstanbul", "UCT", "Zulu", "GMT0", "GMT-0", "Greenwich", "Universal", "NZ", "NZ-CHAT", "ROC", "ROK", "PRC", "Cuba", "Egypt", "Eire", "Hongkong", "Iceland", "Iran", "Israel", "Jamaica", "Japan", "Kwajalein", "Libya", "Navajo", "Poland", "Portugal", "Singapore", "Turkey", "W-SU", "Etc/GMT0", "Etc/Greenwich", "Etc/UCT", "Etc/Universal", "Etc/Zulu", "a".repeat(101)]) names.add(extra);
for (const n of ["AST4","AST4ADT","CST6","CST6CDT","EST5","EST5EDT","HST10","MST7","MST7MDT","PST8","PST8PDT","YST9","YST9YDT","AST5","XYZ"]) names.add("SystemV/" + n);
const all = [...names];
const withCases = new Set(all);
for (const name of all) {
  if (name.length > 3) {
    withCases.add(name.toLowerCase());
    withCases.add(name.toUpperCase());
  }
}
const table = {};
for (const name of [...withCases].sort()) {
  let ok = true;
  try {
    new Intl.DateTimeFormat("en", { timeZone: name });
  } catch {
    ok = false;
  }
  table[name] = ok;
}
fs.writeFileSync(path.join(__dirname, "..", "fixtures", "tz-names.json"), JSON.stringify(table));
console.log("names", Object.keys(table).length, "valid", Object.values(table).filter(Boolean).length, "node", process.version, "tz", process.versions.tz);
