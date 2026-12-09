// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Whole-turn recorder (RT-C). Records tests/fixtures/whole-turn.json from the REAL TurnLifecycle: a provider event stream
// goes in (turn/started, items, deltas, usage, turn/completed ...), and every call that the lifecycle makes to its
// dependencies (store, mailbox, mailbox sync, conversation runtime, compaction, attention, deltas, plan continuation,
// hooks, the agent client, timers and four helper modules) comes out, in order, with the answer that the dependency gave.
// The dependencies are logging fakes with scenario-driven answers; any call the fakes do not model throws, so a scenario
// cannot leave the covered paths silently. The scenarios are in whole-turn-scenarios.ts.
//
// Rust replays the file in tests/turn_lifecycle.rs: the Rust loop must make the same calls in the same order with the
// same arguments, the fake there gives back the recorded answers, and the end state must be equal.
// Clock: `Date.now` and `new Date()` are fake; each event has its own time.
// Snapshots are logged as `{"$snap": n}` references into `blobs` (deduplicated by content).
// A failed call has `e` (its message) instead of `r`.
// Timers: `setTimeout`/`clearTimeout` called by turn-lifecycle.ts are logged as `timers.set [ms]` (answer: a handle)
// and `timers.clear [handle]`; a `fire` event runs the callback of a handle.
// The finish check: `hooks.checkFinish` answers after a real wait; the moment it answers is logged as a
// `{"k": "$checkResolved", "r": result}` entry, between the 250 ms abort polls of the real loop.
// Run from the repo root:  bun crates/runtime/tools/record-whole-turn.ts [name filter]
import { mock } from "bun:test";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures");
const agentDir = join(here, "..", "..", "..", "src", "backend", "agent");
mkdirSync(out, { recursive: true });

// ---------------------------------------------------------------- fake clock
let nowMs = Date.parse("2026-01-01T00:00:00.000Z");
const RealDate = Date;
(globalThis as any).Date = class extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(nowMs);
    else super(...(args as [any]));
  }
  static now() {
    return nowMs;
  }
};

// ---------------------------------------------------------------- log
const clone = <T>(v: T): T => (v === undefined ? (null as any) : JSON.parse(JSON.stringify(v)));
const blobs: any[] = [];
const blobIndex = new Map<string, number>();
function blob(v: any): { $snap: number } {
  const text = JSON.stringify(v);
  let at = blobIndex.get(text);
  if (at === undefined) {
    at = blobs.length;
    blobs.push(JSON.parse(text));
    blobIndex.set(text, at);
  }
  return { $snap: at };
}
const isSnapshot = (v: any) => v && typeof v === "object" && !Array.isArray(v) && Array.isArray(v.messages) && typeof v.threadId === "string" && "revision" in v;
function plain(v: any): any {
  if (v === undefined) return null;
  if (v instanceof Map) return Object.fromEntries([...v].map(([k, x]) => [k, plain(x)]));
  if (v instanceof Set) return [...v].map(plain);
  if (v instanceof Error) return { $error: v.message };
  if (v && typeof v === "object" && "$clientId" in v) return { $client: v.$clientId };
  if (isSnapshot(v)) return blob(v);
  if (Array.isArray(v)) return v.map(plain);
  if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).filter(([, x]) => typeof x !== "function").map(([k, x]) => [k, plain(x)]));
  return v;
}

let log: any[] = [];
const FAIL = "$fail";
const failure = (v: any): string | null => (v && typeof v === "object" && FAIL in v ? String(v[FAIL]) : null);
function record(name: string, args: any[], ret: any, fx = false) {
  const entry: any = { k: name, a: args.map(plain) };
  const failed = failure(ret);
  if (failed !== null) entry.e = failed;
  else if (ret !== undefined) entry.r = plain(ret);
  if (fx) entry.fx = true;
  log.push(entry);
}

// ---------------------------------------------------------------- timers of turn-lifecycle.ts
const realSetTimeout = globalThis.setTimeout;
const realClearTimeout = globalThis.clearTimeout;
let timerSeq = 0;
const timerCallbacks = new Map<number, () => void>();
const fromLifecycle = () => (new Error().stack?.split("\n")[3] ?? "").includes("turn-lifecycle.ts");
(globalThis as any).setTimeout = (fn: any, ms?: number, ...rest: any[]) => {
  if (fromLifecycle()) {
    timerSeq += 1;
    timerCallbacks.set(timerSeq, () => fn(...rest));
    record("timers.set", [ms ?? 0], timerSeq);
    return timerSeq;
  }
  return realSetTimeout(fn, ms, ...rest);
};
(globalThis as any).clearTimeout = (handle: any) => {
  if (typeof handle === "number") {
    timerCallbacks.delete(handle);
    record("timers.clear", [handle], undefined);
    return;
  }
  return realClearTimeout(handle);
};
const settle = () => new Promise((resolve) => realSetTimeout(resolve, 30));

