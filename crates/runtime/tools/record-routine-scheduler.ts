// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/routine-scheduler.json: the REAL RoutineScheduler.processDue (and the enqueueRun it calls)
// on a real SQLite database, with fake mailbox / conversation / hooks. Every call that the Rust port sees through its
// storage and hook traits is logged with its result (the Rust replay feeds those results back and compares calls).
// Run from the repo root:  bun crates/runtime/tools/record-routine-scheduler.ts
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { collapseMissedOccurrences } from "@codebot/team-client/routine-schedule";
import { Effect } from "effect";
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
const LOGGED = ["due", "get", "getRecord", "createRun", "completeTrigger", "advanceTrigger", "skipOccurrences", "activeRuns", "updateRunStatus", "attachDelivery", "listRuns"];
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

const scenarios: any[] = [];
const SCHEDULES = [
  () => ({ kind: "hourly", minute: 0 }),
  (r: () => number) => ({ kind: "hourly", minute: Math.floor(r() * 60) }),
  (r: () => number) => ({ kind: "daily", time: `${String(Math.floor(r() * 24)).padStart(2, "0")}:${pick(r, ["00", "30"])}` }),
  () => ({ kind: "weekdays", time: "09:00" }),
  (r: () => number) => ({ kind: "weekly", weekday: Math.floor(r() * 7), time: "08:15" }),
  (r: () => number) => ({ kind: "interval", amount: pick(r, [5, 15, 90]), unit: pick(r, ["minutes", "minutes", "hours"]), anchorAt: new Date(T0).toISOString() }),
  (r: () => number) => ({ kind: "once", date: `2026-03-0${1 + Math.floor(r() * 3)}`, time: `${String(1 + Math.floor(r() * 22)).padStart(2, "0")}:00` }),
];
for (let seed = 1; seed <= 60; seed++) {
  const r = rng(seed * 41);
  failAt = null;
  const tag = `s${seed}`;
  const routines: any[] = [];
  const count = 1 + Math.floor(r() * 4);
  for (let i = 0; i < count; i++) {
    const agentId = pick(r, ["agentA", "agentB", "agentC"]);
    const schedule = (pick(r, SCHEDULES) as any)(r);
    const input: any = { agentId, name: `${tag}-r${i}`, instruction: `do ${i}`, active: true, timezone: pick(r, ["UTC", "America/New_York", "Asia/Tokyo"]), schedule, limitPolicy: pick(r, ["skip", "queue", "queue"]) };
    if (r() < 0.3) input.runIn = "thread";
    try {
      routines.push(store.create(input, new Date(T0)));
    } catch {
      /* invalid combination (for example a once in the past); skip */
    }
  }
  if (!routines.length) continue;
  // live runs: an unfinished run with a delivery of a given mailbox status
  const deliveryStatus: Record<string, string> = {};
  for (const routine of routines) {
    if (r() < 0.35) {
      const run = store.createRun(routine, routine.trigger.id, "scheduled", routine.trigger.nextRunAt);
      const id = `live-${routine.id.slice(0, 8)}`;
      store.attachDelivery(run.id, id);
      deliveryStatus[id] = pick(r, ["queued", "starting", "running", "succeeded", "failed"]);
    }
  }
  const now = T0 + Math.floor(r() * pick(r, [3600_000, 86_400_000, 3 * 86_400_000]));
  const excluded = r() < 0.25 ? [pick(r, ["agentA", "agentB"])] : [];
  const limited = r() < 0.4 ? [pick(r, ["agentA", "agentB", "agentC"])] : [];
  const mode = pick(r, ["ok", "ok", "deliver-fail", "validate-fail", "prepare-fail"]);
  const activeAfter = r() < 0.2 ? Math.floor(r() * 3) : null; // `active()` is false from this call on
  failAt = r() < 0.15 ? { method: pick(r, ["due", "get", "createRun", "advanceTrigger", "activeRuns", "attachDelivery", "getRecord"]), index: Math.floor(r() * 2) } : null;
  counts.clear();
  log = [];
  let deliveries = 0;
  let activeCalls = 0;
  const restartBefore = restartActivityGeneration();
  const hooks: any = {
    emit: (event: any) => {
      if (event.type === "routines-changed") log.push({ k: "changed", agentId: event.agentId });
    },
    emitError: (code: string, error: any, agentId?: string) => log.push({ k: "error", code, message: error instanceof Error ? error.message : String(error), agentId: agentId ?? null }),
    emitQueue: () => {},
    scheduleDrain: () => {},
    syncMailboxMessages: () => {},
    listAgents: () => [],
    excludedAgents: () => new Set(excluded),
    isRunning: () => true,
    usageLimited: (agentId: string) => {
      const v = limited.includes(agentId);
      log.push({ k: "usageLimited", agentId, ret: v });
      return v;
    },
    routineThread: () => null,
    waitThread: () => null,
    queueHold: () => null,
    routineDeleted: () => Effect.void,
  };
  const mailbox: any = {
    getDelivery: (id: string) => {
      const status = deliveryStatus[id] ?? (id.startsWith("del-") ? "queued" : undefined);
      log.push({ k: "deliveryStatus", id, ret: status ?? null });
      return status ? { delivery: { status } } : null;
    },
    prepareDelivery: (ids: string[]) => {
      log.push({ k: "prepare", ids });
      if (mode === "prepare-fail") throw new Error("prepare failed");
      return () => {
        if (mode === "validate-fail") throw new Error("validate failed");
      };
    },
    enqueue: (input: any) => {
      log.push({ k: "enqueue", input });
      if (mode === "deliver-fail") return Effect.fail({ cause: new Error("enqueue failed") });
      if (mode === "ok" && r() < 0.2) {
        // the run was settled while the delivery was created: it is no longer active
        quiet += 1;
        try {
          store.updateRunStatus(input.sender.runId, "cancelled");
        } finally {
          quiet -= 1;
        }
      }
      const id = `del-${seed}-${++deliveries}`;
      log[log.length - 1].ret = id;
      return Effect.succeed({ deliveries: [{ id }] });
    },
    cancelNow: (agentId: string, id: string) => log.push({ k: "cancelNow", agentId, id }),
    taskIdForDelivery: () => null,
  };
  const dbProxy = new Proxy(db as any, { get: (t, p) => (p === "appendConversationMessage" ? () => 1 : typeof t[p] === "function" ? t[p].bind(t) : t[p]) });
  const conversation: any = {
    requireKnownAgent: () => {},
    ensureSnapshot: () => ({ messages: [], revision: 0, activeTurnId: null }),
    emitConversation: () => {},
    withConversationTransaction: (agentId: string, fn: any) => fn({ threadId: "t", snapshot: { messages: [], revision: 0, activeTurnId: null } }).result,
  };
  const scheduler = new RoutineScheduler({
    store: { database: dbProxy, getOrCreate: (id: string) => Effect.succeed({ id, threadId: `t-${id}` }) } as never,
    mailbox,
    conversation,
    hooks,
    timer: { arm() {} } as never,
    waits: { sideThreadOfWait: () => null, wakeForRun: () => new Map() } as never,
    timezone: () => "UTC",
  });
  await Effect.runPromise(
    scheduler.processDue(new Date(now), () => {
      const ok = activeAfter === null || activeCalls < activeAfter;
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
  scenarios.push({ now, excluded, limited, mode, activeAfter, failAt, restarts: restartActivityGeneration() - restartBefore, collapses, log: done });
}
failAt = null;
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
console.log(JSON.stringify({ scenarios: scenarios.length, createRun: flat.filter((e) => e.k === "createRun").length, skipped: flat.filter((e) => e.k === "skipOccurrences").length, completed: flat.filter((e) => e.k === "completeTrigger").length, errors: flat.filter((e) => e.k === "error").length, transitions: flat.filter((e) => e.k === "updateRunStatus").length, enq: flat.filter((e) => e.k === "enqueue").length }));
