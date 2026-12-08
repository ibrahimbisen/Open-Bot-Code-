// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records conformance fixtures from the TypeScript originals. Run from the repo root:
//   bun crates/runtime/tools/record-fixtures.ts
// Writes crates/runtime/tests/fixtures/*.json. Re-run when the TS sources change, then `cargo test -p codebot-runtime`.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { ContextCompaction } from "../../../src/backend/agent/context-compaction";
import { PlanContinuation, promisesWork, waitsForUser } from "../../../src/backend/agent/plan-continuation";
import { estimateUsageCost, inputPrice } from "../../../src/backend/agent/usage-pricing";
import { corpus } from "./corpus";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
const write = (name: string, value: unknown) => writeFileSync(join(out, name), `${JSON.stringify(value)}\n`);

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

// ---- heuristics -------------------------------------------------------------------------------------------------
const samples = corpus();
write(
  "heuristics.json",
  samples.map((text) => {
    const next = new PlanContinuation({ limit: 5 }).consider({
      agentId: "a",
      taskId: null,
      deliveryIds: ["d"],
      plan: null,
      earlierPlan: null,
      answer: text,
    });
    return {
      text,
      waitsForUser: waitsForUser(text),
      promisesWork: promisesWork(text),
      nextStep: next !== null && "kind" in next && next.kind === "nextStep",
    };
  }),
);
console.log("heuristics", samples.length);

// ---- plan continuation state machine ----------------------------------------------------------------------------
const STEP_TEXTS = ["Write tests", "Fix bug", 'Update docs "quoted"', "Run build ", "Deploy"];
const STATUSES = ["pending", "inProgress", "completed"] as const;
function plan(rand: () => number) {
  if (rand() < 0.3) return null;
  const n = Math.floor(rand() * 4);
  return {
    explanation: null,
    steps: Array.from({ length: n }, (_, i) => ({
      id: `s${i}`,
      text: STEP_TEXTS[Math.floor(rand() * STEP_TEXTS.length)],
      status: STATUSES[Math.floor(rand() * 3)],
    })),
  };
}
const answerPool = [
  undefined,
  "Done.",
  "Now let me run the tests.",
  "Should I continue?",
  "Vou rodar os testes.",
  "Which one do you want?",
  "I'll wait for you.",
  ...samples.filter((_, i) => i % 37 === 0),
];
const GAPS = ["Tests were not run.", 'The docs "mention" a flag\nthat is gone.', "", "Deploy missing"];
const pick = <T>(rand: () => number, list: readonly T[]): T => list[Math.floor(rand() * list.length)] as T;
const planTraces: unknown[] = [];
for (let seed = 1; seed <= 150; seed++) {
  const rand = rng(seed);
  const limit = pick(rand, [1, 2, 3, 5]);
  const pc = new PlanContinuation({ limit });
  const ops: unknown[] = [];
  const steps = 5 + Math.floor(rand() * 40);
  for (let i = 0; i < steps; i++) {
    const agentId = pick(rand, ["a1", "a2"]);
    const taskId = pick(rand, [null, null, "t1"]);
    const deliveryIds = pick(rand, [["d1"], ["d1", "d2"], ["d2"], ["d3"], []]);
    const r = rand();
    if (r < 0.45) {
      const args = {
        agentId,
        taskId,
        deliveryIds,
        plan: plan(rand),
        earlierPlan: plan(rand),
        answer: pick(rand, answerPool),
        finishCheck: pick(rand, [undefined, "no", "allowed", "only"] as const),
        nextStep: pick(rand, [undefined, true, false]),
      };
      ops.push({ op: "consider", args, result: pc.consider(args) ?? null });
    } else if (r < 0.58) {
      const gap = pick(rand, GAPS);
      ops.push({
        op: "afterFinishCheck",
        args: { agentId, taskId, gap },
        result: pc.afterFinishCheck(agentId, taskId, gap) ?? null,
      });
    } else if (r < 0.65) {
      ops.push({ op: "waitsForCheck", args: { agentId, taskId }, result: pc.waitsForCheck(agentId, taskId) });
    } else if (r < 0.75) {
      const args = { agentId, taskId, deliveryIds, plan: plan(rand), earlierPlan: plan(rand) };
      ops.push({ op: "afterFailedCompaction", args, result: pc.afterFailedCompaction(args) ?? null });
    } else if (r < 0.83) {
      const args = { agentId, taskId, deliveryIds, plan: plan(rand), earlierPlan: plan(rand) };
      ops.push({ op: "afterProviderExit", args, result: pc.afterProviderExit(args) ?? null });
    } else if (r < 0.95) {
      const deliveryId = pick(rand, ["d1", "d2", "d3"]);
      const othersQueued = rand() < 0.2;
      ops.push({
        op: "claim",
        args: { agentId, taskId, deliveryId, othersQueued },
        result: pc.claim(agentId, taskId, deliveryId, othersQueued),
      });
    } else {
      const withTask = rand() < 0.5;
      pc.cancel(agentId, withTask ? taskId : undefined);
      ops.push({
        op: "cancel",
        args: {
          agentId,
          taskId: withTask ? taskId : undefined === undefined ? null : null,
          all: !withTask,
          taskIdGiven: withTask ? taskId : null,
        },
        result: null,
      });
    }
  }
  planTraces.push({ limit, ops });
}
write("plan_traces.json", planTraces);
console.log("plan traces", planTraces.length);