// ---------------------------------------------------------------- scenario config
export interface ClientFlags {
  contextWindow?: number | null; // present: the client has `contextWindow`
  wakesAfterBackgroundWork?: boolean; // present: the client has `wakesAfterBackgroundWork`
  wakeAfterLostWork?: boolean; // the client has `wakeAfterLostWork`
  compactsOnDemand?: boolean;
  compactsItself?: boolean;
  modelAddressVariable?: string;
  provider?: string;
}
export interface Check {
  after: number; // ms until the check answers (real time)
  result?: any; // FinishCheckResult or null
  fail?: boolean;
}
export interface Cfg {
  provider: string;
  agentId: string;
  external: string; // external thread id of the agent's chat
  pub: string; // public thread id
  contextCompaction?: string;
  deliveries: any[]; // answers of mailbox.findDeliveriesByTurn
  startingDeliveries: any[]; // answers of mailbox.startingDeliveriesForAgent / startingDeliveryForAgent
  snapshot: any; // initial snapshot of the agent's chat
  hasCheckFinish: boolean;
  hasStepDetail: boolean;
  planLimit: number;
  returns: Record<string, any>; // `dep.method` -> value or (args) => value; {$fail: msg} makes the call fail
  routine?: boolean;
  task?: string | null;
  channel?: string | null;
  execution?: boolean;
  quietRoutine?: boolean;
  agentExists?: string[]; // ids for which store.has is true
  reserve?: boolean;
  clients?: Record<string, ClientFlags>;
  check?: Check;
  agents?: Record<string, any>; // store.get answers besides the scenario agent
  agentThreads?: Record<string, string>; // external thread -> agent id besides the scenario agent
}

function baseSnapshot(cfg: { agentId: string; pub: string }, messages: any[] = []) {
  return { agentId: cfg.agentId, threadId: cfg.pub, activeTurnId: null, revision: 0, messages };
}

function delivery(id: string, text: string, extra: any = {}, ctx: any = {}) {
  return {
    delivery: {
      id,
      messageId: `m-${id}`,
      recipientAgentId: "a1",
      sender: { kind: "user" },
      text,
      attachments: [],
      replyToMessageId: null,
      status: "running",
      position: null,
      turnId: null,
      error: null,
      createdAt: "2025-12-31T23:59:50.000Z",
      ...extra,
    },
    managedAttachments: [],
    ...ctx,
  };
}

function userMessage(id: string, text: string, deliveryId?: string) {
  return { id, author: "user", source: "user", status: "completed", createdAt: "2025-12-31T23:59:50.000Z", text, ...(deliveryId ? { delivery: { id: deliveryId } } : {}) };
}

// ---------------------------------------------------------------- answers
let current: Cfg;
const answerOf = (name: string, args: any[], fallback: any) => {
  const v = current.returns[name];
  if (v === undefined) return typeof fallback === "function" ? fallback(args) : fallback;
  if (typeof v === "function") return v(args);
  if (Array.isArray(v) && (v as any).$queue) return (v as any).length > 1 ? (v as any).shift() : (v as any)[0];
  return v;
};
const queue = (...values: any[]) => Object.assign([...values], { $queue: true });
const fail = (message: string) => ({ [FAIL]: message });

// ---------------------------------------------------------------- the helper modules the lifecycle imports
const realSkillLoads = await import(join(agentDir, "skill-loads"));
mock.module(join(agentDir, "skill-loads"), () => ({
  ...realSkillLoads,
  skillLoadTokens: (load: any, place: any) => {
    const ret = answerOf("skillLoads.skillLoadTokens", [load, place], 120);
    record("skillLoads.skillLoadTokens", [{ skill: load.skill, path: load.path }, place], ret, true);
    return Effect.succeed(ret);
  },
}));
const realSteps = await import(join(agentDir, "handoff-tool-steps"));
mock.module(join(agentDir, "handoff-tool-steps"), () => ({
  ...realSteps,
  readCapturedSteps: (client: any, threadId: string, turnId?: string) => {
    const ret = answerOf("handoffToolSteps.readCapturedSteps", [client, threadId, turnId], {});
    record("handoffToolSteps.readCapturedSteps", [client, threadId, turnId], ret, true);
    const failed = failure(ret);
    return failed === null ? Effect.succeed(new Map(Object.entries(ret))) : Effect.fail(new Error(failed));
  },
}));
const realSandbox = await import(join(agentDir, "workspace-sandbox"));
mock.module(join(agentDir, "workspace-sandbox"), () => ({
  ...realSandbox,
  codexSandboxMode: (agent: any) => {
    const ret = answerOf("workspaceSandbox.codexSandboxMode", [agent], "workspace-write");
    record("workspaceSandbox.codexSandboxMode", [agent], ret);
    return ret;
  },
}));
const realUsage = await import(join(agentDir, "usage-collection"));
mock.module(join(agentDir, "usage-collection"), () => ({
  ...realUsage,
  collectProviderUsage: (_usage: any, agent: any, session: any, method: string, params: any) => {
    const ret = answerOf("usage.collect", [], undefined);
    record("usage.collect", [{ id: agent.id, model: agent.model }, session, method, params], ret);
    const failed = failure(ret);
    if (failed !== null) throw new Error(failed);
  },
}));

const { TurnLifecycle } = await import(join(agentDir, "turn-lifecycle"));

