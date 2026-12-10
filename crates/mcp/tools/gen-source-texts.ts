// Writes src/source_texts.json: the English source texts that the MCP crate shows (every key that names MCP).
//   ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/mcp/tools/gen-source-texts.ts
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { source } from "../../../packages/i18n/src/messages/en/source";

const kept = Object.entries(source).filter(([key]) => /mcp/iu.test(key));
const sorted = Object.fromEntries(kept.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
const target = join(import.meta.dirname, "..", "src", "source_texts.json");
writeFileSync(target, `${JSON.stringify(sorted, null, 1)}\n`);
process.stdout.write(`${Object.keys(sorted).length} texts -> ${target}\n`);
