// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/usage-gate.json: random traces of the real UsageLimitGate (src/backend/agent/usage-limit-gate.ts)
// driven by a FAKE CLOCK. The recorder replaces globalThis.Date.now / setTimeout / clearTimeout for the run (the gate code
// and Effect's sleep both read them at call time), so the gate itself is untouched. `readUsage` is a hook controlled by the
// trace (the op `resolve` answers one pending read), `held`/`released` are synchronous. Run from the repo root:
//   bun crates/runtime/tools/record-usage-gate.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { UsageLimitGate, UsageReadFailed } from "../../../src/backend/agent/usage-limit-gate";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const realImmediate = globalThis.setImmediate;
const realNow = Date.now.bind(Date);
const flush = async () => {
  for (let i = 0; i < 6; i++) await new Promise<void>((r) => realImmediate(r));
};

// ---- fake clock -------------------------------------------------------------------------------------------------
const START = 1_700_000_000_000;
let nowMs = START;
let seq = 0;
const timers = new Map<number, { due: number; seq: number; fn: () => void }>();
const MAX_TIMER = 2_147_483_647;
(globalThis as any).setTimeout = (fn: () => void, ms?: number) => {
  const delay = ms !== undefined && ms >= 1 && ms <= MAX_TIMER ? ms : 1;
  const id = ++seq;
  timers.set(id, { due: nowMs + delay, seq: id, fn });
  return { id, ref() {}, unref() {}, hasRef: () => false, [Symbol.toPrimitive]: () => id };
};
(globalThis as any).clearTimeout = (handle: any) => {
  if (handle && typeof handle === "object") timers.delete(handle.id);
};
Date.now = () => nowMs;
async function advanceTo(target: number) {
  for (;;) {
    let best: { due: number; seq: number; fn: () => void; id: number } | null = null;
    for (const [id, t] of timers) if (t.due <= target && (!best || t.due < best.due || (t.due === best.due && t.seq < best.seq))) best = { ...t, id };
    if (!best) break;
    timers.delete(best.id);
    nowMs = Math.max(nowMs, best.due);
    best.fn();
    await flush();
  }
  nowMs = target;
}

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
const pick = <T>(r: () => number, list: readonly T[]): T => list[Math.floor(r() * list.length)] as T;

const PROVIDERS = ["codex", "claude"];
const ACCOUNTS: (string | undefined)[] = [undefined, "default", "acc1"];
const MODELS = ["m1", "m2"];
const keyOf = (provider: string, accountId: string | null, model: string) => ({ provider, accountId, model });
const accountOfAgent = (a: any) => (a.providerAccountId && a.providerAccountId !== "default" ? a.providerAccountId : null);

const traces: any[] = [];
const TRACES = 55;
const OPS = 30;