// ---------------------------------------------------------------- the fakes
function build(cfg: Cfg) {
  const snapshots = new Map<string, any>();
  const keyOf = (agentId: string, threadId: string) => `${agentId}|${threadId === cfg.external ? cfg.pub : threadId}`;
  snapshots.set(keyOf(cfg.agentId, cfg.pub), clone(cfg.snapshot));
  // `kind`: "s" sync, "e" Effect. `fallback` is the default answer.
  const dep = (prefix: string, table: Record<string, [string, any]>) =>
    new Proxy(
      {},
      {
        get(_t, prop: string) {
          if (prop === "then" || typeof prop === "symbol") return undefined;
          const entry = table[prop];
          if (!entry)
            return () => {
              throw new Error(`unmodeled call ${prefix}.${prop}`);
            };
          const [kind, fallback] = entry;
          return (...args: any[]) => {
            const name = `${prefix}.${prop}`;
            const ret = answerOf(name, args, fallback);
            // `hooks.redactMcp` is not a port: the Rust loop redacts with its own `Redactor` (identity for these fixtures).
            if (name !== "hooks.redactMcp") record(name, args, ret, kind === "e");
            const failed = failure(ret);
            if (failed !== null) {
              if (kind === "e") return Effect.fail(new Error(failed));
              throw new Error(failed);
            }
            return kind === "e" ? Effect.succeed(ret) : ret;
          };
        },
      },
    ) as any;
  const sync = (name: string, args: any[], fallback: any) => {
    const ret = answerOf(name, args, fallback);
    record(name, args, ret);
    const failed = failure(ret);
    if (failed !== null) throw new Error(failed);
    return ret;
  };

  const clients = new Map<string, any>();
  const clientFor = (id: string) => {
    if (!clients.has(id)) clients.set(id, makeClient(id, cfg));
    return clients.get(id);
  };
  const client = clientFor("c1");

  const agentOf = (id: string) => (id === cfg.agentId ? { id, workspacePath: "/work", provider: cfg.provider, model: "m1", threadId: cfg.pub, sandbox: "workspace-write" } : cfg.agents?.[id]);
  const store: any = {
    get: (id: string) => {
      const ret = agentOf(id);
      record("store.get", [id], ret ?? null);
      return ret;
    },
    has: (id: string) => {
      const ret = (cfg.agentExists ?? [cfg.agentId]).includes(id);
      record("store.has", [id], ret);
      return ret;
    },
    updatePreview: (id: string, text: string) => {
      record("store.updatePreview", [id, text], null, true);
      return Effect.void;
    },
    database: {
      usage: {
        readTurnTotals: (agentId: string, turnId: string, since: string) => sync("store.database.usage.readTurnTotals", [agentId, turnId, since], null),
        turnModel: (agentId: string, sessionId: string, turnId: string) => sync("store.database.usage.turnModel", [agentId, sessionId, turnId], null),
        recordSkillLoad: (entry: any) => sync("store.database.usage.recordSkillLoad", [entry], undefined),
      },
      listProviderSessions: (thread: string) => sync("store.database.listProviderSessions", [thread], []),
      readActiveTurnId: (agentId: string, thread: string) => sync("store.database.readActiveTurnId", [agentId, thread], null),
      readConversationMessages: (agentId: string, thread: string, ids: string[]) => sync("store.database.readConversationMessages", [agentId, thread, ids], []),
      persistConversationChanges: (changes: any) => sync("store.database.persistConversationChanges", [changes], 7),
    },
  };

  const mailbox = dep("mailbox", {
    useTaskRunsInProvider: ["s", undefined],
    findDeliveriesByTurn: ["s", () => cfg.deliveries],
    startingDeliveriesForAgent: ["s", () => cfg.startingDeliveries],
    startingDeliveryForAgent: ["s", () => cfg.startingDeliveries[0] ?? null],
    getDelivery: ["s", ([id]: any) => cfg.deliveries.find((d) => d.delivery.id === id) ?? null],
    laneQueuedIds: ["s", []],
    answersRequestOf: ["s", false],
    awaitsTeammate: ["s", false],
    teammateStillWorks: ["s", false],
    markRunning: ["e", undefined],
    markTerminal: ["e", undefined],
    requeueForPlan: ["e", undefined],
    requeueRefused: ["e", undefined],
    moveSteerToTurn: ["e", false],
    steeredIntoOtherWork: ["s", false],
    restoreUnsteered: ["e", undefined],
    chainOriginAgentId: ["s", null],
    expectsReply: ["s", false],
    hasReplyFrom: ["s", false],
    hasOwnReplyFrom: ["s", false],
    heldByTask: ["s", false],
    hasAgentReplyOrRequestFromTurnTo: ["s", false],
    hasRequestFromTurn: ["s", false],
    hasAgentMessageFromTurnTo: ["s", false],
    taskStillWorks: ["s", false],
    requestsHeldByTask: ["s", []],
    requestSenderAgentId: ["s", null],
    requesterIds: ["s", []],
    answerTaskId: ["s", null],
    enqueue: ["e", { deliveries: [] }],
    answerFailedRequest: ["e", null],
    followsUpOwnAnswer: ["s", false],
    answersHandledRequest: ["s", false],
    isAgentSetupDelivery: ["s", false],
    reactionFor: ["s", null],
    completedDeliveriesOfTurn: ["s", []],
    routineDeliveryOfRequest: ["s", null],
  });

  const mailboxSync = dep("mailboxSync", {
    emitQueue: ["s", undefined],
    syncDeliveryMessage: ["s", undefined],
    syncMailboxMessages: ["s", undefined],
    retryDeliveryReconciliation: ["s", undefined],
  });

  const agentForThread = (external: string) => (external === cfg.external ? cfg.agentId : cfg.agentThreads?.[external]);
  const conversation: any = {
    agentForThread: (external: string) => {
      const ret = agentForThread(external);
      record("conversation.agentForThread", [external], ret ?? null);
      return ret;
    },
    publicThreadId: (agentId: string, external: string) => {
      const ret = external === cfg.external ? cfg.pub : external;
      record("conversation.publicThreadId", [agentId, external], ret);
      return ret;
    },
    ensureSnapshot: (agentId: string, threadId: string) => {
      const key = keyOf(agentId, threadId);
      if (!snapshots.has(key)) snapshots.set(key, baseSnapshot({ agentId, pub: threadId === cfg.external ? cfg.pub : threadId }));
      record("conversation.ensureSnapshot", [agentId, threadId], undefined);
      return snapshots.get(key);
    },
    snapshotWithTurn: (agentId: string, turnId: string) => {
      const ret =
        [...snapshots.entries()].find(([key, s]) => key.startsWith(`${agentId}|`) && (s.activeTurnId === turnId || s.messages.some((m: any) => m.turnId === turnId)))?.[1] ?? null;
      record("conversation.snapshotWithTurn", [agentId, turnId], ret);
      return ret ?? undefined;
    },
    setSnapshot: (agentId: string, snapshot: any) => {
      record("conversation.setSnapshot", [agentId, snapshot], undefined);
      snapshots.set(keyOf(agentId, snapshot.threadId), snapshot);
    },
    publishConversation: (snapshot: any) => record("conversation.publishConversation", [snapshot], undefined),
    emitConversation: (snapshot: any, type?: string, detail?: any) => {
      record("conversation.emitConversation", [snapshot, type ?? null, detail ?? null], undefined);
    },
    emitReplacedMessage: (snapshot: any, id: string, type: string) => record("conversation.emitReplacedMessage", [snapshot, id, type], undefined),
    isRoutineSession: (external: string) => {
      const ret = cfg.routine === true && external === cfg.external;
      record("conversation.isRoutineSession", [external], ret);
      return ret;
    },
    isTaskThread: (thread: string | null) => {
      const ret = cfg.task != null && thread === cfg.pub;
      record("conversation.isTaskThread", [thread], ret);
      return ret;
    },
    isExecutionThread: (thread: string | null) => {
      const ret = cfg.execution === true && thread === cfg.pub;
      record("conversation.isExecutionThread", [thread], ret);
      return ret;
    },
    channelForThread: (thread: string | null) => {
      const ret = cfg.channel != null && thread === cfg.pub ? cfg.channel : null;
      record("conversation.channelForThread", [thread], ret);
      return ret;
    },
    openClientFor: (external: string) => {
      const ret = clientFor(answerOf("conversation.openClientFor", [external], "c1"));
      record("conversation.openClientFor", [external], ret);
      return ret;
    },
    loadedClientFor: (external: string) => {
      const ret = clientFor(answerOf("conversation.loadedClientFor", [external], "c1"));
      record("conversation.loadedClientFor", [external], ret);
      return ret;
    },
    unloadThread: (external: string) => record("conversation.unloadThread", [external], undefined),
    snapshotToUpdate: (agentId: string) => {
      record("conversation.snapshotToUpdate", [agentId], null);
      return null;
    },
  };

  const compactionBase = dep("compaction", {
    claimTurn: ["e", false],
    beginTurn: ["e", undefined],
    isCompactionTurn: ["s", false],
    threadTurnEnded: ["s", undefined],
    threadIdle: ["s", undefined],
    updateBudget: ["e", undefined],
    observeUsage: ["e", undefined],
    observeCompaction: ["e", undefined],
    markCompacted: ["e", undefined],
    finish: ["e", undefined],
    repeatsCompaction: ["e", false],
    reserve: ["e", () => cfg.reserve === true],
    request: ["e", undefined],
    dropReservation: ["e", undefined],
    abandonCompaction: ["e", undefined],
    requested: ["s", false],
    providerRetried: ["s", false],
    usedPercent: ["s", null],
    retrying: ["e", false],
  });
  const compaction: any = new Proxy(compactionBase, {
    get(target, prop: string) {
      if (prop === "runTimeoutMs") {
        const ret = answerOf("compaction.runTimeoutMs", [], 600000);
        record("compaction.runTimeoutMs", [], ret);
        return ret;
      }
      return (target as any)[prop];
    },
  });

  const attention = dep("attention", { clearForTurn: ["s", undefined], hasAttentionFor: ["s", false], hasAttentionForTurn: ["s", false] });
  const browser = dep("browser", { endControl: ["s", undefined] });
  const images = dep("images", { handleItem: ["e", false], waitForOperations: ["e", undefined] });
  const deltas = dep("deltas", { buffer: ["s", undefined], flush: ["s", undefined], flushTurn: ["s", undefined] });
  const usageLimits = dep("usageLimits", {
    failureKey: ["s", null],
    reached: ["e", undefined],
    completed: ["e", undefined],
    failed: ["s", undefined],
  });
  const instructions = dep("instructions", { startTurn: ["e", undefined], finishTurn: ["e", null], dropTurn: ["s", undefined] });
  const memoriesBase = dep("memories", { finishTurn: ["s", {}] });
  const memories: any = {
    finishTurn: (...args: any[]) => new Map(Object.entries(memoriesBase.finishTurn(...args) ?? {})),
  };
  const providers = dep("providers", { refreshUsageAfterLimit: ["e", undefined], applyPushedUsage: ["s", undefined], completeCodexLogin: ["e", undefined] });

  const planBase = dep("planContinuation", {
    consider: ["e", null],
    afterFinishCheck: ["e", null],
    cancel: ["e", undefined],
    waitsForCheck: ["e", true],
    claim: ["e", null],
    afterProviderExit: ["e", null],
    afterFailedCompaction: ["e", null],
  });
  const planContinuation: any = new Proxy(planBase, {
    get(target, prop: string) {
      if (prop === "limit") {
        record("planContinuation.limit", [], cfg.planLimit);
        return cfg.planLimit;
      }
      // The finish check runs the same `waitsForCheck` Effect at every abort poll: log each run, not the call.
      if (prop === "waitsForCheck")
        return (...args: any[]) =>
          Effect.sync(() => {
            const ret = answerOf("planContinuation.waitsForCheck", args, true);
            record("planContinuation.waitsForCheck", args, ret, true);
            return ret;
          });
      return (target as any)[prop];
    },
  });

  const hookTable: Record<string, [string, any]> = {
    emit: ["s", undefined],
    emitError: ["s", undefined],
    emitRuntimeSnapshot: ["s", undefined],
    scheduleDrain: ["s", undefined],
    steerAgentMessage: ["e", undefined],
    dropRefusedSession: ["e", undefined],
    listAgents: ["s", []],
    redactMcp: ["s", ([t]: any) => t],
    emitToolUsage: ["s", undefined],
    turnModel: ["s", "m1"],
    mayFailOver: ["s", false],
    backupReadyAt: ["s", null],
    backupsAtLimit: ["s", null],
    poolHasOtherAccount: ["s", false],
    mayContinueOnBackup: ["s", false],
    requeueChannelDelivery: ["e", true],
    keepChannelDelivery: ["e", true],
    quietRoutineDelivery: ["s", () => cfg.quietRoutine === true],
    taskForThread: ["s", () => cfg.task ?? null],
    inMessagingLane: ["s", false],
    isRoutineThread: ["s", false],
    taskOpen: ["s", false],
    taskBackgroundLost: ["s", undefined],
    taskReporting: ["s", false],
    taskFailed: ["s", undefined],
    conversationTurnEnded: ["e", undefined],
    turnStopped: ["s", false],
    hasOpenWait: ["s", false],
    closeRoutineSession: ["e", undefined],
    routineAnswered: ["e", undefined],
    attachAnswerFiles: ["e", undefined],
    emitFailure: ["s", undefined],
    ...(cfg.hasStepDetail ? { recordStepDetail: ["s", undefined] as [string, any] } : {}),
  };
  const hooksProxy = dep("hooks", hookTable);
  const hooks: any = {};
  for (const name of Object.keys(hookTable)) hooks[name] = hooksProxy[name];
  if (cfg.hasCheckFinish)
    hooks.checkFinish = (agentId: string, input: any) => {
      record("hooks.checkFinish", [agentId, input], null, true);
      const check = cfg.check ?? { after: 0, result: null };
      return Effect.sleep(check.after).pipe(
        Effect.flatMap(() => {
          log.push({ k: "$checkResolved", r: check.fail ? null : plain(check.result ?? null) });
          return check.fail ? Effect.fail(new Error("The check failed.")) : Effect.succeed(check.result ?? null);
        }),
      );
    };

  const lifecycle = new TurnLifecycle({ store, mailbox, mailboxSync, conversation, providers, memories, instructions, attention, browser, compaction, images, deltas, usageLimits, planContinuation, hooks } as never);
  // the file history is the lifecycle's own object; log its calls so Rust can compare them
  const fh = lifecycle.fileHistory as any;
  for (const method of ["record", "forgetAgent", "clear"]) {
    const real = fh[method].bind(fh);
    fh[method] = (...args: any[]) => {
      record(`fileHistory.${method}`, args, undefined);
      return real(...args);
    };
  }
  return { lifecycle, client, snapshots, clientFor, keyOf };
}

