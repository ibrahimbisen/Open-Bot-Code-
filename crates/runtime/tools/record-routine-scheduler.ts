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
import { collapseMissedOccurrences, RoutineInputError } from "@codebot/team-client/routine-schedule";
import { routineToolSchedule } from "../../../src/backend/agent/routine-tools";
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
const LOGGED = ["due", "get", "getRecord", "createRun", "completeTrigger", "advanceTrigger", "skipOccurrences", "activeRuns", "updateRunStatus", "attachDelivery", "listRuns", "runForDelivery", "pendingRuns", "create", "update", "saveRecord", "receiveWebhook", "importRuns", "skipMissed", "duplicate", "pauseForAgentsHiddenBeforeWork", "delete", "list", "listRecords"];
for (const name of LOGGED) {
  const original = proto[name] ?? Object.getPrototypeOf(proto)[name];
  proto[name] = function (...args: any[]) {
    if (quiet > 0) return original.apply(this, args);
    const index = counts.get(name) ?? 0;
    counts.set(name, index + 1);
    const entry: any = { k: name, args: JSON.parse(JSON.stringify(name === "updateRunStatus" && args.length === 2 ? [...args, null] : args, (_k, v) => (v instanceof Set ? [...v].sort() : v))) }; // error defaults to null
    log.push(entry);
    if (failAt && failAt.method === name && failAt.index === index) {
      entry.threw = "injected";
      throw new Error("injected");
    }
    // calls the store makes on itself while it runs are not part of the port
    const nested = ["saveRecord", "receiveWebhook", "importRuns", "skipMissed", "duplicate", "delete", "pauseForAgentsHiddenBeforeWork"].includes(name);
    if (nested) quiet += 1;
    try {
      const ret = original.apply(this, args);
      entry.ret = ret === undefined ? null : JSON.parse(JSON.stringify(ret instanceof Map ? [...ret.entries()] : ret));
      return ret;
    } catch (e) {
      entry.threw = (e as Error).message;
      if (e instanceof RoutineInputError) entry.input = true;
      throw e;
    } finally {
      if (nested) quiet -= 1;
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

type Cfg = { hold?: string | null; userTz?: string | null; publicThread?: string | null; taskThread?: string | null; webhook?: boolean; webhookFail?: boolean; hookUrl?: string | null; queuedIds?: Record<string, string[]>; agents?: any[]; failWriteOnce?: boolean; turns?: Record<string, { id: string; kind: string }>; mode: string; excluded: string[]; limited: string[]; activeAfter: number | null; knownAgents: string[]; waitScenario: string; failWrite: string | null };

// One scheduler on the shared database with fakes that log every call the Rust ports see.
function build(seed: number, r: () => number, cfg: Cfg) {
  let deliveries = 0;
  let revision = 100;
  const deliveryInfo: Record<string, { status: string; turnId: string | null; sender?: any }> = {};
  const known = new Set(cfg.knownAgents);
  let writes = 0;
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
      if (event.type === "agents-changed") log.push({ k: "agentsChanged" });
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
    listAgents: () => {
      const ret = cfg.agents ?? [];
      log.push({ k: "listAgents", ret });
      return ret;
    },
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
    queueHold: (agentId: string) => {
      const ret = cfg.hold ?? null;
      log.push({ k: "queueHold", agentId, ret });
      return ret;
    },
    routineDeleted: (agentId: string, routineId: string) => {
      log.push({ k: "routineDeleted", agentId, routineId });
      return Effect.void;
    },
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
    queuedDeliveryIds: (agentId: string) => {
      const ret = cfg.queuedIds?.[agentId] ?? [];
      log.push({ k: "queuedIds", agentId, ret });
      return ret;
    },
    restorePersistedState: () => log.push({ k: "restoreMailbox" }),
    findDeliveriesByTurn: () => (cfg.userTz ? [{ delivery: { id: "user-d", sender: { kind: "user" } } }] : []),
    findDeliveryByTurn: (turnId: string) => {
      const found = cfg.turns?.[turnId];
      log.push({ k: "deliveryByTurn", turnId, ret: found ?? null });
      return found ? { delivery: { id: found.id, sender: { kind: found.kind } } } : undefined;
    },
    taskIdForDelivery: () => null,
    findDeliveriesByTurn: () => [],
  };
  const dbProxy = new Proxy(db as any, {
    get: (t, p) => {
      if (p === "appendConversationMessage" || p === "persistConversationChanges")
        return (input: any) => {
          writes += 1;
          const entry = add({ k: p === "appendConversationMessage" ? "appendMessage" : "persist", input: JSON.parse(JSON.stringify(input)) });
          return guarded(entry, () => {
            if (cfg.failWrite === p && (!cfg.failWriteOnce || writes === 1)) throw new Error("write failed");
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
    publicThreadId: (agentId: string, threadId: string) => {
      const ret = cfg.publicThread ?? threadId;
      log.push({ k: "publicThread", agentId, threadId, ret });
      return ret;
    },
    isTaskThread: (threadId: string) => {
      const ret = cfg.taskThread === threadId;
      log.push({ k: "isTaskThread", threadId, ret });
      return ret;
    },
    withConversationTransaction: (agentId: string, fn: any, onRollback?: () => void) => transaction(agentId, null, fn, onRollback),
    withThreadTransaction: (agentId: string, threadId: string, fn: any) => transaction(agentId, threadId, fn),
  };
  function transaction(agentId: string, side: string | null, fn: any, onRollback?: () => void) {
    const threadId = side ?? `tx-thread-${agentId}`;
    const snapshot = snapshotOf(r, agentId, threadId);
    add({ k: "beginTx", agentId, side, ret: { threadId, snapshot: JSON.parse(JSON.stringify(snapshot)) } });
    // the real database is rolled back like a real conversation transaction
    db.connection.exec("SAVEPOINT scheduler_tx");
    try {
      const outcome = fn({ threadId, snapshot });
      db.connection.exec("RELEASE scheduler_tx");
      log.push({ k: "endTx", ok: true });
      return outcome.result;
    } catch (e) {
      db.connection.exec("ROLLBACK TO scheduler_tx; RELEASE scheduler_tx");
      log.push({ k: "endTx", ok: false });
      onRollback?.();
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
    webhookRoutines: cfg.webhook === false ? undefined : () => ({
      save: (input: any) => {
        const entry = add({ k: "webhookSave", input: JSON.parse(JSON.stringify(input)) });
        if (cfg.webhookFail) {
          entry.threw = "webhook save failed";
          return Effect.fail({ cause: new Error("webhook save failed") });
        }
        const routine = { id: input.routineId ?? `wh-${seed}`, name: input.name, active: input.active, trigger: { kind: "webhook", eventType: input.eventType, filters: input.filters, url: cfg.hookUrl ?? null } };
        entry.ret = routine;
        return Effect.succeed(routine);
      },
      delete: (input: any) => {
        log.push({ k: "webhookDelete", agentId: input.agentId, routineId: input.routineId });
        return Effect.void;
      },
    }) as never,
  });
  if (cfg.userTz) scheduler.noteDeliveryTimezone("user-d", cfg.userTz);
  const timezoneOf = scheduler.turnSenderTimezone.bind(scheduler);
  (scheduler as any).turnSenderTimezone = (agentId: string, turnId: string) => {
    const ret = timezoneOf(agentId, turnId);
    log.push({ k: "turnTimezone", agentId, turnId, ret: ret ?? null });
    return ret;
  };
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
    log.push({ k: "result", ret: ret === undefined ? null : JSON.parse(JSON.stringify(ret instanceof Map ? [...ret.entries()] : ret)) });
  } catch (e) {
    log.push({ k: "result", threw: (e as Error).message });
  }
};
const WAITS = ["none", "wake", "wake", "no-side-thread", "wake-enqueue-fail", "sync-fail", "thread", "thread", "thread", "no-thread-id", "queued"];
const base = (r: () => number, over: Partial<Cfg> = {}): Cfg => ({ mode: "ok", excluded: [], limited: [], activeAfter: null, knownAgents: ["agentA", "agentB", "agentC"], waitScenario: pick(r, WAITS), failWrite: null, ...over });

// ---- processDue ----
for (let seed = 1; seed <= 24; seed++) {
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
for (let seed = 1; seed <= 36; seed++) {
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
for (let seed = 1; seed <= 50; seed++) {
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

// ---- saveRecord / receiveWebhook / importRuns / skipMissed ----
const webhookInput = (r: () => number, name: string, over: any = {}) => ({
  name, instruction: "hook run", active: true, timezone: "UTC",
  trigger: { kind: "webhook", eventType: pick(r, ["push", "push", null]), filters: pick(r, [[], [{ pointer: "/a", value: 1 }]]), secretCiphertext: "sealed" },
  ...over,
});
for (let seed = 1; seed <= 20; seed++) {
  const r = rng(seed * 71);
  const agentId = r() < 0.15 ? "agentUnknown" : `ag-s${seed}`;
  const updating = r() < 0.4;
  const isWebhook = r() < 0.4;
  let routineId: string | undefined;
  if (updating) {
    routineId = store.saveRecord(agentId, undefined, isWebhook ? (webhookInput(r, `sv${seed}-old`) as never) : ({ name: `sv${seed}-old`, instruction: "old", active: true, timezone: "UTC", trigger: { kind: "schedule", schedule: { kind: "daily", time: "10:00" } } } as never), new Date(T0)).id;
    if (r() < 0.15) routineId = "missing-routine";
  }
  const input: any = isWebhook ? webhookInput(r, `sv${seed}`, { active: r() < 0.7 }) : { name: `sv${seed}`, instruction: "do it", active: true, timezone: pick(r, ["UTC", "Asia/Tokyo"]), trigger: { kind: "schedule", schedule: (pick(r, SCHEDULES) as any)(r) } };
  const cfg = base(r, { waitScenario: "none", failWrite: r() < 0.1 ? "persistConversationChanges" : null });
  failAt = r() < 0.08 ? { method: "saveRecord", index: 0 } : null;
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => h.scheduler.saveRecord(agentId, routineId, input));
  scenarios.push({ op: "save", cfg, agentId, routineId: routineId ?? null, input, failAt, log });
  log = [];
  failAt = null;
}
for (let seed = 1; seed <= 22; seed++) {
  const r = rng(seed * 73);
  const agentId = `ag-w${seed}`;
  const saved = store.saveRecord(agentId, undefined, webhookInput(r, `wh${seed}`, { active: r() < 0.85 }) as never, new Date(T0));
  const event: any = { deliveryId: `ev-${seed}`, eventType: pick(r, ["push", "push", "pull"]), data: pick(r, [{ a: 1 }, { a: 2 }, { a: 1, big: "x" }]), occurredAt: new Date(T0).toISOString(), receivedAt: new Date(T0 + 1000).toISOString() };
  if (r() < 0.2) store.receiveWebhook(agentId, saved.id, event);
  const routineId = r() < 0.1 ? "missing-routine" : saved.id;
  const cfg = base(r, { mode: pick(r, ["ok", "ok", "deliver-fail", "prepare-fail"]), excluded: r() < 0.12 ? [agentId] : [], waitScenario: pick(r, ["none", "wake", "thread"]) });
  failAt = r() < 0.08 ? { method: "receiveWebhook", index: 0 } : null;
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => effectRun(h.scheduler.receiveWebhook(agentId, routineId, event)));
  scenarios.push({ op: "webhook", cfg, agentId, routineId, event, failAt, log });
  log = [];
  failAt = null;
}
for (let seed = 1; seed <= 12; seed++) {
  const r = rng(seed * 79);
  const agentId = r() < 0.15 ? "agentUnknown" : `ag-i${seed}`;
  const routine = store.create({ agentId, name: `im${seed}`, instruction: "x", active: true, timezone: "UTC", schedule: { kind: "daily", time: "10:00" }, limitPolicy: "wait" }, new Date(T0));
  const routineId = r() < 0.15 ? "missing-routine" : routine.id;
  const runs = Array.from({ length: Math.floor(r() * 4) }, (_, i) => ({
    kind: pick(r, ["scheduled", "manual"]), scheduledFor: new Date(T0 + i * 3600_000).toISOString(), routineName: `im${seed}`, instruction: "x",
    status: pick(r, ["succeeded", "failed", "cancelled"]), error: r() < 0.3 ? "boom" : null,
    ...(r() < 0.3 ? { missed: { count: 3, until: new Date(T0 + 86_400_000).toISOString() } } : {}),
    createdAt: new Date(T0).toISOString(), updatedAt: new Date(T0 + 1000).toISOString(),
  }));
  const cfg = base(r, { waitScenario: "none" });
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => h.scheduler.importRuns(agentId, routineId, runs as never));
  scenarios.push({ op: "import", cfg, agentId, routineId, runs, log });
  log = [];
}
for (let seed = 1; seed <= 12; seed++) {
  const r = rng(seed * 83);
  const agentId = `ag-k${seed}`;
  for (let i = 0; i < 1 + Math.floor(r() * 2); i++)
    store.create({ agentId, name: `sk${seed}-${i}`, instruction: "x", active: true, timezone: "UTC", schedule: pick(r, [{ kind: "hourly", minute: 0 }, { kind: "daily", time: "00:30" }, { kind: "interval", amount: 15, unit: "minutes", anchorAt: new Date(T0).toISOString() }]) as never, limitPolicy: "skip", missedPolicy: pick(r, ["skip", "run-once"]) } as never, new Date(T0));
  const now = new Date(T0 + Math.floor(r() * 6) * 3600_000 + 5 * 60_000);
  const held = r() < 0.4 ? { since: new Date(T0 + 1800_000), until: new Date(T0 + 3 * 3600_000) } : undefined;
  const cfg = base(r, { waitScenario: "none" });
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => h.scheduler.skipMissed(now, held));
  scenarios.push({ op: "skipMissed", cfg, now: now.toISOString(), held: held ? { since: held.since.toISOString(), until: held.until.toISOString() } : null, log });
  log = [];
}

// ---- the small extras: markNeedsAttention / markRunning, test / runWithPayload, duplicate, pauseHidden, enqueueHandoff ----
for (let seed = 1; seed <= 40; seed++) {
  const r = rng(seed * 89);
  const agentId = `ag-m${seed}`;
  const which = pick(r, ["markNeedsAttention", "markNeedsAttention", "markRunningForTurn", "markRunningForTurn", "runsTurn"]);
  const routine = store.create({ agentId, name: `mk${seed}`, instruction: "x", active: true, timezone: "UTC", schedule: { kind: "daily", time: "10:00" }, limitPolicy: "wait" }, new Date(T0));
  const created = store.createRun(routine, routine.trigger.id, "scheduled", routine.trigger.nextRunAt);
  const deliveryId = `mk-${seed}`;
  if (r() < 0.95) store.attachDelivery(created.id, deliveryId);
  const start = r() < 0.8 ? (which === "markRunningForTurn" ? "needs-attention" : "running") : pick(r, ["queued", "needs-attention", "running", "failed", "succeeded"]);
  if (start !== "queued") store.updateRunStatus(created.id, start as never, null);
  const turnId = r() < 0.9 || which === "runsTurn" ? `turn-${seed}` : null;
  const turns = { [`turn-${seed}`]: { id: r() < 0.95 ? deliveryId : "other-delivery", kind: r() < 0.85 ? "routine" : "user" } };
  const failWrite = pick(r, [null, "appendConversationMessage", "appendConversationMessage"]);
  const cfg = base(r, { waitScenario: "none", turns, failWrite, failWriteOnce: failWrite !== null && r() < 0.6 });
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => (h.scheduler as any)[which](turnId));
  scenarios.push({ op: which, cfg, turnId, log });
  log = [];
}
for (let seed = 1; seed <= 28; seed++) {
  const r = rng(seed * 97);
  const agentId = r() < 0.1 ? "agentUnknown" : `ag-t${seed}`;
  const webhook = r() < 0.3;
  const routine = webhook ? store.saveRecord(agentId, undefined, webhookInput(r, `tt${seed}`) as never, new Date(T0)) : store.create({ agentId, name: `tt${seed}`, instruction: pick(r, ["run the job", "line one\nline two"]), active: true, timezone: "UTC", schedule: { kind: "daily", time: "10:00" }, limitPolicy: pick(r, ["wait", "skip"]), ...(r() < 0.3 ? { runIn: "thread" } : {}) } as never, new Date(T0));
  const routineId = r() < 0.1 ? "missing-routine" : routine.id;
  const viaTest = r() < 0.5;
  const payload = pick(r, ["", "  ", "temperature 41", "  padded event \n", "multi\nline"]);
  const cfg = base(r, { mode: pick(r, ["ok", "ok", "deliver-fail", "prepare-fail", "validate-fail"]), excluded: r() < 0.12 ? [agentId] : [], limited: r() < 0.3 ? [agentId] : [], waitScenario: pick(r, ["none", "wake", "thread", "wait-chat", "no-side-thread"]) });
  const access = viaTest ? { webhook: r() < 0.5 } : null;
  const waitId = !viaTest && r() < 0.4 ? "wait-1" : undefined;
  const source = pick(r, ["test", "script"]);
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => effectRun(viaTest ? h.scheduler.test({ agentId, routineId }, access as never) : h.scheduler.runWithPayload({ agentId, routineId, payload, source, ...(waitId ? { waitId } : {}) })));
  scenarios.push({ op: viaTest ? "test" : "runWithPayload", cfg, agentId, routineId, payload, access, waitId: waitId ?? null, source, log });
  log = [];
}
for (let seed = 1; seed <= 8; seed++) {
  const r = rng(seed * 101);
  const source = `ag-d${seed}`;
  for (let i = 0; i < Math.floor(r() * 3); i++)
    store.create({ agentId: source, name: `dp${seed}-${i}`, instruction: "x", active: true, timezone: "UTC", schedule: { kind: "daily", time: "11:00" }, limitPolicy: pick(r, ["wait", "skip"]), ...(r() < 0.3 ? { runIn: "thread" } : {}) } as never, new Date(T0));
  const cfg = base(r, { waitScenario: "none" });
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => h.scheduler.duplicate(source, `ag-d${seed}-copy`, new Date(T0 + 5000)));
  scenarios.push({ op: "duplicate", cfg, source, target: `ag-d${seed}-copy`, now: new Date(T0 + 5000).toISOString(), log });
  log = [];
}
for (let seed = 1; seed <= 3; seed++) {
  const r = rng(seed * 103);
  const hidden = `ag-h${seed}`;
  if (seed === 1) for (let i = 0; i < 2; i++) store.create({ agentId: hidden, name: `hid${i}`, instruction: "x", active: true, timezone: "UTC", schedule: { kind: "daily", time: "11:00" }, limitPolicy: "wait" } as never, new Date(T0));
  const cfg = base(r, { waitScenario: "none", agents: [{ id: "visible", threadId: "t-v" }, ...(seed < 3 ? [{ id: hidden, threadId: "t-h", hiddenAt: new Date(T0).toISOString() }] : [])] });
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => h.scheduler.pauseForAgentsHiddenBeforeWork());
  scenarios.push({ op: "pauseHidden", cfg, log });
  log = [];
}
for (let seed = 1; seed <= 14; seed++) {
  const r = rng(seed * 107);
  const agentId = pick(r, ["agentA", "agentB", "agentMissing"]);
  const cfg = base(r, { waitScenario: "none", mode: pick(r, ["ok", "ok", "deliver-fail", "prepare-fail", "validate-fail"]), agents: [{ id: "agentA", threadId: "t-agentA" }, { id: "agentB", threadId: null }] });
  const input = { run: { id: `run-${seed}`, routineId: `rt-${seed}`, routineName: "Handoff", scheduledFor: new Date(T0).toISOString() }, agentId, text: "please continue", ...(r() < 0.5 ? { sourcePaths: ["/a/b.txt"] } : {}), idempotencyKey: `handoff-${seed}` };
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => effectRun(h.scheduler.enqueueHandoff(input as never)));
  scenarios.push({ op: "handoff", cfg, input, log });
  log = [];
}