for (let seed = 1; seed <= TRACES; seed++) {
  const r = rng(seed * 7919);
  nowMs = START + Math.floor(r() * 1000);
  timers.clear();
  const makeAgent = (i: number) => {
    const a: any = { id: `a${i}`, provider: pick(r, PROVIDERS), model: pick(r, MODELS) };
    const acc = pick(r, ACCOUNTS);
    if (acc !== undefined) a.providerAccountId = acc;
    if (r() < 0.35) a.usageLimitReturn = { provider: pick(r, PROVIDERS), model: pick(r, MODELS) };
    return a;
  };
  let agents: any[] = Array.from({ length: 5 }, (_, i) => makeAgent(i));
  let log: any[] = [];
  const reads: { id: number; resolve: (v: any) => void; reject: (e: any) => void }[] = [];
  let readCount = 0;
  const gate = new UsageLimitGate({
    store: { list: () => agents } as never,
    hooks: {
      emit: (event) => log.push({ h: "emit", event }),
      emitRuntimeSnapshot: () => log.push({ h: "snapshot" }),
      scheduleDrain: (agentId) => log.push({ h: "drain", agentId }),
      readUsage: (provider, model, accountId) => {
        const id = ++readCount;
        log.push({ h: "read", id, provider, model, accountId });
        return Effect.tryPromise({
          try: () => new Promise<any>((resolve, reject) => reads.push({ id, resolve, reject })),
          catch: (cause) => new UsageReadFailed({ cause }),
        });
      },
      held: (agentIds) => Effect.sync(() => void log.push({ h: "held", agentIds: [...agentIds] })),
      released: (limit) => Effect.sync(() => void log.push({ h: "released", ...limit })),
    },
  });

  const allKeys: any[] = [];
  for (const provider of PROVIDERS) for (const acc of [null, "acc1"]) for (const model of MODELS) allKeys.push(keyOf(provider, acc, model));
  const queries = () => {
    const q: any[] = [];
    for (const a of agents) q.push(gate.mayDrain(a.id), gate.passesOver(a.id), gate.mayTry(a.id), gate.failureKey(a.id), gate.failureKey(a.id, "m2"));
    q.push(gate.mayDrain("nobody"), gate.passesOver("nobody"), gate.mayTry("nobody"), gate.failureKey("nobody"));
    for (const k of allKeys) q.push(gate.isLimited(k), gate.returnPending(k), gate.isFailed(k), gate.isSpent(k));
    q.push(gate.backupWaitEnd([]), gate.backupWaitEnd(allKeys), gate.backupWaitEnd(allKeys.slice(0, 3)), gate.backupWaitEnd(allKeys.slice(3, 5)));
    q.push(gate.limitedAgents(), gate.limitedModels(), gate.failedModels());
    return q;
  };
  const usageSpec = (): any => {
    const k = r();
    if (k < 0.15) return null;
    if (k < 0.25) return { limits: [] };
    if (k < 0.32) return { limits: [{ id: "x", primary: null, secondary: null }] };
    const window = () =>
      r() < 0.25
        ? null
        : { usedPercent: pick(r, [0, 50, 99, 100, 100, 120]), windowDurationMins: 60, resetsAt: r() < 0.1 ? null : Math.floor(nowMs / 1000) + pick(r, [-50, 10, 40, 300, 900, 4000, 90000]) };
    return { limits: Array.from({ length: pick(r, [1, 1, 2]) }, (_, i) => ({ id: `l${i}`, primary: window(), secondary: window() })) };
  };
  const ops: any[] = [];
  const first = { agents: structuredClone(agents), now: nowMs, queries: queries() };
  for (let n = 0; n < OPS; n++) {
    const agent = pick(r, agents);
    const model = r() < 0.6 ? null : pick(r, MODELS);
    const k = r();
    const before = nowMs;
    let op: any;
    let ret: any = null;
    log = [];
    const resolvable = reads.filter((x) => !(x as any).done);
    if (k < 0.16) {
      op = { op: "failed", agentId: agent.id, model, resetDelayMs: r() < 0.5 ? null : pick(r, [0, 1000, 60000, 3_600_000, 90_000_000]), spent: r() < 0.3, refused: r() < 0.3, notOffered: r() < 0.1 };
      gate.failed(op.agentId, op.model, op.resetDelayMs, op.spent, op.refused, op.notOffered);
    } else if (k < 0.2) {
      op = { op: "notOffered", agentId: agent.id, model };
      gate.notOffered(op.agentId, op.model);
    } else if (k < 0.36) {
      const offset = pick(r, [null, null, -100, 5, 29, 31, 100, 1000, 20000, 200000]);
      op = { op: "reached", agentId: agent.id, model, resetsAt: offset === null ? null : Math.floor(nowMs / 1000) + offset + (r() < 0.2 ? 0.5 : 0) };
      await Effect.runPromise(gate.reached(op.agentId, op.resetsAt, op.model));
    } else if (k < 0.42) {
      op = { op: "completed", agentId: agent.id, model };
      await Effect.runPromise(gate.completed(op.agentId, op.model));
    } else if (k < 0.45) {
      op = { op: "accountReset", provider: pick(r, PROVIDERS), accountId: pick(r, [null, "acc1"]) };
      await Effect.runPromise(gate.accountReset(op.provider, op.accountId));
    } else if (k < 0.48) {
      op = { op: "credentialChanged", provider: pick(r, PROVIDERS), accountId: pick(r, [null, "acc1"]) };
      await Effect.runPromise(gate.credentialChanged(op.provider, op.accountId));
    } else if (k < 0.52) {
      op = { op: "retry", agentId: r() < 0.1 ? "nobody" : agent.id };
      gate.retry(op.agentId);
    } else if (k < 0.56) {
      op = { op: "chosen", agentId: agent.id, limit: pick(r, allKeys) };
      gate.chosen(op.agentId, op.limit);
    } else if (k < 0.6) {
      op = { op: "tryStarted", agentId: r() < 0.1 ? "nobody" : agent.id };
      gate.tryStarted(op.agentId);
    } else if (k < 0.68) {
      op = { op: "returnConfirmed", limit: pick(r, allKeys) };
      ret = gate.returnConfirmed(op.limit);
    } else if (k < 0.86) {
      op = { op: "advance", to: nowMs + pick(r, [1, 500, 5000, 10_000, 10_001, 29_999, 31_000, 120_000, 900_000, 901_000, 3_600_000, 86_400_000, 200_000_000]) };
      await advanceTo(op.to);
    } else if (k < 0.97 && resolvable.length > 0) {
      const read = pick(r, resolvable);
      const spec = r() < 0.12 ? "fail" : usageSpec();
      op = { op: "resolve", id: read.id, usage: spec };
      (read as any).done = true;
      if (spec === "fail") read.reject(new Error("read failed"));
      else read.resolve(spec);
    } else if (k < 0.99) {
      agents = agents.map((a, i) => (i === Math.floor(r() * agents.length) ? makeAgent(i) : a));
      op = { op: "setAgents" };
    } else {
      op = { op: "dispose" };
      await Effect.runPromise(gate.dispose());
    }
    await flush();
    ops.push({ ...op, before, agents: structuredClone(agents), now: nowMs, effects: log, ret, queries: queries() });
  }
  traces.push({ seed, start: first, ops });
}
// strip agents when unchanged to keep the file small
for (const t of traces) {
  let last = JSON.stringify(t.start.agents);
  for (const op of t.ops) {
    if (op.agents === undefined) continue;
    const s = JSON.stringify(op.agents);
    if (s === last) delete op.agents;
    else last = s;
  }
  // `queries` are omitted when equal to the previous answer
  let prev = JSON.stringify(t.start.queries);
  for (const op of t.ops) {
    const q = JSON.stringify(op.queries);
    if (q === prev) delete op.queries;
    else prev = q;
  }
}
writeFileSync(join(out, "usage-gate.json"), `${JSON.stringify({ traces })}\n`);
const count = traces.reduce((n, t) => n + t.ops.length, 0);
const kinds: Record<string, number> = {};
for (const t of traces) for (const o of t.ops) for (const e of o.effects) kinds[e.h] = (kinds[e.h] ?? 0) + 1;
console.log(JSON.stringify({ traces: traces.length, ops: count, kinds }));
Date.now = realNow;
process.exit(0);