function makeClient(id: string, cfg: Cfg) {
  const flags = cfg.clients?.[id] ?? {};
  const client: any = {
    $clientId: id,
    provider: flags.provider ?? cfg.provider,
    contextCompaction: cfg.contextCompaction,
    compactsOnDemand: flags.compactsOnDemand ?? false,
    ...(flags.compactsItself ? { compactsItself: true } : {}),
    ...(flags.modelAddressVariable ? { modelAddressVariable: flags.modelAddressVariable } : {}),
    request: (method: string, params: any, _decode: any, timeoutMs?: number) => {
      const args = timeoutMs === undefined ? [client, method, params] : [client, method, params, timeoutMs];
      const ret = answerOf("client.request", args, {});
      record("client.request", args, ret, true);
      const failed = failure(ret);
      return failed === null ? Effect.succeed(ret) : Effect.fail(new Error(failed));
    },
  };
  if ("contextWindow" in flags)
    client.contextWindow = (thread: string) => {
      record("client.contextWindow", [client, thread], flags.contextWindow ?? null);
      return flags.contextWindow ?? undefined;
    };
  if ("wakesAfterBackgroundWork" in flags)
    client.wakesAfterBackgroundWork = (thread: string) => {
      record("client.wakesAfterBackgroundWork", [client, thread], flags.wakesAfterBackgroundWork, true);
      return Effect.succeed(flags.wakesAfterBackgroundWork);
    };
  if (flags.wakeAfterLostWork)
    client.wakeAfterLostWork = (thread: string) => {
      record("client.wakeAfterLostWork", [client, thread], undefined, true);
      return Effect.void;
    };
  return client;
}

