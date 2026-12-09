// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/finish-check.json from the REAL finish-check.ts. Run from the repo root:
//   bun crates/runtime/tools/record-finish-check.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { finishCheckGap, finishCheckPrompt } from "../../../src/backend/agent/finish-check";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
function rng(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const r = rng(11);
const pick = <T>(l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
const words = ["build", "test", "file", "  spaced\n\tout ", "fix", "résumé", "→", "done", "x".repeat(150), "line\r\nbreak", " nb sp"];
const text = (max: number) => Array.from({ length: Math.floor(r() * max) }, () => pick(words)).join(pick([" ", "  ", "\n"]));
const opt = (v: () => unknown, p = 0.5) => (r() < p ? v() : undefined);

const prompts: any[] = [];
for (let i = 0; i < 60; i++) {
  const steps = Array.from({ length: r() < 0.2 ? 0 : Math.floor(r() * (r() < 0.1 ? 60 : 6)) }, (_, n) => ({
    id: `s${n}`,
    kind: pick(["tool", "tool", "thinking", "message"]),
    startedAt: "t",
    endedAt: null,
    ...(opt(() => true, 0.2) ? { failed: true } : {}),
    ...(opt(() => text(3)) !== undefined ? { tool: text(2) } : {}),
    ...(opt(() => 1, 0.4) ? { command: text(4) } : {}),
    ...(opt(() => 1, 0.3) ? { text: text(4) } : {}),
    ...(opt(() => 1, 0.3) ? { error: text(3) } : {}),
    ...(opt(() => 1, 0.5) ? { result: r() < 0.3 ? `…${text(30)}` : text(30) } : {}),
  }));
  const input: any = {
    request: Array.from({ length: 1 + Math.floor(r() * 3) }, () => text(r() < 0.1 ? 250 : 6)),
    context: Array.from({ length: Math.floor(r() * 9) }, () => ({ author: pick(["user", "assistant"]), text: text(r() < 0.2 ? 200 : 5) })),
    steps,
    plan: r() < 0.4 ? { steps: Array.from({ length: 1 + Math.floor(r() * 3) }, () => ({ status: pick(["pending", "completed"]), text: text(4) })) } : null,
    answer: text(r() < 0.1 ? 300 : 8),
    continuations: Math.floor(r() * 5),
  };
  if (r() < 0.4) input.earlierAnswers = Array.from({ length: Math.floor(r() * 6) }, () => text(r() < 0.1 ? 250 : 5));
  if (r() < 0.4) input.earlierGaps = Array.from({ length: Math.floor(r() * 4) }, () => text(r() < 0.2 ? 200 : 5));
  if (r() < 0.5) input.awaitsTeammate = r() < 0.7;
  prompts.push({ input: { ...input, plan: input.plan?.steps ?? null }, prompt: finishCheckPrompt(input) });
}
const gaps = ["done", "continue", "continue", "user", "blocked", "waiting"].flatMap((verdict) =>
  [undefined, null, "", "  \n ", "do the thing", "y".repeat(700), "  padded  "].map((missing) => ({
    verdict,
    missing,
    result: finishCheckGap({ verdict, ...(missing === undefined ? {} : { missing }) } as never),
  })),
);
writeFileSync(join(out, "finish-check.json"), JSON.stringify({ prompts, gaps }));
console.log("wrote finish-check.json");