// ---- delete ----
for (let seed = 1; seed <= 34; seed++) {
  const r = rng(seed * 109);
  const agentId = r() < 0.08 ? "agentUnknown" : `ag-dl${seed}`;
  const webhook = r() < 0.25;
  const routine: any = webhook
    ? store.saveRecord(agentId, undefined, webhookInput(r, `dl${seed}`) as never, new Date(T0))
    : store.create({ agentId, name: `dl${seed}`, instruction: "x", active: true, timezone: "UTC", schedule: { kind: "daily", time: "10:00" }, limitPolicy: "wait" } as never, new Date(T0));
  const routineId = r() < 0.07 ? "missing-routine" : routine.id;
  const infos: Record<string, any> = {};
  const queued: string[] = [];
  const runCount = webhook ? 0 : Math.floor(r() * 4);
  for (let i = 0; i < runCount; i++) {
    const created = store.createRun(routine, routine.trigger.id, "scheduled", new Date(T0 + i * 3600_000 + 86_400_000).toISOString());
    if (r() < 0.75) {
      const id = `dl-${seed}-${i}`;
      store.attachDelivery(created.id, id);
      infos[id] = { status: pick(r, ["queued", "queued", "starting", "running", "completed"]), turnId: r() < 0.6 ? `turn-${seed}-${i}` : null, sender: { kind: "routine", routineId: routine.id } };
      if (infos[id].status === "queued" && r() < 0.7) queued.push(id);
    }
    if (r() < 0.4) store.updateRunStatus(created.id, "running" as never, null);
  }
  for (const extra of ["other-1", "other-2"])
    if (r() < 0.5) {
      infos[extra] = { status: "queued", turnId: null, sender: r() < 0.5 ? { kind: "routine", routineId: routine.id } : { kind: "user" } };
      queued.push(extra);
    }
  const options: any = {};
  if (r() < 0.3) options.recordConversationEvent = false;
  if (r() < 0.4) options.turnId = `turn-${seed}`;
  if (r() < 0.5) options.webhook = true;
  const cfg = base(r, { mode: pick(r, ["ok", "ok", "ok", "interrupt-fail", "no-drain"]), waitScenario: pick(r, ["provider-session", "provider-session", "routine-session", "none", "queued"]), queuedIds: { [agentId]: queued }, failWrite: r() < 0.12 ? "persistConversationChanges" : null });
  failAt = r() < 0.1 ? { method: pick(r, ["delete", "updateRunStatus", "activeRuns"]), index: 0 } : null;
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  Object.assign(h.deliveryInfo, infos);
  await run(null, () => effectRun(h.scheduler.delete({ agentId, routineId }, options)));
  scenarios.push({ op: "delete", cfg, agentId, routineId, options, failAt, log });
  log = [];
  failAt = null;
}