function clientSetup(cfg: Cfg) {
  const ids = new Set(["c1", ...Object.keys(cfg.clients ?? {})]);
  return Object.fromEntries(
    [...ids].map((id) => {
      const flags = cfg.clients?.[id] ?? {};
      return [
        id,
        {
          provider: flags.provider ?? cfg.provider,
          contextCompaction: cfg.contextCompaction ?? null,
          compactsOnDemand: flags.compactsOnDemand ?? false,
          compactsItself: flags.compactsItself ?? false,
          modelAddressVariable: flags.modelAddressVariable ?? null,
          hasContextWindow: "contextWindow" in flags,
          wakesAfterBackgroundWork: "wakesAfterBackgroundWork" in flags,
          wakesAfterLostWork: flags.wakeAfterLostWork === true,
        },
      ];
    }),
  );
}

// ---------------------------------------------------------------- scripted provider events
const N = (method: string, params: any) => ({ method, params });
const T = (cfg: Cfg) => cfg.external;
const started = (cfg: Cfg, turnId: string, extra: any = {}) => N("turn/started", { threadId: T(cfg), turn: { id: turnId }, ...extra });
const completed = (cfg: Cfg, turnId: string, status = "completed", turn: any = {}) => N("turn/completed", { threadId: T(cfg), turn: { id: turnId, status, ...turn } });
const itemStarted = (cfg: Cfg, turnId: string, item: any, extra: any = {}) => N("item/started", { threadId: T(cfg), turnId, item, ...extra });
const itemCompleted = (cfg: Cfg, turnId: string, item: any, extra: any = {}) => N("item/completed", { threadId: T(cfg), turnId, item, ...extra });
const delta = (cfg: Cfg, turnId: string, itemId: string, text: string) => N("item/agentMessage/delta", { threadId: T(cfg), turnId, itemId, delta: text });
const reasoningDelta = (cfg: Cfg, turnId: string, itemId: string, text: string) => N("item/reasoning/summaryTextDelta", { threadId: T(cfg), turnId, itemId, delta: text });
const reasoningPart = (cfg: Cfg, turnId: string, itemId: string) => N("item/reasoning/summaryPartAdded", { threadId: T(cfg), turnId, itemId });
const errorEvent = (cfg: Cfg, turnId: string, message: string, error: any = {}, extra: any = {}) => N("error", { threadId: T(cfg), turnId, message, error: { message, ...error }, ...extra });
const message = (id: string, text: string, phase?: string) => ({ type: "agentMessage", id, text, ...(phase ? { phase } : {}) });
const command = (id: string, cmd: string, status: string, extra: any = {}) => ({ type: "commandExecution", id, command: cmd, status, cwd: "/work", commandActions: [], aggregatedOutput: status === "inProgress" ? null : "ok", exitCode: status === "inProgress" ? null : 0, ...extra });

