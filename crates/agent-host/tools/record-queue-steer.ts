// biome-ignore-all lint: fixture recorder script, run by hand.
// Records tests/fixtures/queue_steer.json (AGENT-ROWS-2, `queue_steer.rs`): the REAL `parseSteerQueuedMessage`
// (`src/main/ipc/agent-inputs.ts`) and the REAL `agentSteersTurns` (`packages/contracts/src/agent-providers.ts`).
// Run from the repo root:  $OBC/tools/heavy.sh node_modules/.bin/tsx crates/agent-host/tools/record-queue-steer.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
const { parseSteerQueuedMessage } = await import(join(root, "src/main/ipc/agent-inputs.ts"));
const { agentSteersTurns } = await import(join(root, "packages/contracts/src/agent-providers.ts"));

const payloads: unknown[] = [
  { agentId: "a1", deliveryId: "d1", expectedTurnId: "t1" },
  { agentId: "a1", deliveryId: "d1" },
  { agentId: "", deliveryId: "d1", expectedTurnId: "t1" },
  { agentId: "a".repeat(129), deliveryId: "d1", expectedTurnId: "t1" },
  { agentId: "a1", deliveryId: 4, expectedTurnId: "t1" },
  { agentId: " a1 ", deliveryId: "d1", expectedTurnId: "t1", extra: 1 },
  null,
  "x",
  [],
];
const decoders = payloads.map((payload) => {
  try {
    return { payload, ok: parseSteerQueuedMessage(payload) };
  } catch (error) {
    return { payload, error: (error as Error).message };
  }
});
const models = [
  { provider: "opencode", id: "m1", steersTurns: true },
  { provider: "opencode", id: "m2" },
  { provider: "acp", id: "kimi/default", steersTurns: true },
  { provider: "acp", id: "other/x", steersTurns: false },
  { provider: "acp", id: "plain", steersTurns: true },
];
const providers = [
  "codex",
  "claude",
  "grok",
  "opencode",
  "antigravity",
  "cursor",
  "cline",
  "kimi",
  "devin",
  "copilot",
  "mistral",
  "pi",
  "muse",
  "inception",
  "deepseek",
  "openrouter",
  "hermes",
  "acp",
  "unknown-x",
];
const steers: unknown[] = [];
for (const provider of providers)
  for (const model of ["m1", "m2", "kimi/default", "kimi/other", "plain", "other/x", "codex/x", "-bad/x", ""])
    for (const list of [[], models])
      steers.push({ provider, model, models: list, steers: agentSteersTurns({ provider, model }, list) });
writeFileSync(join(out, "queue_steer.json"), `${JSON.stringify({ decoders, steers }, null, 2)}\n`);
console.log(`recorded ${decoders.length} decoders, ${steers.length} steers`);