// ---- handleTool ----
const LONG = `${"long instruction text ".repeat(48)}\u{1F600}${" tail".repeat(10)}`;
for (let seed = 1; seed <= 130; seed++) {
  const r = rng(seed * 113);
  const agentId = `ag-ht${seed}`;
  const sender = r() < 0.93 ? agentId : "agentOther";
  const made: any[] = [];
  const nRoutines = Math.floor(r() * 4);
  for (let i = 0; i < nRoutines; i++) {
    const long = r() < 0.2;
    const created: any = store.create({ agentId, name: `Tool${seed}-${i}`, instruction: long ? LONG : `do thing ${i}`, active: r() < 0.8, timezone: "UTC", schedule: (pick(r, SCHEDULES) as any)(r), limitPolicy: pick(r, ["wait", "skip"]) } as never, new Date(T0));
    made.push(created);
    const k = r();
    if (k < 0.5) {
      const run = store.createRun(created, created.trigger.id, "scheduled", created.trigger.nextRunAt);
      const delivery = `del-ht-${seed}-${i}`;
      if (r() < 0.6) store.attachDelivery(run.id, delivery);
      const status = pick(r, ["queued", "running", "failed", "succeeded", "cancelled"]);
      if (status !== "queued") store.updateRunStatus(run.id, status as never, status === "failed" ? pick(r, ["boom", "token ghp_abcdefghijklmnopqrstuvwxyz0123456789ab leaked", null]) : null);
    }
  }
  let webhookRoutine: any = null;
  if (r() < 0.55) webhookRoutine = store.saveRecord(agentId, undefined, webhookInput(r, `Hook${seed}`) as never, new Date(T0));
  if (made.length && r() < 0.25) store.importRuns(agentId, made[0].id, [{ kind: "scheduled", scheduledFor: new Date(T0).toISOString(), routineName: made[0].name, instruction: "x", status: "failed", error: null, missed: { count: 2, until: new Date(T0 + 86_400_000).toISOString() }, createdAt: new Date(T0).toISOString(), updatedAt: new Date(T0 + 1000).toISOString() }] as never);
  const tool = pick(r, ["list_routines", "list_routines", "create_routine", "create_routine", "update_routine", "update_routine", "delete_routine", "test_routine", "create_webhook_routine", "create_webhook_routine", "update_webhook_routine", "update_webhook_routine", "delete_routine", "other_tool"]);
  const refId = () => {
    const all = [...made, ...(webhookRoutine ? [webhookRoutine] : [])];
    const c = r();
    if (!all.length || c < 0.05) return "missing-routine";
    const target = pick(r, all);
    return c < 0.1 ? target.trigger.id : target.id;
  };
  const mix = <T>(good: readonly T[], bad: readonly T[], badRate = 0.1): T => (r() < badRate ? pick(r, bad) : pick(r, good));
  const args: any = {};
  const agentArg = mix([undefined, undefined, agentId], ["agentUnknown", "agentOther"], 0.08);
  if (agentArg !== undefined) args.agentId = agentArg;
  const sched = () => mix([{ kind: "daily", time: "09:30" }, { kind: "hourly", minute: 5 }, { kind: "weekdays", time: "08:00" }], [{ kind: "interval", amount: 1, unit: "minutes", anchorAt: new Date(T0).toISOString() }, { kind: "nope" }, { kind: "daily", time: "25:99" }, "daily"]);
  const freshName = (base: string) => mix([base, base], ["", "n".repeat(100), made[0]?.name.toUpperCase() ?? "dup"], 0.1);
  if (tool === "list_routines") {
    if (r() < 0.4) args.routineId = refId();
  } else if (tool === "create_routine" || tool === "create_webhook_routine") {
    args.name = freshName(`New${seed}`);
    args.instruction = mix(["run it", "run it two"], ["", "i".repeat(100_001)], 0.06);
    if (tool === "create_routine") {
      args.schedule = sched();
      if (r() < 0.2) args.timezone = mix(["Asia/Tokyo", "Europe/Paris"], ["", 5], 0.2);
      if (r() < 0.2) args.missedPolicy = mix(["skip", "run-once"], ["bad"], 0.2);
    } else {
      if (r() < 0.6) args.eventType = mix(["push", null, " padded "], ["", 5], 0.15);
      if (r() < 0.6) args.filters = mix([[], [{ pointer: "/a", value: 1 }], [{ pointer: "", value: null }]], [[{ pointer: "a", value: 1 }], [{ pointer: "/b~2", value: "x" }], "x"], 0.15);
    }
    if (r() < 0.3) args.active = mix([false, true], ["yes"], 0.15);
    if (r() < 0.3) args.limitPolicy = mix(["skip", "wait"], ["bad"], 0.15);
    if (r() < 0.3) args.runIn = mix(["thread", "chat"], ["bad"], 0.15);
  } else if (tool === "update_routine" || tool === "update_webhook_routine") {
    args.routineId = refId();
    if (r() < 0.5) args.name = mix([`Renamed${seed}`, made[0]?.name ?? "same"], ["", "n".repeat(100)], 0.15);
    if (r() < 0.5) args.instruction = mix(["new text", "other text"], ["", "i".repeat(100_001)], 0.1);
    if (r() < 0.3) args.active = mix([false, true], ["yes"], 0.1);
    if (tool === "update_routine") {
      if (r() < 0.4) args.schedule = sched();
      if (r() < 0.3) args.missedPolicy = mix(["skip", "run-once"], ["bad"], 0.15);
    } else {
      if (r() < 0.5) args.eventType = mix(["push", null], [""], 0.1);
      if (r() < 0.5) args.filters = mix([[], [{ pointer: "/a", value: 1 }]], ["x"], 0.1);
    }
    if (r() < 0.3) args.limitPolicy = mix(["skip", "wait"], ["bad"], 0.15);
    if (r() < 0.2) args.runIn = mix(["thread", "chat"], ["bad"], 0.1);
  } else if (tool === "delete_routine" || tool === "test_routine") {
    args.routineId = refId();
  }
  if (r() < 0.03) args.surprise = 1;
  const argument = r() < 0.03 ? pick(r, [null, "text", [1]]) : args;
  const params = { threadId: "th-main", turnId: `turn-${seed}`, callId: "call-1", namespace: null, tool, arguments: argument };
  const byPerson = r() < 0.85;
  const cfg = base(r, { waitScenario: "none", webhook: r() < 0.95, webhookFail: r() < 0.06, hookUrl: pick(r, [null, "https://hooks.example/x"]), hold: pick(r, [null, "active-turn", "usage-limit", "custom"]), userTz: r() < 0.3 ? "Asia/Tokyo" : null, publicThread: r() < 0.4 ? "th-task" : null, taskThread: r() < 0.5 ? "th-task" : null, mode: pick(r, ["ok", "ok", "deliver-fail"]), failWrite: r() < 0.08 ? "persistConversationChanges" : null });
  let schedule: any = null;
  try {
    schedule = { ok: routineToolSchedule((argument as any)?.schedule) };
  } catch (e) {
    schedule = { err: (e as Error).message };
  }
  counts.clear();
  log = [];
  const h = build(seed, r, cfg);
  await run(null, () => effectRun(h.scheduler.handleTool(params as never, sender, () => byPerson)));
  scenarios.push({ op: "handleTool", cfg, params, sender, byPerson, schedule, log });
  log = [];
}