function config(over: Partial<Cfg> & { text?: string } = {}): Cfg {
  const base = { agentId: "a1", pub: "pub-a1" };
  const text = over.text ?? "Please fix the bug";
  const d = delivery("d1", text, { status: "starting" });
  const cfg: Cfg = {
    provider: "codex",
    agentId: "a1",
    external: "ext-a1",
    pub: "pub-a1",
    deliveries: [delivery("d1", text, { status: "running", turnId: "t1" })],
    startingDeliveries: [d],
    snapshot: baseSnapshot(base, [userMessage("u1", text, "d1")]),
    hasCheckFinish: false,
    hasStepDetail: false,
    planLimit: 5,
    returns: {},
    ...over,
  };
  return cfg;
}

// ---------------------------------------------------------------- scenarios
export type Event =
  | { n: any; dt?: number; source?: string }
  | { fire: number; dt?: number }
  | { api: "interruptTurnsOf"; client: string; keepRecoverable?: boolean; dt?: number }
  | { api: "settleOrphanedTurn"; args: [string, string | null, string, "failed" | "interrupted"]; dt?: number }
  | { api: "trackItem"; args: [string, string]; dt?: number }
  | { api: "forgetAgent"; args: [string]; dt?: number }
  | { api: "requestNoUpdate"; args: [string, string, string, boolean]; dt?: number }
  | { api: "reportRoutineFailure"; args: [string, string, string, boolean]; dt?: number };