// ---- context compaction budget ----------------------------------------------------------------------------------
function compaction(errors: string[]) {
  const agent = { id: "a1", provider: "codex", threadId: "th" };
  return new ContextCompaction({
    store: { list: () => [agent], database: { activeProviderSession: () => null } } as never,
    providers: {
      clientForAgent: () => ({ contextCompaction: "request", provider: "codex" }),
      isReady: () => true,
    } as never,
    emitError: (code: string) => errors.push(code),
    scheduleDrain: () => {},
    rotateSession: (() => {}) as never,
    loadSession: (() => {}) as never,
    rotatesSession: () => true,
    isStopping: () => true,
  });
}
const budgetTraces: unknown[] = [];
for (let seed = 1; seed <= 150; seed++) {
  const rand = rng(1000 + seed);
  const errors: string[] = [];
  const cc = compaction(errors);
  const windowSize = pick(rand, [1000, 8192, 200000, 1000000]);
  const ops: unknown[] = [];
  const steps = 10 + Math.floor(rand() * 50);
  for (let i = 0; i < steps; i++) {
    const before = errors.length;
    const r = rand();
    const thread = pick(rand, ["th", "th", "th2"]);
    let op: Record<string, unknown>;
    if (r < 0.34) {
      const used = Math.floor(rand() * windowSize * pick(rand, [0.4, 0.7, 1.1]));
      const params =
        pick(rand, [0, 0, 0, 1, 2]) === 1
          ? { tokenUsage: { last: { totalTokens: -5 }, modelContextWindow: windowSize } }
          : { tokenUsage: { last: { totalTokens: used }, modelContextWindow: windowSize } };
      Effect.runSync(cc.updateBudget(thread, params, "a1"));
      op = { op: "updateBudget", thread, used: params.tokenUsage.last.totalTokens, window: windowSize };
    } else if (r < 0.42) op = { op: "retrying", thread, result: Effect.runSync(cc.retrying(thread)) };
    else if (r < 0.5) {
      const characters = Math.floor(rand() * windowSize * 4);
      Effect.runSync(cc.expectInput(thread, characters));
      op = { op: "expectInput", thread, characters };
    } else if (r < 0.56) op = { op: "repeatsCompaction", thread, result: Effect.runSync(cc.repeatsCompaction(thread)) };
    else if (r < 0.6) op = { op: "usedPercent", thread, result: cc.usedPercent(thread) };
    else if (r < 0.63) op = { op: "contextInputCharacters", thread, result: cc.contextInputCharacters(thread) };
    else if (r < 0.75) {
      const manual = rand() < 0.3;
      const turnId = pick(rand, [null, "turn1"]);
      op = { op: "reserve", thread, manual, turnId, result: Effect.runSync(cc.reserve("a1", thread, manual, turnId)) };
    } else if (r < 0.8) op = { op: "claimTurn", thread, result: Effect.runSync(cc.claimTurn("a1", thread, "turn1")) };
    else if (r < 0.85) {
      Effect.runSync(cc.markCompacted(thread));
      op = { op: "markCompacted", thread };
    } else if (r < 0.92) {
      const status = pick(rand, ["completed", "failed"]);
      Effect.runSync(cc.finish("a1", thread, status));
      op = { op: "finish", thread, status };
    } else if (r < 0.95) {
      Effect.runSync(cc.dropReservation("a1", thread, "turn1"));
      op = { op: "dropReservation", thread };
    } else if (r < 0.98) {
      const used = Math.floor(rand() * windowSize);
      Effect.runSync(cc.observeUsage(thread, used, windowSize, false, null));
      op = { op: "observeUsage", thread, used, window: windowSize };
    } else {
      Effect.runSync(cc.beginTurn(thread));
      op = { op: "beginTurn", thread };
    }
    op.errors = errors.slice(before);
    // What the callers read synchronously after the call (the Rust side sends it back as `views`).
    op.view = {
      usedPercent: cc.usedPercent(thread),
      inputCharacters: cc.contextInputCharacters(thread),
      held: cc.heldThreads("a1").includes(thread),
      compactionTurn: cc.isCompactionTurn(thread, "turn1"),
    };
    ops.push(op);
  }
  budgetTraces.push({ ops });
}
write("budget_traces.json", budgetTraces);
console.log("budget traces", budgetTraces.length);