db.close();
rmSync(root, { recursive: true, force: true });
// Stable ids: UUIDs become u1, u2, ... in order of appearance in each file. The tool scenarios have their own file.
const writeScenarios = (name: string, list: any[]) => {
  let text = JSON.stringify(list);
  const ids = new Map<string, string>();
  text = text.replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, (m) => {
    if (!ids.has(m)) ids.set(m, `u${ids.size + 1}`);
    return ids.get(m)!;
  });
  // the webhook secret key name holds the routine id in upper case without dashes
  text = text.replace(/WEBHOOK_SECRET_([0-9A-F]{32})/g, (whole, hex: string) => {
    const lower = hex.toLowerCase();
    const dashed = `${lower.slice(0, 8)}-${lower.slice(8, 12)}-${lower.slice(12, 16)}-${lower.slice(16, 20)}-${lower.slice(20)}`;
    return ids.has(dashed) ? `WEBHOOK_SECRET_${ids.get(dashed)!.toUpperCase()}` : whole;
  });
  writeFileSync(join(out, name), `${text}\n`);
};
writeScenarios("routine-scheduler.json", scenarios.filter((s) => s.op !== "handleTool"));
writeScenarios("routine-tools.json", scenarios.filter((s) => s.op === "handleTool"));
const flat = scenarios.flatMap((s) => s.log);
const count = (k: string) => flat.filter((e) => e.k === k).length;
console.log(JSON.stringify({ scenarios: scenarios.length, byOp: Object.fromEntries(["processDue", "reconcile", "resume", "stop", "create", "update", "save", "webhook", "import", "skipMissed", "markNeedsAttention", "markRunningForTurn", "runsTurn", "test", "runWithPayload", "duplicate", "pauseHidden", "handoff", "delete", "handleTool"].map((o) => [o, scenarios.filter((s) => s.op === o).length])), kinds: Object.fromEntries(["createRun", "skipOccurrences", "enqueue", "wakeForRun", "markWoken", "beginTx", "appendMessage", "persist", "interrupt", "awaitDrain", "emitConversation", "error", "result"].map((k) => [k, count(k)])) }));
