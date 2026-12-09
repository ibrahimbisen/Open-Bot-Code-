// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/routine-scheduler.json: the REAL RoutineScheduler.processDue, reconcileDelivery, resumePendingRuns,
// stopRun (with interruptRuns), create and update (and the enqueueRun / conversation event code they call)
// on a real SQLite database, with fake mailbox / conversation / hooks. Every call that the Rust port sees through its
// storage and hook traits is logged with its result (the Rust replay feeds those results back and compares calls).
// Run from the repo root:  bun crates/runtime/tools/record-routine-scheduler.ts
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { collapseMissedOccurrences } from "@codebot/team-client/routine-schedule";
import { Effect } from "effect";
import { sourceText } from "@codebot/i18n/source";
import { AgentRoutineStore } from "../../../src/backend/agent-routine-store";
import { RoutineScheduler } from "../../../src/backend/agent/routine-scheduler";
import { CodeBotDatabase } from "../../../src/backend/codebot-database";
import { restartActivityGeneration } from "../../../src/backend/restart-activity";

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
const pick = <T>(r: () => number, l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;

const T0 = Date.UTC(2026, 2, 1, 0, 0, 0);
const root = mkdtempSync(join(tmpdir(), "routine-scheduler-"));
const db = new CodeBotDatabase(join(root, "codebot.db"));
await Effect.runPromise(db.initialize() as never);
db.connection.exec("PRAGMA foreign_keys = OFF");
const store = new AgentRoutineStore(db);

// ---- logging wrappers on the real store methods (the Rust storage trait) ----
let log: any[] = [];
let failAt: { method: string; index: number } | null = null;
const counts = new Map<string, number>();
let quiet = 0;
const proto: any = AgentRoutineStore.prototype;
const LOGGED = ["due", "get", "getRecord", "createRun", "completeTrigger", "advanceTrigger", "skipOccurrences", "activeRuns", "updateRunStatus", "attachDelivery", "listRuns", "runForDelivery", "pendingRuns", "create", "update"];
for (const name of LOGGED) {
  const original = proto[name] ?? Object.getPrototypeOf(proto)[name];
  proto[name] = function (...args: any[]) {
    if (quiet > 0) return original.apply(this, args);
    const index = counts.get(name) ?? 0;
    counts.set(name, index + 1);
    const entry: any = { k: name, args: JSON.parse(JSON.stringify(args, (_k, v) => (v instanceof Set ? [...v].sort() : v))) };
    log.push(entry);
    if (failAt && failAt.method === name && failAt.index === index) {
      entry.threw = "injected";
      throw new Error("injected");
    }
    try {
      const ret = original.apply(this, args);
      entry.ret = ret === undefined ? null : JSON.parse(JSON.stringify(ret));
      return ret;
    } catch (e) {
      entry.threw = (e as Error).message;
      throw e;
    }
  };
}


const SCHEDULES = [
  () => ({ kind: "hourly", minute: 0 }),
  (r: () => number) => ({ kind: "hourly", minute: Math.floor(r() * 60) }),
  (r: () => number) => ({ kind: "daily", time: `${String(Math.floor(r() * 24)).padStart(2, "0")}:${pick(r, ["00", "30"])}` }),
  () => ({ kind: "weekdays", time: "09:00" }),
  (r: () => number) => ({ kind: "weekly", weekday: Math.floor(r() * 7), time: "08:15" }),
  (r: () => number) => ({ kind: "interval", amount: pick(r, [5, 15, 90]), unit: pick(r, ["minutes", "minutes", "hours"]), anchorAt: new Date(T0).toISOString() }),
  (r: () => number) => ({ kind: "once", date: `2026-03-0${1 + Math.floor(r() * 3)}`, time: `${String(1 + Math.floor(r() * 22)).padStart(2, "0")}:00` }),
];

function snapshotOf(r: () => number, agentId: string, threadId: string) {
  return {
    agentId,
    threadId,
    activeTurnId: r() < 0.3 ? "turnX" : null,
    revision: Math.floor(r() * 50),
    messages: Array.from({ length: Math.floor(r() * 3) }, (_, i) => ({ id: `p${i}`, author: pick(r, ["user", "assistant"]), createdAt: new Date(T0 + Math.floor(r() * 5) * 1000).toISOString(), ...(r() < 0.5 ? { turnId: "tX" } : {}) })),
  };
}

type Cfg = { mode: string; excluded: string[]; limited: string[]; activeAfter: number | null; knownAgents: string[]; waitScenario: string; failWrite: string | null };

// One scheduler on the shared database with fakes that log every call the Rust ports see.
function build(seed: number, r: () => number, cfg: Cfg) {
  let deliveries = 0;
  let revision = 100;
  const deliveryInfo: Record<string, { status: string; turnId: string | null }> = {};
  const known = new Set(cfg.knownAgents);
  const add = (entry: any) => {
    log.push(entry);
    return entry;
  };
  const guarded = (entry: any, f: () => any) => {
    try {
      const ret = f();
      if (ret !== undefined) entry.ret = ret === undefined ? null : JSON.parse(JSON.stringify(ret));
      return ret;
    } catch (e) {
      entry.threw = (e as Error).message;
      throw e;
    }
  };
  const hooks: any = {
    emit: (event: any) => {
      if (event.type === "routines-changed") log.push({ k: "changed", agentId: event.agentId });
    },
    emitError: (code: string, error: any, agentId?: string) => log.push({ k: "error", code, message: error instanceof Error ? error.message : String(error), agentId: agentId ?? null }),
    emitQueue: (agentId: string) => log.push({ k: "emitQueue", agentId }),
    scheduleDrain: (agentId: string) => log.push({ k: "scheduleDrain", agentId }),
    syncMailboxMessages: (snapshot: any) => {
      const e = add({ k: "sync", snapshot: JSON.parse(JSON.stringify(snapshot)) });
      guarded(e, () => {
        if (cfg.waitScenario === "sync-fail") throw new Error("sync failed");
      });
    },
    listAgents: () => [],
    excludedAgents: () => new Set(cfg.excluded),
    isRunning: () => true,
    usageLimited: (agentId: string) => {
      const v = cfg.limited.includes(agentId);
      log.push({ k: "usageLimited", agentId, ret: v });
      return v;
    },
    routineThread: (agentId: string, routineId: string, name: string) => {
      const ret = cfg.waitScenario === "thread" ? { taskId: "task-routine", threadId: "thread-routine" } : null;
      log.push({ k: "routineThread", agentId, routineName: name, ret });
      return ret;
    },
    waitThread: (agentId: string, taskId: string) => {
      const ret = cfg.waitScenario === "no-side-thread" ? null : { taskId, threadId: `th-${taskId}` };
      log.push({ k: "waitThread", agentId, taskId, ret });
      return ret;
    },
    interrupt: (agentId: string, turnId: string) => {
      const entry: any = add({ k: "interrupt", agentId, turnId });
      return Effect.suspend(() => {
        if (cfg.mode === "interrupt-fail") {
          entry.threw = "interrupt failed";
          return Effect.fail({ cause: new Error("interrupt failed") });
        }
        return Effect.void;
      });
    },
    awaitDrain: (agentId: string) => {
      const exists = cfg.mode !== "no-drain";
      log.push({ k: "awaitDrain", agentId, ret: exists });
      return exists ? Effect.void : undefined;
    },
    queueHold: () => null,
    routineDeleted: () => Effect.void,
  };
  const mailbox: any = {
    getDelivery: (id: string) => {
      const info = deliveryInfo[id] ?? (id.startsWith("del-") ? { status: "queued", turnId: null } : undefined);
      log.push({ k: "delivery", id, ret: info ?? null });
      return info ? { delivery: { ...info } } : null;
    },
    nextQueued: (agentId: string) => {
      const ret = cfg.waitScenario === "queued";
      log.push({ k: "nextQueued", agentId, ret });
      return ret ? {} : undefined;
    },
    prepareDelivery: (ids: string[]) => {
      log.push({ k: "prepare", ids });
      if (cfg.mode === "prepare-fail") throw new Error("prepare failed");
      return () => {
        if (cfg.mode === "validate-fail") throw new Error("validate failed");
      };
    },
    enqueue: (input: any) => {
      const entry = add({ k: "enqueue", input });
      if (cfg.mode === "deliver-fail" || (cfg.waitScenario === "wake-enqueue-fail" && input.idempotencyKey.startsWith("routine-wait:"))) return Effect.fail({ cause: new Error("enqueue failed") });
      if (cfg.mode === "ok" && r() < 0.2) {
        quiet += 1;
        try {
          store.updateRunStatus(input.sender.runId, "cancelled");
        } finally {
          quiet -= 1;
        }
      }
      const id = `del-${seed}-${++deliveries}`;
      entry.ret = id;
      return Effect.succeed({ deliveries: [{ id }] });
    },
    cancelNow: (agentId: string, id: string) => log.push({ k: "cancelNow", agentId, id }),
    taskIdForDelivery: () => null,
    findDeliveriesByTurn: () => [],
  };
  const dbProxy = new Proxy(db as any, {
    get: (t, p) => {
      if (p === "appendConversationMessage" || p === "persistConversationChanges")
        return (input: any) => {
          const entry = add({ k: p === "appendConversationMessage" ? "appendMessage" : "persist", input: JSON.parse(JSON.stringify(input)) });
          return guarded(entry, () => {
            if (cfg.failWrite === p) throw new Error("write failed");
            return ++revision;
          });
        };
      return typeof t[p] === "function" ? t[p].bind(t) : t[p];
    },
  });
  const conversation: any = {
    requireKnownAgent: (id: string) => {
      const ret = !id.startsWith("agentUnknown");
      log.push({ k: "agentKnown", id, ret });
      if (!ret) throw new Error(sourceText("error.agent.unknown" as never, { id } as never));
      return { id };
    },
    hasRoutineSession: (agentId: string) => {
      const ret = cfg.waitScenario === "routine-session";
      log.push({ k: "hasRoutineSession", agentId, ret });
      return ret;
    },
    ensureSnapshot: (agentId: string, threadId: string | null) => {
      const snapshot = snapshotOf(r, agentId, threadId ?? "none");
      const e = add({ k: "ensureSnapshot", agentId, threadId, ret: JSON.parse(JSON.stringify(snapshot)) });
      return snapshot;
    },
    emitConversation: (snapshot: any, eventType?: string, detail?: any) => {
      log.push({ k: "emitConversation", snapshot: JSON.parse(JSON.stringify(snapshot)), event: eventType ? [eventType, detail] : null });
    },
    withConversationTransaction: (agentId: string, fn: any) => transaction(agentId, null, fn),
    withThreadTransaction: (agentId: string, threadId: string, fn: any) => transaction(agentId, threadId, fn),
  };
  function transaction(agentId: string, side: string | null, fn: any) {
    const threadId = side ?? `tx-thread-${agentId}`;
    const snapshot = snapshotOf(r, agentId, threadId);
    add({ k: "beginTx", agentId, side, ret: { threadId, snapshot: JSON.parse(JSON.stringify(snapshot)) } });
    try {
      const outcome = fn({ threadId, snapshot });
      log.push({ k: "endTx", ok: true });
      return outcome.result;
    } catch (e) {
      log.push({ k: "endTx", ok: false });
      throw e;
    }
  }
  const waits: any = {
    sideThreadOfWait: (agentId: string, waitId: string) => {
      const ret = cfg.waitScenario === "no-side-thread" || cfg.waitScenario === "wait-chat" ? (cfg.waitScenario === "wait-chat" ? "task-wait" : null) : "task-wait";
      log.push({ k: "sideThread", agentId, waitId, ret });
      return ret;
    },
    wakeForRun: (run: any, deliveryId: string, waitId: string | null, taskId: string | null) => {
      const entry = add({ k: "wakeForRun", run: JSON.parse(JSON.stringify(run)), deliveryId, waitId, taskId });
      const map = new Map<string | null, string[]>();
      if (cfg.waitScenario === "wake") {
        map.set(null, ["w1", "w2"]);
        map.set("task-a", ["w3"]);
      } else if (cfg.waitScenario === "no-side-thread" || cfg.waitScenario === "wake-enqueue-fail" || cfg.waitScenario === "sync-fail") {
        map.set("task-a", ["w3"]);
        map.set(null, ["w4"]);
      }
      entry.ret = [...map.entries()];
      return map;
    },
    markWoken: (agentId: string, ids: string[], wokenIn: string) => {
      log.push({ k: "markWoken", agentId, ids: [...ids], wokenIn });
    },
  };
  const scheduler = new RoutineScheduler({
    store: {
      database: dbProxy,
      getOrCreate: (id: string) => Effect.succeed({ id, threadId: cfg.waitScenario === "no-thread-id" ? null : `t-${id}` }),
      activeProviderSession: (agentId: string) => {
        const ret = cfg.waitScenario === "provider-session";
        log.push({ k: "activeProviderSession", agentId, ret });
        return ret ? {} : null;
      },
    } as never,
    mailbox,
    conversation,
    hooks,
    timer: { arm() { log.push({ k: "arm" }); } } as never,
    waits,
    timezone: () => "UTC",
  });
  return { scheduler, deliveryInfo, known };
}

const scenarios: any[] = [];
let activeCalls = 0;
function setupRoutines(r: () => number, tag: string, agents = ["agentA", "agentB", "agentC"]) {
  const routines: any[] = [];
  const count = 1 + Math.floor(r() * 3);
  for (let i = 0; i < count; i++) {
    const agentId = pick(r, agents);
    const schedule = (pick(r, SCHEDULES) as any)(r);
    const input: any = { agentId, name: `${tag}-r${i}`, instruction: `do ${i}`, active: true, timezone: pick(r, ["UTC", "America/New_York", "Asia/Tokyo"]), schedule, limitPolicy: pick(r, ["skip", "wait", "wait"]) };
    if (r() < 0.5) input.runIn = "thread";
    try {
      routines.push(store.create(input, new Date(T0)));
    } catch {
      /* invalid combination (for example a once in the past); skip */
    }
  }
  return routines;
}
const effectRun = async (effect: any) => {
  const outcome: any = await Effect.runPromise(Effect.catch(effect, (failure: any) => Effect.succeed({ __failed: failure.cause })) as never);
  if (outcome && outcome.__failed !== undefined) throw outcome.__failed instanceof Error ? outcome.__failed : new Error(String(outcome.__failed));
  return outcome;
};
const run = async (scenario: any, f: () => Promise<any> | any) => {
  try {
    const ret = await f();
    log.push({ k: "result", ret: ret === undefined ? null : JSON.parse(JSON.stringify(ret)) });
  } catch (e) {
    log.push({ k: "result", threw: (e as Error).message });
  }
};
const WAITS = ["none", "wake", "wake", "no-side-thread", "wake-enqueue-fail", "sync-fail", "thread", "thread", "thread", "no-thread-id", "queued"];
const base = (r: () => number, over: Partial<Cfg> = {}): Cfg => ({ mode: "ok", excluded: [], limited: [], activeAfter: null, knownAgents: ["agentA", "agentB", "agentC"], waitScenario: pick(r, WAITS), failWrite: null, ...over });

// ---- processDue ----
for (let seed = 1; seed <= 30; seed++) {
  const r = rng(seed * 41);
  failAt = null;
  const routines = setupRoutines(r, `s${seed}`);
  if (!routines.length) continue;
  const deliveryStatusSetup: Record<string, string> = {};
  for (const routine of routines) {
    if (r() < 0.35) {
      const created = store.createRun(routine, routine.trigger.id, "scheduled", routine.trigger.nextRunAt);
      const id = `live-${routine.id.slice(0, 8)}`;
      store.attachDelivery(created.id, id);
      deliveryStatusSetup[id] = pick(r, ["queued", "starting", "running", "succeeded", "failed"]);
    }
  }
  const now = T0 + Math.floor(r() * pick(r, [3600_000, 86_400_000, 3 * 86_400_000]));
  const cfg = base(r, {
    excluded: r() < 0.25 ? [pick(r, ["agentA", "agentB"])] : [],
    limited: r() < 0.4 ? [pick(r, ["agentA", "agentB", "agentC"])] : [],
    mode: pick(r, ["ok", "ok", "deliver-fail", "validate-fail", "prepare-fail"]),
    activeAfter: r() < 0.2 ? Math.floor(r() * 3) : null,
  });
  failAt = r() < 0.15 ? { method: pick(r, ["due", "get", "createRun", "advanceTrigger", "activeRuns", "attachDelivery", "getRecord"]), index: Math.floor(r() * 2) } : null;
  counts.clear();
  log = [];
  activeCalls = 0;
  const restartBefore = restartActivityGeneration();
  const h = build(seed, r, cfg);
  for (const [id, status] of Object.entries(deliveryStatusSetup)) h.deliveryInfo[id] = { status, turnId: null };
  await Effect.runPromise(
    h.scheduler.processDue(new Date(now), () => {
      const ok = cfg.activeAfter === null || activeCalls < cfg.activeAfter;
      activeCalls += 1;
      log.push({ k: "active", ret: ok });
      return ok;
    }) as never,
  );
  const done = log;
  log = [];
  const collapses: any[] = [];
  for (const entry of done.filter((e) => e.k === "get" && e.ret)) {
    const t = entry.ret.trigger;
    if (t.schedule.kind === "once") continue;
    try {
      const c = collapseMissedOccurrences(t.schedule, entry.ret.timezone, new Date(t.nextRunAt), new Date(now));
      collapses.push({ schedule: t.schedule, timezone: entry.ret.timezone, from: t.nextRunAt, scheduledFor: c.scheduledFor.toISOString(), nextRunAt: c.nextRunAt.toISOString() });
    } catch (e) {
      collapses.push({ schedule: t.schedule, timezone: entry.ret.timezone, from: t.nextRunAt, error: (e as Error).message });
    }
  }
  scenarios.push({ op: "processDue", now, cfg, failAt, restarts: restartActivityGeneration() - restartBefore, collapses, log: done });
}
failAt = null;

// ---- reconcileDelivery ----
const DELIVERY_STATUSES = ["queued", "starting", "running", "completed", "failed", "interrupted", "cancelled"];
for (let seed = 1; seed <= 50; seed++) {
  const r = rng(seed * 53);
  const routines = setupRoutines(r, `c${seed}`, [`ag-c${seed}`]);
  const routine = routines[0];
  if (!routine) continue;
  const created = store.createRun(routine, routine.trigger.id, "scheduled", routine.trigger.nextRunAt);
  const deliveryId = `rd-${seed}`;
  store.attachDelivery(created.id, deliveryId);
  const start = pick(r, ["queued", "running", "needs-attention", "failed", "succeeded", "cancelled", "interrupted"]);
  if (start !== "queued") store.updateRunStatus(created.id, start as never, start === "failed" ? pick(r, ["old error", null]) : null);
  const delivery = {
    id: r() < 0.9 ? deliveryId : "unknown-delivery",
    sender: { kind: pick(r, ["routine", "routine", "routine", "user"]) },
    status: pick(r, DELIVERY_STATUSES),
    error: pick(r, [null, null, "boom", "  ", "", "old error"]),
  };
  const cfg = base(r, { waitScenario: "none" });
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => h.scheduler.reconcileDelivery(delivery as never));
  scenarios.push({ op: "reconcile", cfg, delivery, log });
  log = [];
}

