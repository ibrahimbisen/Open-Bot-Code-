// biome-ignore-all lint: generator script, run by hand with bun.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { en } from "../../../packages/i18n/src/messages/en/index";
import { source } from "../../../packages/i18n/src/messages/en/source";

const PREFIXES = ["error.vault.", "error.connector."] as const;

const KEYS = [
  "dialog.chooseVaultCsv",
  "dialog.filter.csv",
  "error.app.notReady",
  "error.app.secretStorageUnavailable",
  "error.team.connectorsUnsupported",
  "error.team.vaultUnsupported",
] as const;

const catalog = { ...(en as Record<string, unknown>), ...(source as Record<string, unknown>) };
const texts: Record<string, string> = {};
const keys = [...KEYS, ...Object.keys(catalog).filter((key) => PREFIXES.some((prefix) => key.startsWith(prefix)))];
for (const key of [...new Set(keys)].sort()) {
  const text = catalog[key];
  if (typeof text !== "string") throw new Error(`no plain source text for ${key}`);
  texts[key] = text;
}
const out = join(dirname(fileURLToPath(import.meta.url)), "..", "src", "data", "text.json");
writeFileSync(out, `${JSON.stringify(texts, null, 2)}\n`);
console.log(`wrote ${Object.keys(texts).length} texts to ${out}`);
