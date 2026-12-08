// V8 (the real runtime of the app) and JavaScriptCore (bun) disagree on a few time zone names. This makes
// `new Intl.DateTimeFormat("en", { timeZone })` answer like V8 for every name recorded in fixtures/tz-names.json.
import { readFileSync } from "node:fs";
import { join } from "node:path";

const table: Record<string, boolean> = JSON.parse(readFileSync(join(import.meta.dir, "..", "fixtures", "tz-names.json"), "utf8"));
const Real = Intl.DateTimeFormat;
function Patched(this: unknown, locales?: string | string[], options?: Intl.DateTimeFormatOptions) {
  const zone = options?.timeZone;
  if (typeof zone === "string" && Object.hasOwn(table, zone)) {
    if (!table[zone]) throw new RangeError(`Invalid time zone specified: ${zone}`);
    return new Real(locales, { ...options, timeZone: "UTC" });
  }
  return new Real(locales, options);
}
Patched.prototype = Real.prototype;
Patched.supportedLocalesOf = Real.supportedLocalesOf;
(Intl as { DateTimeFormat: unknown }).DateTimeFormat = Patched;
