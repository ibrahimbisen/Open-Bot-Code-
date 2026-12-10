// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/usage-normalize.json: `normalizeAccountUsage(rateLimits, model?)` of
// `src/backend/agent/account-usage.ts` on sample `account/rateLimits/read` answers (AGENT-PROV, `providers/runtime/usage.rs`).
// Run from the repo root:  $OBC/tools/heavy.sh bun crates/agent-host/tools/record-usage-normalize.ts
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { normalizeAccountUsage } from "../../../src/backend/agent/account-usage";

const win = (usedPercent: unknown, windowDurationMins: unknown, resetsAt: unknown) => ({
  usedPercent,
  windowDurationMins,
  resetsAt,
});
const cases: Array<{ name: string; input: any; model?: string }> = [
  { name: "empty", input: {} },
  { name: "null", input: null },
  {
    name: "codex single",
    input: { rateLimits: { limitId: "codex", primary: win(42.5, 300, 2000000000), secondary: win(10, 10080, null) } },
  },
  {
    name: "clamped and bad windows",
    input: { rateLimits: { primary: win(120, 300, 1), secondary: win(-5, "x", 2), tertiary: undefined } },
  },
  {
    name: "credits",
    input: { rateLimits: { limitId: "codex", primary: win(1, 1, 1), credits: { available: true } } },
  },
  {
    name: "credits null",
    input: { rateLimits: { limitId: "codex", primary: win(1, 1, 1), credits: null } },
  },
  {
    name: "by id without model",
    input: {
      rateLimitsByLimitId: {
        codex: { limitId: "codex", primary: win(5, 300, 9) },
        other: { limitId: "other", limitName: "GPT-X", primary: win(6, 300, 9) },
        gone: null,
      },
    },
  },
  {
    name: "by id with model",
    input: {
      rateLimits: { limitId: "codex", primary: win(5, 300, 9) },
      rateLimitsByLimitId: {
        codex: { limitId: "codex", primary: win(5, 300, 9) },
        other: { limitId: "other", limitName: "GPT-X", primary: win(6, 300, 9) },
      },
    },
    model: " gpt-x ",
  },
  {
    name: "by id model no match no fallback",
    input: { rateLimitsByLimitId: { codex: { primary: win(5, 300, 9) }, a: { limitId: "a", primary: win(1, 2, 3) } } },
    model: "nothing",
  },
  {
    name: "groups shared tertiary",
    input: {
      rateLimits: { limitId: "grok", primary: win(5, 300, 9) },
      groups: [
        { name: "Pro", models: ["m1", "m2"], primary: win(7, 60, 10), secondary: null },
        { name: "x".repeat(200), models: ["y".repeat(200)], primary: null, secondary: win(1, 2, 3) },
      ],
      sharedQuotaWith: "team",
      tertiary: win(3, 4, 5),
    },
  },
];
const out = cases.map((entry) => ({
  name: entry.name,
  input: entry.input,
  model: entry.model ?? null,
  output: normalizeAccountUsage(entry.input, entry.model),
}));
const here = dirname(fileURLToPath(import.meta.url));
writeFileSync(join(here, "../tests/fixtures/usage-normalize.json"), `${JSON.stringify(out, null, 2)}\n`);
console.log(`recorded ${out.length} cases`);