// ---- usage pricing ------------------------------------------------------------------------------------------------
const source = readFileSync(join(here, "../../../src/backend/agent/usage-pricing.ts"), "utf8");
const keys = [...source.matchAll(/^\s*"([a-z]+:[^"]+)":/gm)].map((m) => m[1] as string);
const models: Array<[string, string]> = keys.map((k) => [k.slice(0, k.indexOf(":")), k.slice(k.indexOf(":") + 1)]);
models.push(
  ["claude", "claude-opus-5[1m]"],
  ["claude", "claude-sonnet-5-5[1m]"],
  ["claude", "unknown"],
  ["codex", "nope"],
  ["antigravity", "gemini-4-neon-high"],
  ["antigravity", "claude-opus-5-5-low"],
  ["antigravity", "gemini-3.8-flash-minimal"],
  ["antigravity", "gemini-4-argon-medium"],
  ["codex", "gpt-6-astra-high"],
  ["grok", "grok-4.6"],
);
const tokenSets = [
  { uncachedInput: 1000, cachedInput: 5000, cacheCreation: 0, output: 400 },
  { uncachedInput: 1234567, cachedInput: 0, cacheCreation: 0, output: 99999 },
  { uncachedInput: 100000, cachedInput: 100000, cacheCreation: 100000, output: 1 },
  { uncachedInput: 150000, cachedInput: 60000, cacheCreation: 0, output: 20000 },
  { uncachedInput: 100000, cachedInput: 0, cacheCreation: 1, output: 0 },
  { uncachedInput: 0, cachedInput: 0, cacheCreation: 0, output: 0 },
  { uncachedInput: 300000, cachedInput: 0, cacheCreation: 0, output: 1000 },
  { uncachedInput: 272000, cachedInput: 0, cacheCreation: 0, output: 1000 },
  { uncachedInput: 272001, cachedInput: 0, cacheCreation: 0, output: 1000 },
  { uncachedInput: 200000, cachedInput: 0, cacheCreation: 0, output: 1000 },
  { uncachedInput: 100000, cachedInput: 1, cacheCreation: 0, output: 1000 },
  { uncachedInput: 100001, cachedInput: 0, cacheCreation: 0, output: 1000 },
  { uncachedInput: 7, cachedInput: 3, cacheCreation: 11, output: 13 },
  { uncachedInput: null, cachedInput: 0, cacheCreation: 0, output: 0 },
  { uncachedInput: 0, cachedInput: null, cacheCreation: 0, output: 0 },
  { uncachedInput: 0, cachedInput: 0, cacheCreation: null, output: 0 },
  { uncachedInput: 0, cachedInput: 0, cacheCreation: 0, output: null },
];
const dates = ["2026-11-30T23:59:59.999Z", "2026-12-01T00:00:00.000Z", "2027-01-01T00:00:00.000Z"];
const usage: unknown[] = [];
for (const [provider, model] of models) {
  usage.push({ kind: "inputPrice", provider, model, result: inputPrice(provider, model) });
  for (const tokens of tokenSets) {
    const total = (tokens.uncachedInput ?? 0) + (tokens.cachedInput ?? 0) + (tokens.cacheCreation ?? 0);
    for (const [last, smallest] of [
      [null, null],
      [total, null],
      [null, 300000],
      [total + 1, 100001],
    ] as const) {
      for (const at of dates) {
        usage.push({
          kind: "cost",
          provider,
          model,
          tokens,
          last,
          smallest,
          at,
          result: estimateUsageCost(provider, model, tokens, last, smallest, at),
        });
      }
    }
  }
}
write("usage_pricing.json", usage);
console.log("usage", usage.length, "models", models.length);
