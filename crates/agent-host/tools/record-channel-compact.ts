// biome-ignore-all lint: fixture recorder script, run by hand.
// Records tests/fixtures/channel_compact.json (AGENT-ROWS-2, `channel_compact.rs`): the REAL `fixedContextCompaction`
// (`src/backend/agent-client.ts`) and `compactsOnRequest` (`src/backend/agent/context-compaction.ts`), and the REAL
// source texts of the channel compaction refusals, over every provider and last compaction mode.
// `#mayCompactOnRequest` is `mode === undefined || compactsOnRequest(mode)` with `lastCompactionMode ?? fixed`.
// Run from the repo root:  $OBC/tools/heavy.sh node_modules/.bin/tsx crates/agent-host/tools/record-channel-compact.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const { fixedContextCompaction } = await import(join(root, "src/backend/agent-client.ts"));
const { compactsOnRequest } = await import(join(root, "src/backend/agent/context-compaction.ts"));
const { sourceText } = await import(join(root, "packages/i18n/src/source-text.ts")).catch(() => ({ sourceText: null }));

const providers = ["claude", "codex", "acp", "kimi", "gemini", "grok"];
const modes = [null, "events", "request", "native", "handoff", "unsupported"];
const fixed = Object.fromEntries(providers.map((p) => [p, fixedContextCompaction(p) ?? null]));
const rows = [];
for (const provider of providers)
  for (const last of modes) {
    const mode = last ?? fixedContextCompaction(provider);
    rows.push({ provider, last, mayCompactOnRequest: mode === undefined || compactsOnRequest(mode) });
  }
const keys = [
  "error.backend.channelWaitBeforeCompact",
  "error.backend.channelCompactNoSession",
  "error.backend.channelCompactNotSupported",
  "error.backend.channelCompactProviderUnavailable",
  "error.backend.channelCompactUnavailable",
];
const texts = sourceText ? Object.fromEntries(keys.map((key) => [key, sourceText(key)])) : null;
writeFileSync(join(out, "channel_compact.json"), `${JSON.stringify({ fixed, rows, texts }, null, 2)}\n`);
console.log(`recorded ${rows.length} rows`);