interface Scenario {
  name: string;
  cfg: Cfg;
  events: Event[];
}
const scenarios: Scenario[] = [];
const add = (name: string, cfg: Cfg, events: Event[]) => scenarios.push({ name, cfg, events });

// 1. plain answer with streaming deltas
{
  const cfg = config();
  add("answer-streamed", cfg, [
    { n: started(cfg, "t1"), dt: 10 },
    { n: itemStarted(cfg, "t1", message("msg1", "")), dt: 5 },
    { n: delta(cfg, "t1", "msg1", "Hello"), dt: 20 },
    { n: delta(cfg, "t1", "msg1", " world"), dt: 20 },
    { n: itemCompleted(cfg, "t1", message("msg1", "Hello world", "final_answer")), dt: 15 },
    { n: completed(cfg, "t1"), dt: 30 },
  ]);
}
// 2. answer without streaming, claude provider
{
  const cfg = config({ provider: "claude" });
  add("answer-claude", cfg, [
    { n: started(cfg, "t1") },
    { n: itemCompleted(cfg, "t1", message("msg1", "Done.")), dt: 40 },
    { n: completed(cfg, "t1"), dt: 10 },
  ]);
}
// 3. tool turn: shell read, search, then answer
{
  const cfg = config({ hasCheckFinish: true, hasStepDetail: true });
  const read = (status: string) =>
    command("cmd1", "cat src/a.ts", status, { commandActions: [{ type: "read", command: "cat src/a.ts", name: "a.ts", path: "src/a.ts" }] });
  add("tools-read-then-answer", cfg, [
    { n: started(cfg, "t1"), dt: 10 },
    { n: itemStarted(cfg, "t1", read("inProgress")), dt: 10 },
    { n: itemCompleted(cfg, "t1", read("completed")), dt: 50 },
    { n: itemStarted(cfg, "t1", command("cmd2", "npm test", "inProgress")), dt: 10 },
    { n: itemCompleted(cfg, "t1", command("cmd2", "npm test", "failed", { exitCode: 1 })), dt: 800 },
    { n: itemCompleted(cfg, "t1", message("msg1", "The tests fail.")), dt: 40 },
    { n: completed(cfg, "t1"), dt: 10 },
  ]);
}
// 4. reasoning and commentary before the answer
{
  const cfg = config();
  add("reasoning-then-answer", cfg, [
    { n: started(cfg, "t1") },
    { n: itemStarted(cfg, "t1", { type: "reasoning", id: "r1", summary: [], content: [] }), dt: 5 },
    { n: reasoningPart(cfg, "t1", "r1"), dt: 5 },
    { n: reasoningDelta(cfg, "t1", "r1", "Thinking"), dt: 20 },
    { n: reasoningPart(cfg, "t1", "r1"), dt: 5 },
    { n: reasoningDelta(cfg, "t1", "r1", "Second part"), dt: 20 },
    { n: itemCompleted(cfg, "t1", message("msg0", "Let me look.", "commentary")), dt: 30 },
    { n: itemCompleted(cfg, "t1", message("msg1", "All set.", "final_answer")), dt: 30 },
    { n: completed(cfg, "t1"), dt: 10 },
  ]);
}
// 5. failed turn with an error notification
{
  const cfg = config();
  add("failed-with-error", cfg, [
    { n: started(cfg, "t1") },
    { n: itemStarted(cfg, "t1", message("msg1", "")), dt: 5 },
    { n: delta(cfg, "t1", "msg1", "Partial"), dt: 5 },
    { n: errorEvent(cfg, "t1", "The server failed to respond."), dt: 100 },
    { n: completed(cfg, "t1", "failed"), dt: 10 },
  ]);
}
// 6. interrupted turn
{
  const cfg = config();
  add("interrupted", cfg, [
    { n: started(cfg, "t1") },
    { n: itemStarted(cfg, "t1", message("msg1", "")), dt: 5 },
    { n: delta(cfg, "t1", "msg1", "Working"), dt: 5 },
    { n: completed(cfg, "t1", "interrupted"), dt: 200 },
  ]);
}
// 7. token usage and a warning
{
  const cfg = config();
  add("usage-and-warning", cfg, [
    { n: started(cfg, "t1") },
    { n: N("thread/tokenUsage/updated", { threadId: T(cfg), turnId: "t1", tokenUsage: { modelContextWindow: 200000, last: { totalTokens: 12000 }, total: { totalTokens: 12000 } } }), dt: 30 },
    { n: N("warning", { threadId: T(cfg), message: "Something minor happened." }), dt: 10 },
    { n: itemCompleted(cfg, "t1", message("msg1", "Ok")), dt: 10 },
    { n: completed(cfg, "t1"), dt: 10 },
  ]);
}
// 8. unprompted turn (the provider starts its own turn), no delivery
{
  const cfg = config({ deliveries: [], startingDeliveries: [] });
  add("unprompted-wake", cfg, [
    { n: started(cfg, "t9", { unprompted: true, continues: ["t8"] }) },
    { n: itemCompleted(cfg, "t9", message("msg1", "A background job finished.")), dt: 20 },
    { n: completed(cfg, "t9"), dt: 10 },
  ]);
}