// ---- resumePendingRuns ----
for (let seed = 1; seed <= 20; seed++) {
  const r = rng(seed * 59);
  const routines = setupRoutines(r, `p${seed}`, [`ag-p${seed}`]);
  if (!routines.length) continue;
  for (const routine of routines) if (r() < 0.8) store.createRun(routine, routine.trigger.id, "scheduled", routine.trigger.nextRunAt);
  const cfg = base(r, { mode: pick(r, ["ok", "ok", "deliver-fail", "prepare-fail"]), limited: r() < 0.3 ? ["agentA", "agentB"] : [] });
  failAt = r() < 0.15 ? { method: pick(r, ["pendingRuns", "getRecord"]), index: 0 } : null;
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => effectRun(h.scheduler.resumePendingRuns()));
  scenarios.push({ op: "resume", cfg, failAt, log });
  log = [];
  failAt = null;
}

// ---- stopRun (interruptRuns) ----
for (let seed = 1; seed <= 70; seed++) {
  const r = rng(seed * 61);
  const routines = setupRoutines(r, `x${seed}`, [`ag-x${seed}`]);
  const routine = routines[0];
  if (!routine) continue;
  const created = store.createRun(routine, routine.trigger.id, "scheduled", routine.trigger.nextRunAt);
  const withDelivery = r() < 0.85;
  const deliveryId = `sd-${seed}`;
  if (withDelivery) store.attachDelivery(created.id, deliveryId);
  const cfg = base(r, { mode: pick(r, ["ok", "interrupt-fail", "no-drain", "ok"]), waitScenario: pick(r, ["queued", "routine-session", "provider-session", "provider-session", "none"]) });
  const h = build(seed, r, cfg);
  if (withDelivery) h.deliveryInfo[deliveryId] = { status: pick(r, ["queued", "starting", "starting", "running", "running", "running", "completed", "cancelled"]), turnId: r() < 0.6 ? `turn-${seed}` : null };
  const input = { agentId: routine.agentId, routineId: routine.id, runId: r() < 0.9 ? created.id : "other-run" };
  failAt = r() < 0.1 ? { method: pick(r, ["updateRunStatus", "activeRuns"]), index: 0 } : null;
  counts.clear();
  log = [];
  await run(null, () => effectRun(h.scheduler.stopRun(input)));
  scenarios.push({ op: "stop", cfg, input, failAt, log });
  log = [];
  failAt = null;
}

