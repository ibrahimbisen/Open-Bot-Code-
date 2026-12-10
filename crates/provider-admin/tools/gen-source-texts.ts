import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { source } from "../../../packages/i18n/src/messages/en/source";

const sorted = Object.fromEntries(Object.entries(source).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
const target = join(import.meta.dirname, "..", "src", "source_texts.json");
writeFileSync(target, `${JSON.stringify(sorted, null, 1)}\n`);
process.stdout.write(`${Object.keys(sorted).length} texts -> ${target}\n`);