const more = await import("./whole-turn-scenarios");
more.addScenarios({ add, config, delivery, userMessage, baseSnapshot, queue, fail, N, T, started, completed, itemStarted, itemCompleted, delta, errorEvent, message, command });

// ---------------------------------------------------------------- run
const out_scenarios: any[] = [];
let failures = 0;
const only = process.argv[2];
for (const s of scenarios) {
  if (only && !s.name.includes(only)) continue;
  nowMs = Date.parse("2026-01-01T00:00:00.000Z");
  log = [];
  timerSeq = 0;
  timerCallbacks.clear();
  current = s.cfg;
  const rec = build(s.cfg);
  const events: any[] = [];
  const setup = {
    cfg: clone({ provider: s.cfg.provider, agentId: s.cfg.agentId, external: s.cfg.external, pub: s.cfg.pub, contextCompaction: s.cfg.contextCompaction ?? null, planLimit: s.cfg.planLimit, hasCheckFinish: s.cfg.hasCheckFinish, hasStepDetail: s.cfg.hasStepDetail }),
    clients: clientSetup(s.cfg),
    snapshot: blob(s.cfg.snapshot),
    startAt: nowMs,
  };
  log.length = 0;
  let error: string | null = null;
  for (const ev of s.events) {
    nowMs += ev.dt ?? 0;
    const start = log.length;
    let turnId = "";
    let result: any = null;
    try {
      if ("n" in ev) {
        turnId = ev.n.params?.turn?.id ?? ev.n.params?.turnId ?? "";
        await Effect.runPromise(rec.lifecycle.handleNotification(clone(ev.n), rec.clientFor(ev.source ?? "c1")) as never);
      } else if ("fire" in ev) {
        const callback = timerCallbacks.get(ev.fire);
        if (!callback) throw new Error(`no timer ${ev.fire}`);
        timerCallbacks.delete(ev.fire);
        callback();
      } else if (ev.api === "interruptTurnsOf") {
        await Effect.runPromise(rec.lifecycle.interruptTurnsOf(rec.clientFor(ev.client), { keepRecoverable: ev.keepRecoverable === true }) as never);
      } else if (ev.api === "settleOrphanedTurn") {
        turnId = ev.args[2];
        await Effect.runPromise((rec.lifecycle.settleOrphanedTurn as any)(...ev.args) as never);
      } else if (ev.api === "trackItem") {
        turnId = ev.args[1];
        rec.lifecycle.trackItem(...ev.args);
      } else if (ev.api === "forgetAgent") {
        rec.lifecycle.forgetAgent(...ev.args);
      } else if (ev.api === "requestNoUpdate") {
        turnId = ev.args[2];
        result = rec.lifecycle.requestNoUpdate(...ev.args);
      } else if (ev.api === "reportRoutineFailure") {
        turnId = ev.args[1];
        result = rec.lifecycle.reportRoutineFailure(...ev.args);
      }
      await settle();
    } catch (e: any) {
      error = String(e?.message ?? e);
    }
    events.push({
      ...("n" in ev ? { n: ev.n, source: ev.source ?? "c1" } : "fire" in ev ? { fire: ev.fire } : { api: ev.api, args: "args" in ev ? ev.args : [ev.client, ev.keepRecoverable === true] }),
      now: nowMs,
      result,
      calls: log.slice(start),
      probe: {
        turn: turnId,
        startedAt: rec.lifecycle.turnStartedAt(turnId),
        ended: rec.lifecycle.hasEnded(turnId),
        completing: rec.lifecycle.isCompleting(turnId),
        failed: [...rec.lifecycle.failedTurns()],
        lastEventAt: rec.lifecycle.lastEventAt(s.cfg.agentId),
      },
    });
    if (error) break;
  }
  if (error) {
    failures++;
    console.error(`scenario ${s.name} failed: ${error}`);
  }
  const final: Record<string, any> = {};
  for (const [k, v] of rec.snapshots) final[k] = blob(v);
  const first = s.events.find((e) => "n" in e) as any;
  const timing = rec.lifecycle.takeTurnTiming(first?.n.params?.turn?.id ?? "t1");
  out_scenarios.push({ name: s.name, setup, events, final, timing, error });
}

writeFileSync(only ? "/private/tmp/claude-501/s/091829126090/scratchpad/rtc2/whole-turn-only.json" : join(out, "whole-turn.json"), JSON.stringify({ blobs, scenarios: out_scenarios }));
const calls = out_scenarios.reduce((n, s) => n + s.events.reduce((m: number, e: any) => m + e.calls.length, 0), 0);
console.log("wrote whole-turn.json", out_scenarios.length, "scenarios,", calls, "calls,", blobs.length, "snapshots,", failures, "failures");
process.exit(0);