// ---- create / update ----
for (let seed = 1; seed <= 45; seed++) {
  const r = rng(seed * 67);
  const update = r() < 0.4;
  const agentId = r() < 0.2 ? "agentUnknown" : `ag-n${seed}`;
  const schedule = (pick(r, SCHEDULES) as any)(r);
  let input: any;
  if (update) {
    const existing = store.create({ agentId, name: `u${seed}-old`, instruction: "old", active: true, timezone: "UTC", schedule: { kind: "daily", time: "10:00" }, limitPolicy: "wait" }, new Date(T0));
    input = { agentId, routineId: existing.id, ...(r() < 0.6 ? { name: `u${seed}-new` } : {}), ...(r() < 0.5 ? { instruction: "new text" } : {}), ...(r() < 0.3 ? { active: false } : {}), ...(r() < 0.3 ? { schedule } : {}) };
  } else {
    input = { agentId, name: `n${seed}`, instruction: "do it", active: true, timezone: pick(r, ["UTC", "Asia/Tokyo"]), schedule, limitPolicy: pick(r, ["skip", "wait"]) };
    if (r() < 0.2) input.name = pick(r, ["", "x".repeat(300)]);
  }
  const options: any = {};
  if (r() < 0.25) options.recordConversationEvent = false;
  if (r() < 0.4) options.turnId = `turn-${seed}`;
  if (r() < 0.2) options.sideThreadId = `side-${seed}`;
  const cfg = base(r, { waitScenario: "none", knownAgents: ["agentA", "agentB"], failWrite: r() < 0.12 ? "persistConversationChanges" : null });
  failAt = r() < 0.08 ? { method: update ? "update" : "create", index: 0 } : null;
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => (update ? h.scheduler.update(input, options) : h.scheduler.create(input, options)));
  scenarios.push({ op: update ? "update" : "create", cfg, input, options, failAt, log });
  log = [];
  failAt = null;
}

db.close();
rmSync(root, { recursive: true, force: true });
// Stable ids: UUIDs become u1, u2, ... in order of appearance across the whole file.
let text = JSON.stringify(scenarios);
const ids = new Map<string, string>();
text = text.replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, (m) => {
  if (!ids.has(m)) ids.set(m, `u${ids.size + 1}`);
  return ids.get(m)!;
});
writeFileSync(join(out, "routine-scheduler.json"), `${text}\n`);
const flat = scenarios.flatMap((s) => s.log);
const count = (k: string) => flat.filter((e) => e.k === k).length;
console.log(JSON.stringify({ scenarios: scenarios.length, byOp: Object.fromEntries(["processDue", "reconcile", "resume", "stop", "create", "update"].map((o) => [o, scenarios.filter((s) => s.op === o).length])), kinds: Object.fromEntries(["createRun", "skipOccurrences", "enqueue", "wakeForRun", "markWoken", "beginTx", "appendMessage", "persist", "interrupt", "awaitDrain", "emitConversation", "error", "result"].map((k) => [k, count(k)])) }));
