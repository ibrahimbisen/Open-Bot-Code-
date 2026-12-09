// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/compaction.json: random traces of the REAL ContextCompaction (src/backend/agent/context-compaction.ts,
// with the TypeScript ContextBudgetState behind the port) under a FAKE CLOCK. The recorder replaces globalThis.Date.now,
// setTimeout and clearTimeout for the run (the class and Effect read them at call time), so the source file is untouched.
// Every hook (emitError, scheduleDrain, changed, compacted, compactBeforeCacheExpiry, loadSession, rotateSession) and every
// provider request is logged in call order; loadSession, rotateSession and client.request are either answered at once or
// stay pending until the trace resolves them (op `resolve`). After each op the log, the return value, the synchronous reads
// and the pending timers are recorded. Run from the repo root:
//   bun crates/runtime/tools/record-compaction.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect, Fiber } from "effect";
import { ContextCompaction } from "../../../src/backend/agent/context-compaction";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const realImmediate = globalThis.setImmediate;
const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise<void>((r) => realImmediate(r));
};

// ---- fake clock -------------------------------------------------------------------------------------------------
const START = 1_700_000_000_000;
let nowMs = START;
let seq = 0;
const timers = new Map<number, { due: number; seq: number; fn: () => void; cache: boolean }>();
const MAX_TIMER = 2_147_483_647;
(globalThis as any).setTimeout = (fn: () => void, ms?: number) => {
  const delay = ms !== undefined && ms >= 1 && ms <= MAX_TIMER ? ms : 1;
  const id = ++seq;
  // the cache-expiry timers are reported apart: the Rust runner keeps them in the ported CacheExpiryCompaction
  timers.set(id, { due: nowMs + delay, seq: id, fn, cache: String(new Error().stack).includes("cache-expiry-compaction") });
  return { id, ref() {}, unref() {}, hasRef: () => false, [Symbol.toPrimitive]: () => id };
};
(globalThis as any).clearTimeout = (handle: any) => {
  if (handle && typeof handle === "object") timers.delete(handle.id);
};
Date.now = () => nowMs;
async function advanceTo(target: number) {
  for (;;) {
    let best: { due: number; seq: number; fn: () => void; id: number; cache: boolean } | null = null;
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
const weighted = <T>(r: () => number, list: readonly (readonly [T, number])[]): T => {
  const total = list.reduce((n, [, w]) => n + w, 0);
  let x = r() * total;
  for (const [v, w] of list) {
    x -= w;
    if (x < 0) return v;
  }
  return list[list.length - 1]![0];
};

const HOUR = 3_600_000;
const MODES = ["events", "events", "request", "request", "handoff", "native", undefined] as const;
const TURNS = ["u1", "u2"];

const traces: any[] = [];
const coverage: Record<string, number> = {};
const bump = (k: string) => void (coverage[k] = (coverage[k] ?? 0) + 1);
const TRACES = 70;
const OPS = 44;

for (let seed = 1; seed <= TRACES; seed++) {
  const r = rng(seed * 104729);
  nowMs = START + Math.floor(r() * 1000);
  timers.clear();
  let log: any[] = [];

  const modes = {
    load: pick(r, ["ok", "ok", "ok", "ok", "false", "fail", "pending"] as const),
    req: pick(r, ["ok", "ok", "fail", "pending", "pending"] as const),
    interrupt: pick(r, ["ok", "fail", "pending"] as const),
    rotate: pick(r, ["ok", "ok", "null", "fail", "pending"] as const),
  };
  const initialModes = { ...modes };
  const rotates = r() < 0.7;
  const timeoutMs = pick(r, [undefined, undefined, 1000, 40_000] as const);
  const cacheDelay = pick(r, [undefined, undefined, undefined, 5000, 90_000] as const);
  const cacheTtl = pick(r, [null, 2 * HOUR, 2 * HOUR, 90 * 60_000, 30 * 60_000] as const);

  // pending answers the trace can resolve
  const pending: { kind: string; n: number; agentId: string | null; resolve: (v: any) => void; reject: (e: any) => void; done: boolean }[] = [];
  const counts = { load: 0, req: 0, rotate: 0 };
  const waitFor = (kind: string, n: number, agentId: string | null = null) =>
    Effect.tryPromise({
      try: () =>
        new Promise<any>((resolve, reject) => {
          const entry = { kind, n, agentId, resolve: (v: any) => ((entry.done = true), resolve(v)), reject: (e: any) => ((entry.done = true), reject(e)), done: false };
          pending.push(entry);
        }),
      catch: (cause) => ({ cause }),
    });
  const knownThreads = new Set<string>();
  const ownerOf = new Map<string, string>();

  const clients: any[] = [];
  const makeClient = (name: string) => {
    const mode = pick(r, MODES);
    const client: any = {
      name,
      provider: `p-${name}`,
      contextCompaction: mode,
      ...(r() < 0.5 ? { compactsOnDemand: true } : r() < 0.3 ? { compactsOnDemand: false } : {}),
      running: true,
      request: (method: string, params: unknown, _decoder: unknown, timeout?: number) => {
        const n = ++counts.req;
        log.push({ h: "req", n, client: name, method, params, timeoutMs: timeout ?? null });
        const how = method === "turn/interrupt" ? modes.interrupt : modes.req;
        if (how === "ok") return Effect.succeed({});
        if (how === "fail") return Effect.fail({ cause: "request failed" } as any);
        return waitFor("req", n);
      },
    };
    if (cacheTtl !== null) client.promptCacheTtlMs = () => cacheTtl;
    clients.push(client);
    return client;
  };

  const agentDefs = [
    { id: "a1", threads: ["t1", "t1b"] },
    { id: "a2", threads: ["t2"] },
    { id: "a3", threads: ["t3"] },
  ];
  const agents = agentDefs.map((d) => ({ id: d.id, provider: `prov-${d.id}`, workspacePath: `/w/${d.id}`, threadId: d.threads[0] }));
  const clientOf = new Map<string, any>();
  for (const a of agents) clientOf.set(a.id, r() < 0.2 && clients.length > 0 ? clients[0] : makeClient(`c${clients.length + 1}`));
  for (const d of agentDefs) for (const t of d.threads) (ownerOf.set(t, d.id), knownThreads.add(t));
  let ready = true;
  let stopping = false;

  const cc = new ContextCompaction({
    timeoutMs,
    cacheExpiryDelayMs: cacheDelay,
    store: {
      list: () => agents,
      database: { activeProviderSession: (threadId: string, _provider: string) => ({ externalSessionId: threadId }) },
    } as never,
    providers: { clientForAgent: (agent: any) => clientOf.get(agent.id) ?? null, isReady: () => ready } as never,
    emitError: (code, error: any, agentId, context) =>
      log.push({ h: "emit", code, text: typeof error === "string" ? error : String(error?.message ?? error), agentId: agentId ?? null, context: context ?? null }),
    scheduleDrain: (agentId) => log.push({ h: "drain", agentId }),
    changed: () => log.push({ h: "changed" }),
    compacted: (threadId) => log.push({ h: "compacted", threadId }),
    compactBeforeCacheExpiry: (agentId, threadId) => log.push({ h: "cacheStart", agentId, threadId }),
    isStopping: () => stopping,
    rotatesSession: () => rotates,
    loadSession: (agentId, client: any, threadId) => {
      const n = ++counts.load;
      log.push({ h: "load", n, agentId, threadId, client: client.name });
      if (modes.load === "ok") return Effect.succeed(true);
      if (modes.load === "false") return Effect.succeed(false);
      if (modes.load === "fail") return Effect.fail({ cause: "load failed" } as any);
      return waitFor("load", n) as any;
    },
    rotateSession: (agentId, client: any, threadId) => {
      const n = ++counts.rotate;
      log.push({ h: "rotate", n, agentId, threadId, client: client.name });
      if (modes.rotate === "ok") {
        const next = `${threadId}-r${n}`;
        knownThreads.add(next);
        ownerOf.set(next, agentId);
        return Effect.succeed(next);
      }
      if (modes.rotate === "null") return Effect.succeed(null);
      if (modes.rotate === "fail") return Effect.fail({ cause: "rotate failed" } as any);
      return waitFor("rotate", n, agentId) as any;
    },
  });

  const idAlias = new Map<string, string>();
  const alias = (id: string) => {
    if (!idAlias.has(id)) idAlias.set(id, `c${idAlias.size + 1}`);
    return idAlias.get(id)!;
  };
  const queries = () => {
    const threads: Record<string, any> = {};
    for (const threadId of [...knownThreads].sort()) {
      const agentId = ownerOf.get(threadId) ?? "a1";
      const snap = cc.threadSnapshot([{ id: agentId, threadId }])[0];
      threads[threadId] = {
        agentId,
        requested: cc.requested(threadId),
        turns: TURNS.map((t) => cc.isCompactionTurn(threadId, t)),
        percent: cc.usedPercent(threadId),
        snap: snap ? { usage: snap.usage, compaction: snap.compaction ? { ...snap.compaction, id: alias(snap.compaction.id) } : null } : null,
      };
    }
    const byAgent: Record<string, any> = {};
    for (const a of agents) byAgent[a.id] = { held: [...cc.heldThreads(a.id)].sort(), mayDrain: cc.mayDrain(a.id) };
    const own = [...timers.values()].filter((t) => !t.cache).map((t) => t.due - nowMs).sort((x, y) => x - y);
    const cacheDues = [...timers.values()].filter((t) => t.cache).map((t) => t.due - nowMs);
    return { threads, agents: byAgent, timers: own, cache: cacheDues.length ? Math.min(...cacheDues) : null };
  };

  const forks: { n: number; fiber: any; done: boolean }[] = [];
  const ops: any[] = [];
  const first = { now: nowMs, queries: queries() };
  let lastQueries = JSON.stringify(first.queries);
  const threadChoices = () => [...knownThreads];
  // scripted prefixes that reach the deep states (reserve, request, claim, retry, deadline, stop, cache expiry) at once
  const queue: any[] = [];
  const capable = agentDefs.find((d) => ["events", "request", "handoff"].includes(clientOf.get(d.id).contextCompaction));
  const flow = r();
  if (capable && flow < 0.55) {
    const t = capable.threads[0]!;
    queue.push({ kind: "updateBudget", threadId: t, used: 150_000, window: 200_000 });
    queue.push({ kind: "reserve", threadId: t, manual: false, turnId: "u1" });
    queue.push({ kind: "request", threadId: t });
    queue.push({ kind: "claimTurn", threadId: t, turnId: "u1" });
    if (flow < 0.3) queue.push({ kind: "providerRetried", threadId: t, turnId: "u1" });
    queue.push({ kind: "advance", threadId: t, by: pick(r, [31_000, 130_000, 1_300_000, 1_300_000]) });
    queue.push({ kind: "advance", threadId: t, by: 40_000 });
  } else if (capable && flow < 0.8) {
    const t = capable.threads[0]!;
    queue.push({ kind: "observeUsage", threadId: t, used: 300_000, window: 400_000 });
    queue.push({ kind: "threadIdle", threadId: t });
    queue.push({ kind: "advance", threadId: t, by: pick(r, [6_000, 31_000, 7_200_000, 7_200_000]) });
  }
  for (let n = 0; n < OPS; n++) {
    const forced = queue.shift();
    const threadId = forced?.threadId ?? pick(r, threadChoices());
    const requestedNow = cc.requested(threadId);
    const turnNow = TURNS.some((t) => cc.isCompactionTurn(threadId, t));
    const hasPending = pending.some((p) => !p.done);
    const hasFork = forks.some((f) => !f.done);
    const kind = forced?.kind ?? weighted(r, [
      ["updateBudget", requestedNow ? 3 : 12], ["observeUsage", 5], ["observeCompaction", 2], ["abandonCompaction", 1], ["beginTurn", 2],
      ["threadIdle", cacheTtl !== null ? 8 : 3], ["retrying", 2], ["expectInput", 2], ["repeatsCompaction", 2], ["reserve", requestedNow ? 1 : 12], ["dropReservation", 1],
      ["request", requestedNow && !turnNow ? 16 : 3], ["interruptRequest", hasFork ? 2 : 0], ["claimTurn", requestedNow ? 9 : 2], ["providerRetried", turnNow ? 6 : 2],
      ["markCompacted", 2], ["finish", turnNow ? 8 : requestedNow ? 4 : 1], ["forgetThread", 1], ["endThread", 1], ["forgetAgent", 0.7],
      ["holdForRefusal", 4], ["threadTurnEnded", 3], ["clientEnded", 1.5], ["dispose", 0.3], ["advance", turnNow ? 14 : 8],
      ["resolve", hasPending ? 14 : 0], ["setModes", 0.6], ["stopping", 0.8], ["ready", 0.3],
    ] as const);
    const agentId = ownerOf.get(threadId) ?? "a1";
    const client = clientOf.get(agentId);
    const turnId = forced?.turnId ?? pick(r, TURNS);
    let op: any = { op: kind };
    let ret: any = null;
    log = [];
    const before = nowMs;
    const used = forced?.used ?? pick(r, [20_000, 60_000, 90_000, 135_000, 150_000, 150_000, 180_000, 199_000, 260_000, 250_000, 400_000]);
    const window = forced?.window ?? pick(r, [200_000, 200_000, 200_000, 100_000, 300_000]);
    switch (kind) {
      case "updateBudget": {
        const params = forced ? { tokenUsage: { last: { totalTokens: used }, modelContextWindow: window } } : r() < 0.08 ? null : r() < 0.06 ? { tokenUsage: { last: { totalTokens: "x" }, modelContextWindow: window } } : { tokenUsage: { last: { totalTokens: used }, modelContextWindow: r() < 0.05 ? 0 : window } };
        op = { op: kind, threadId, agentId: r() < 0.7 ? agentId : null, params };
        Effect.runSync(cc.updateBudget(threadId, params, op.agentId ?? undefined));
        break;
      }
      case "observeUsage": {
        const cats = r() < 0.2 ? [{ category: "tools", tokens: 5 }] : undefined;
        op = { op: kind, threadId, used: !forced && r() < 0.06 ? -1 : used, window: !forced && r() < 0.06 ? 0 : window, nativeManaged: r() < 0.3, autoCompactAt: r() < 0.5 ? null : 150_000, estimated: r() < 0.2, categories: cats ?? null };
        Effect.runSync(cc.observeUsage(threadId, op.used, op.window, op.nativeManaged, op.autoCompactAt, op.estimated, cats));
        break;
      }
      case "observeCompaction": {
        op = { op: kind, threadId, status: pick(r, ["running", "completed", "failed"] as const), comparison: pick(r, ["context", "context", "none"] as const) };
        Effect.runSync(cc.observeCompaction(threadId, op.status, op.comparison));
        break;
      }
      case "abandonCompaction":
        Effect.runSync(cc.abandonCompaction(threadId));
        op = { op: kind, threadId };
        break;
      case "beginTurn":
        Effect.runSync(cc.beginTurn(threadId));
        op = { op: kind, threadId };
        break;
      case "threadIdle":
        cc.threadIdle(agentId, threadId, client);
        op = { op: kind, agentId, threadId };
        break;
      case "retrying":
        ret = Effect.runSync(cc.retrying(threadId));
        op = { op: kind, threadId };
        break;
      case "expectInput":
        op = { op: kind, threadId, characters: pick(r, [100, 40_000, 400_000, 900_000]) };
        Effect.runSync(cc.expectInput(threadId, op.characters));
        break;
      case "repeatsCompaction":
        ret = Effect.runSync(cc.repeatsCompaction(threadId));
        op = { op: kind, threadId };
        break;
      case "reserve": {
        op = { op: kind, agentId, threadId, manual: forced?.manual ?? r() < 0.6, turnId: forced ? forced.turnId : r() < 0.5 ? null : turnId, reason: !forced && r() < 0.2 ? "cacheExpiry" : null };
        ret = Effect.runSync(cc.reserve(agentId, threadId, op.manual, op.turnId, op.reason ?? undefined));
        break;
      }
      case "dropReservation":
        op = { op: kind, agentId, threadId, turnId };
        Effect.runSync(cc.dropReservation(agentId, threadId, turnId));
        break;
      case "request": {
        const index = forks.length;
        op = { op: kind, agentId, threadId, index };
        forks.push({ n: index, fiber: Effect.runFork(cc.request(agentId, threadId)), done: false });
        break;
      }
      case "interruptRequest": {
        const live = forks.filter((f) => !f.done);
        if (live.length === 0) { op = null; break; }
        const f = pick(r, live);
        f.done = true;
        op = { op: kind, index: f.n };
        Effect.runFork(Fiber.interrupt(f.fiber));
        break;
      }
      case "claimTurn":
        op = { op: kind, agentId, threadId, turnId };
        ret = Effect.runSync(cc.claimTurn(agentId, threadId, turnId));
        break;
      case "providerRetried":
        op = { op: kind, agentId, threadId, turnId };
        ret = cc.providerRetried(agentId, threadId, turnId);
        break;
      case "markCompacted":
        Effect.runSync(cc.markCompacted(threadId));
        op = { op: kind, threadId };
        break;
      case "finish":
        op = { op: kind, agentId, threadId, status: pick(r, ["completed", "completed", "failed"] as const) };
        Effect.runSync(cc.finish(agentId, threadId, op.status));
        break;
      case "forgetThread":
        Effect.runSync(cc.forgetThread(threadId));
        op = { op: kind, threadId };
        break;
      case "endThread":
        Effect.runSync(cc.endThread(threadId));
        op = { op: kind, threadId };
        break;
      case "forgetAgent":
        Effect.runSync(cc.forgetAgent(agentId));
        op = { op: kind, agentId };
        break;
      case "holdForRefusal":
        cc.holdForRefusal(agentId, threadId, client);
        op = { op: kind, agentId, threadId };
        break;
      case "threadTurnEnded":
        cc.threadTurnEnded(threadId);
        op = { op: kind, threadId };
        break;
      case "clientEnded":
        op = { op: kind, client: client.name };
        Effect.runSync(cc.clientEnded(client));
        break;
      case "dispose":
        Effect.runSync(cc.dispose());
        op = { op: kind };
        break;
      case "advance": {
        const by = forced?.by ?? (turnNow ? pick(r, [250, 5000, 31_000, 120_000, 1_200_000, 1_200_000]) : pick(r, [100, 250, 250, 5000, 30_000, 31_000, 120_000, 300_000, 1_200_000, 3_000_000, 7_200_000, 7_200_000]));
        op = { op: kind, to: nowMs + by };
        await advanceTo(op.to);
        break;
      }
      case "resolve": {
        const open = pending.filter((p) => !p.done);
        if (open.length === 0) { op = null; break; }
        const p = pick(r, open);
        const fail = r() < 0.3;
        let value: any = {};
        if (p.kind === "load") value = r() < 0.8;
        if (p.kind === "rotate") value = r() < 0.7 ? `rot-${p.n}` : null;
        op = { op: kind, kind: p.kind, n: p.n, fail, value };
        if (fail) p.reject(`${p.kind} failed`);
        else {
          p.resolve(value);
          if (p.kind === "rotate" && value && p.agentId) (knownThreads.add(value), ownerOf.set(value, p.agentId));
        }
        break;
      }
      case "setModes": {
        modes.load = pick(r, ["ok", "false", "fail", "pending"] as const);
        modes.req = pick(r, ["ok", "fail", "pending"] as const);
        modes.interrupt = pick(r, ["ok", "fail", "pending"] as const);
        modes.rotate = pick(r, ["ok", "null", "fail", "pending"] as const);
        op = { op: kind, modes: { ...modes } };
        break;
      }
      case "stopping":
        stopping = r() < 0.5;
        op = { op: kind, stopping };
        break;
      case "ready":
        ready = r() < 0.7;
        op = { op: kind, ready };
        break;
    }
    if (op === null) { n--; continue; }
    await flush();
    for (const entry of log) {
      bump(`h:${entry.h}`);
      if (entry.h === "emit") bump(`emit:${entry.code}`);
      if (entry.h === "req") bump(`req:${entry.method}`);
    }
    bump(`op:${op.op}`);
    if (ret === true) bump(`ret-true:${op.op}`);
    const q = queries();
    const qText = JSON.stringify(q);
    ops.push({ ...op, before, ret, after: nowMs, log, ...(qText === lastQueries ? {} : { queries: q }) });
    lastQueries = qText;
  }
  traces.push({
    seed,
    options: { timeoutMs: timeoutMs ?? null, cacheExpiryDelayMs: cacheDelay ?? null },
    config: {
      rotates,
      modes: initialModes,
      cacheTtl,
      clients: agents.map((a) => {
        const c = clientOf.get(a.id);
        return { agentId: a.id, name: c.name, provider: c.provider, mode: c.contextCompaction ?? null, compactsOnDemand: c.compactsOnDemand ?? null };
      }),
      threads: Object.fromEntries(agentDefs.flatMap((d) => d.threads.map((t) => [t, d.id]))),
    },
    first,
    ops,
  });
}

writeFileSync(join(out, "compaction.json"), JSON.stringify({ start: START, traces }));
console.log("wrote compaction.json", traces.length, "traces", traces.reduce((n, t) => n + t.ops.length, 0), "ops");
console.log(JSON.stringify(Object.fromEntries(Object.entries(coverage).sort()), null, 0));
