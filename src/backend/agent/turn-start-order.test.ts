// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the fakes stand in for the lifecycle's dependencies and the sidecar client.
// biome-ignore-all lint/plugin: the fakes answer calls by name with plain records, like the whole-turn recorder.
import { Effect, Scope } from "effect";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RustRuntime } from "../../main/rust-bridge/runtime";
import { type ClientCaps, type CompactionStatus, ContextBudgetState, type TokenComparison } from "./context-budget";
import { rustBudget } from "./context-budget-port";
import { ContextCompaction } from "./context-compaction";
import { rustPlanContinuation } from "./plan-continuation-port";
import { TurnEventGate } from "./turn-event-gate";
import { TurnLifecycle } from "./turn-lifecycle";

type Entry = [string, ...unknown[]];

const AGENT = "a1";
const EXTERNAL = "ext-1";
const PUBLIC = "pub-1";

function plain(value: unknown): unknown {
  if (value === undefined) return null;
  if (typeof value === "function") return "$function";
  if (value instanceof Map) return Object.fromEntries([...value].map(([key, item]) => [key, plain(item)]));
  if (value instanceof Set) return [...value].map(plain);
  if (value instanceof Error) return { $error: value.message };
  if (Array.isArray(value)) return value.map(plain);
  if (value && typeof value === "object") {
    if ("$client" in value) return { $client: (value as { $client: string }).$client };
    return Object.fromEntries(
      Object.entries(value)
        .filter(([, item]) => typeof item !== "function")
        .map(([key, item]) => [key, plain(item)]),
    );
  }
  return value;
}

function world(log: Entry[]) {
  const record = (name: string, args: unknown[]) => log.push([name, ...args.map(plain)]);
  const dep = (prefix: string, table: Record<string, ["s" | "e", unknown]>) =>
    new Proxy(
      {},
      {
        get(_target, prop) {
          if (prop === "then" || typeof prop === "symbol") return undefined;
          const entry = table[prop];
          if (!entry)
            return () => {
              throw new Error(`unmodeled call ${prefix}.${prop}`);
            };
          const [kind, fallback] = entry;
          return (...args: unknown[]) => {
            record(`${prefix}.${prop}`, args);
            const answer = typeof fallback === "function" ? (fallback as (a: unknown[]) => unknown)(args) : fallback;
            return kind === "e" ? Effect.succeed(answer) : answer;
          };
        },
      },
    ) as never;
  const snapshot = { agentId: AGENT, threadId: PUBLIC, activeTurnId: null, revision: 0, messages: [] as unknown[] };
  const agent = { id: AGENT, workspacePath: "/work", provider: "codex", model: "m1", threadId: PUBLIC };
  const sync =
    (name: string, answer: unknown) =>
    (...args: unknown[]) => {
      record(name, args);
      return answer;
    };
  const store = {
    get: (id: string) => (id === AGENT ? agent : undefined),
    has: (id: string) => id === AGENT,
    updatePreview: (id: string, text: string) => {
      record("store.updatePreview", [id, text]);
      return Effect.void;
    },
    database: {
      usage: {
        readTurnTotals: sync("usage.readTurnTotals", null),
        turnModel: sync("usage.turnModel", null),
        recordSkillLoad: sync("usage.recordSkillLoad", undefined),
      },
      listProviderSessions: () => [],
      readActiveTurnId: sync("database.readActiveTurnId", null),
      readConversationMessages: sync("database.readConversationMessages", []),
      persistConversationChanges: sync("database.persistConversationChanges", 1),
    },
  };
  const mailbox = dep("mailbox", {
    useTaskRunsInProvider: ["s", undefined],
    findDeliveriesByTurn: ["s", []],
    startingDeliveriesForAgent: ["s", []],
    startingDeliveryForAgent: ["s", null],
    getDelivery: ["s", null],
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
  const conversation = {
    agentForThread: (external: string) => (external === EXTERNAL ? AGENT : undefined),
    publicThreadId: (_agentId: string, external: string) => (external === EXTERNAL ? PUBLIC : external),
    ensureSnapshot: () => snapshot,
    snapshotWithTurn: (_agentId: string, turnId: string) =>
      snapshot.activeTurnId === turnId ||
      snapshot.messages.some((message) => (message as { turnId?: string }).turnId === turnId)
        ? snapshot
        : undefined,
    setSnapshot: (_agentId: string, next: typeof snapshot) => {
      record("conversation.setSnapshot", [next]);
      Object.assign(snapshot, next);
    },
    publishConversation: (current: unknown) => record("conversation.publishConversation", [current]),
    emitConversation: (current: unknown, type?: string, detail?: unknown) =>
      record("conversation.emitConversation", [current, type, detail]),
    emitReplacedMessage: (current: unknown, id: string, type: string) =>
      record("conversation.emitReplacedMessage", [current, id, type]),
    isRoutineSession: () => false,
    isTaskThread: () => false,
    isExecutionThread: () => false,
    channelForThread: () => null,
    openClientFor: () => client,
    loadedClientFor: () => client,
    unloadThread: (external: string) => record("conversation.unloadThread", [external]),
    snapshotToUpdate: () => null,
  };
  const client = {
    $client: "c1",
    provider: "codex",
    request: (method: string, params: unknown) => {
      record("client.request", [method, params]);
      return Effect.succeed({});
    },
  };
  const hooks: Record<string, unknown> = {};
  const hookTable: Record<string, ["s" | "e", unknown]> = {
    emit: ["s", undefined],
    emitError: ["s", undefined],
    emitRuntimeSnapshot: ["s", undefined],
    scheduleDrain: ["s", undefined],
    steerAgentMessage: ["e", undefined],
    dropRefusedSession: ["e", undefined],
    listAgents: ["s", []],
    redactMcp: ["s", ([text]: unknown[]) => text],
    emitToolUsage: ["s", undefined],
    turnModel: ["s", "m1"],
    mayFailOver: ["s", false],
    backupReadyAt: ["s", null],
    backupsAtLimit: ["s", null],
    poolHasOtherAccount: ["s", false],
    mayContinueOnBackup: ["s", false],
    requeueChannelDelivery: ["e", true],
    keepChannelDelivery: ["e", true],
    quietRoutineDelivery: ["s", false],
    taskForThread: ["s", null],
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
  };
  const hookProxy = dep("hooks", hookTable) as Record<string, unknown>;
  for (const name of Object.keys(hookTable)) hooks[name] = hookProxy[name];
  const memoryChanges = dep("memories", { finishTurn: ["s", new Map()] }) as {
    finishTurn(...args: unknown[]): unknown;
  };
  const deps = {
    store,
    mailbox,
    mailboxSync,
    conversation,
    providers: dep("providers", {
      refreshUsageAfterLimit: ["e", undefined],
      applyPushedUsage: ["s", undefined],
      completeCodexLogin: ["e", undefined],
    }),
    memories: { finishTurn: (...args: unknown[]) => memoryChanges.finishTurn(...args) },
    instructions: dep("instructions", {
      startTurn: ["e", undefined],
      finishTurn: ["e", null],
      dropTurn: ["s", undefined],
    }),
    attention: dep("attention", {
      clearForTurn: ["s", undefined],
      hasAttentionFor: ["s", false],
      hasAttentionForTurn: ["s", false],
    }),
    browser: dep("browser", { endControl: ["s", undefined] }),
    images: dep("images", { handleItem: ["e", false], waitForOperations: ["e", undefined] }),
    deltas: dep("deltas", { buffer: ["s", undefined], flush: ["s", undefined], flushTurn: ["s", undefined] }),
    usageLimits: dep("usageLimits", {
      failureKey: ["s", null],
      reached: ["e", undefined],
      completed: ["e", undefined],
      failed: ["s", undefined],
    }),
    planContinuation: new Proxy(
      dep("planContinuation", {
        consider: ["e", null],
        afterFinishCheck: ["e", null],
        cancel: ["e", undefined],
        waitsForCheck: ["e", true],
        claim: ["e", null],
        afterProviderExit: ["e", null],
        afterFailedCompaction: ["e", null],
      }) as object,
      {
        get: (target, prop) => (prop === "limit" ? 5 : Reflect.get(target, prop)),
      },
    ),
    hooks,
  };
  return { deps, client, snapshot };
}

interface BudgetCall {
  threadId: string;
  agentId: string;
  turnId: string;
  usedTokens: number;
  contextWindow: number;
  windowTokens: number;
  nativeManaged: boolean;
  autoCompactAt?: number | null;
  estimated: boolean;
  characters: number;
  status: CompactionStatus;
  comparison?: TokenComparison;
  manual: boolean;
  hasReason: boolean;
  client?: ClientCaps | null;
  rotatesSession: boolean;
  completed: boolean;
}

/** A sidecar that answers each budget call like Rust (the TypeScript class that the recorded traces prove equal), late. */
function slowSidecar(delayMs: number) {
  const state = new ContextBudgetState();
  const answered: string[] = [];
  let open = 0;
  const knownTurns = ["t1", "t2"];
  const viewOf = (threadId: string) => {
    const heldBy = state.heldThreads(AGENT).includes(threadId) ? AGENT : null;
    if (state.phase(threadId) === null && heldBy === null) return null;
    return {
      phase: state.phase(threadId),
      turnId: knownTurns.find((turnId) => state.isCompactionTurn(threadId, turnId)) ?? null,
      heldBy,
      usedTokens: state.usedTokens(threadId),
      usedPercent: state.usedPercent(threadId),
      inputCharacters: state.contextInputCharacters(threadId),
      generation: state.generation(threadId),
    };
  };
  const apply = (name: string, p: BudgetCall): unknown => {
    switch (name) {
      case "updateBudget":
        state.updateBudget(p.threadId, p.usedTokens, p.contextWindow);
        return null;
      case "observeUsage":
        state.observeUsage(p.threadId, {
          usedTokens: p.usedTokens,
          windowTokens: p.windowTokens,
          nativeManaged: p.nativeManaged,
          autoCompactAt: p.autoCompactAt ?? null,
          estimated: p.estimated,
        });
        return null;
      case "beginTurn":
        state.beginTurn(p.threadId);
        return null;
      case "claimTurn":
        return state.claimTurn(p.agentId, p.threadId, p.turnId);
      case "expectInput":
        state.expectInput(p.threadId, p.characters);
        return null;
      case "retrying":
        return state.retrying(p.threadId);
      case "repeatsCompaction":
        return state.repeatsCompaction(p.threadId);
      case "observeCompaction":
        state.observeCompaction(p.threadId, p.status, p.comparison);
        return null;
      case "abandonCompaction":
        state.abandonCompaction(p.threadId);
        return null;
      case "reserve":
        return state.reserve(
          p.agentId,
          p.threadId,
          p.manual,
          p.turnId,
          p.hasReason,
          p.client ?? null,
          p.rotatesSession,
        );
      case "dropReservation":
        state.dropReservation(p.agentId, p.threadId, p.turnId);
        return null;
      case "clearHoldTurn":
        state.clearHoldTurn(p.threadId);
        return null;
      case "markCompacted":
        state.markCompacted(p.threadId);
        return null;
      case "rememberUsed":
        state.rememberUsed(p.threadId);
        return null;
      case "countFailure":
        state.countFailure(p.threadId);
        return null;
      case "finish":
        state.finish(p.agentId, p.threadId, p.completed);
        return null;
      case "abandon":
        state.abandon(p.agentId, p.threadId);
        return null;
      case "release":
        state.release(p.agentId, p.threadId);
        return null;
      case "replayUsageWhileCompacting":
        state.replayUsageWhileCompacting(p.threadId);
        return null;
      case "forgetThread":
        state.forgetThread(p.threadId);
        return null;
      case "endThread":
        state.endThread(p.threadId);
        return null;
      default:
        throw new Error(`unmodeled budget call ${name}`);
    }
  };
  const rpc = {
    async request(method: string, params: BudgetCall) {
      open += 1;
      try {
        await new Promise((resolve) => setTimeout(resolve, delayMs));
        const name = method.replace("runtime:contextBudget.", "");
        const result = apply(name, params);
        answered.push(name);
        return { result, errors: state.takeErrors(), views: { [params.threadId]: viewOf(params.threadId) } };
      } finally {
        open -= 1;
      }
    },
  };
  return { rpc, answered, busy: () => open > 0 };
}

type Step =
  | { notification: { method: string; params: Record<string, unknown> } }
  | { request: string; turn: string }
  | { lost: true };

const turnSteps: Step[] = [
  { notification: { method: "turn/started", params: { threadId: EXTERNAL, turn: { id: "t1" } } } },
  {
    notification: {
      method: "item/started",
      params: { threadId: EXTERNAL, turnId: "t1", item: { type: "agentMessage", id: "i1", text: "" } },
    },
  },
  {
    notification: {
      method: "item/agentMessage/delta",
      params: { threadId: EXTERNAL, turnId: "t1", itemId: "i1", delta: "Hel" },
    },
  },
  { request: "tool-1", turn: "t1" },
  {
    notification: {
      method: "item/completed",
      params: { threadId: EXTERNAL, turnId: "t1", item: { type: "agentMessage", id: "i1", text: "Hello" } },
    },
  },
  {
    notification: {
      method: "thread/tokenUsage/updated",
      params: {
        threadId: EXTERNAL,
        turnId: "t1",
        tokenUsage: { last: { totalTokens: 400 }, total: { totalTokens: 400 }, modelContextWindow: 1000 },
      },
    },
  },
  {
    notification: {
      method: "turn/completed",
      params: { threadId: EXTERNAL, turn: { id: "t1", status: "completed", items: [] } },
    },
  },
];

const secondTurnSteps: Step[] = [
  ...turnSteps,
  { notification: { method: "turn/started", params: { threadId: EXTERNAL, turn: { id: "t2" } } } },
  { request: "tool-2", turn: "t2" },
  {
    notification: {
      method: "item/completed",
      params: { threadId: EXTERNAL, turnId: "t2", item: { type: "agentMessage", id: "i2", text: "Again" } },
    },
  },
  {
    notification: {
      method: "turn/completed",
      params: { threadId: EXTERNAL, turn: { id: "t2", status: "completed", items: [] } },
    },
  },
];

const lostSteps: Step[] = [...turnSteps.slice(0, 3), { lost: true }];

async function settle(busy: () => boolean, size: () => number) {
  let quiet = 0;
  let last = -1;
  for (let round = 0; round < 400; round += 1) {
    await new Promise((resolve) => setTimeout(resolve, 10));
    quiet = busy() || size() !== last ? 0 : quiet + 1;
    last = size();
    if (quiet >= 5) return;
  }
  throw new Error("the turn did not settle");
}

async function runTurn(mode: "typescript" | "rust" | "rust without the gate", steps: Step[]) {
  const log: Entry[] = [];
  const { deps, client, snapshot } = world(log);
  const sidecar = mode === "typescript" ? null : slowSidecar(15);
  const eventGate = new TurnEventGate();
  const errors: string[] = [];
  const compaction = new ContextCompaction({
    store: { list: () => [], get: () => undefined, database: { activeProviderSession: () => null } } as never,
    providers: { clientForAgent: () => client, isReady: () => true } as never,
    emitError: (code: string) => errors.push(code),
    scheduleDrain: () => {},
    rotateSession: (() => Effect.succeed(null)) as never,
    loadSession: (() => Effect.succeed(true)) as never,
    rotatesSession: () => false,
    isStopping: () => false,
    budget: sidecar
      ? rustBudget(new RustRuntime(sidecar.rpc as never), mode === "rust" ? eventGate : undefined)
      : undefined,
  });
  const lifecycle = new TurnLifecycle({ ...deps, compaction, eventGate } as never);
  const scope = Scope.makeUnsafe();
  const races: { method: string; claimAnswered: boolean }[] = [];
  let running = 0;
  for (const step of steps) {
    if ("request" in step) {
      lifecycle.afterEarlierEvents(() =>
        log.push([
          "request",
          step.request,
          { started: lifecycle.turnStartedAt(step.turn) !== null, ended: lifecycle.hasEnded(step.turn) },
        ]),
      );
      continue;
    }
    if ("lost" in step) {
      running += 1;
      Effect.runFork(
        lifecycle
          .interruptTurnsOf(client as never, { keepRecoverable: true })
          .pipe(Effect.ensuring(Effect.sync(() => (running -= 1))), Effect.forkIn(scope, { startImmediately: true })),
      );
      continue;
    }
    const { notification } = step;
    races.push({ method: notification.method, claimAnswered: sidecar?.answered.includes("claimTurn") ?? true });
    if (notification.method === "item/agentMessage/delta") {
      lifecycle.handleStreamingDelta(notification as never);
      continue;
    }
    running += 1;
    Effect.runFork(
      lifecycle
        .handleNotification(notification as never, client as never)
        .pipe(Effect.ensuring(Effect.sync(() => (running -= 1))), Effect.forkIn(scope, { startImmediately: true })),
    );
  }
  await settle(
    () => running > 0 || (sidecar?.busy() ?? false),
    () => log.length,
  );
  return {
    log,
    races,
    errors,
    final: {
      startedAt: lifecycle.turnStartedAt("t1"),
      ended: lifecycle.hasEnded("t1"),
      completing: lifecycle.isCompleting("t1"),
      secondStartedAt: lifecycle.turnStartedAt("t2"),
      secondEnded: lifecycle.hasEnded("t2"),
      earliest: lifecycle.earliestRunningTurnStartedAt(),
      snapshot: plain(snapshot),
      phase: compaction.requested(EXTERNAL),
      usedPercent: compaction.usedPercent(EXTERNAL),
    },
  };
}

describe("turn events that arrive while the turn start waits for the Rust context budget", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date("2026-01-01T00:00:00.000Z"));
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("are taken in arrival order after the start, so the turn ends as with the TypeScript budget", async () => {
    const typescript = await runTurn("typescript", turnSteps);
    const rust = await runTurn("rust", turnSteps);
    expect(rust.races.filter((race) => !race.claimAnswered).map((race) => race.method)).toEqual([
      "turn/started",
      "item/started",
      "item/agentMessage/delta",
      "item/completed",
      "thread/tokenUsage/updated",
      "turn/completed",
    ]);
    expect(typescript.final.startedAt).toBeNull();
    expect(typescript.final.ended).toBe(true);
    expect(rust.final).toEqual(typescript.final);
    expect(rust.errors).toEqual(typescript.errors);
    expect(rust.log).toEqual(typescript.log);
    expect(rust.log.filter(([name]) => name === "request")).toEqual([
      ["request", "tool-1", { started: true, ended: false }],
    ]);
  });

  it("keep a second turn of the same burst in order too", async () => {
    const typescript = await runTurn("typescript", secondTurnSteps);
    const rust = await runTurn("rust", secondTurnSteps);
    expect(typescript.final.secondEnded).toBe(true);
    expect(typescript.final.secondStartedAt).toBeNull();
    expect(rust.final).toEqual(typescript.final);
    expect(rust.errors).toEqual(typescript.errors);
    expect(rust.log).toEqual(typescript.log);
    expect(rust.log.filter(([name]) => name === "request")).toEqual([
      ["request", "tool-1", { started: true, ended: false }],
      ["request", "tool-2", { started: true, ended: false }],
    ]);
  });

  it("end a turn whose provider is lost while its start waits for the Rust context budget", async () => {
    const typescript = await runTurn("typescript", lostSteps);
    const rust = await runTurn("rust", lostSteps);
    expect(typescript.final.startedAt).toBeNull();
    expect(typescript.final.earliest).toBeNull();
    expect(rust.final).toEqual(typescript.final);
    expect(rust.errors).toEqual(typescript.errors);
    expect(rust.log).toEqual(typescript.log);
    const ungated = await runTurn("rust without the gate", lostSteps);
    expect(ungated.final.startedAt).not.toBeNull();
  });

  it("without the gate, the same burst leaves the turn running (the race that the gate closes)", async () => {
    const typescript = await runTurn("typescript", turnSteps);
    const ungated = await runTurn("rust without the gate", turnSteps);
    expect(ungated.final.startedAt).not.toBeNull();
    expect(ungated.final.earliest).not.toBeNull();
    expect(ungated.final).not.toEqual(typescript.final);
  });
});

describe("TurnEventGate", () => {
  const later = <A>(value: A, ms = 5) =>
    Effect.promise(() => new Promise<A>((resolve) => setTimeout(() => resolve(value), ms)));
  const tick = () => new Promise((resolve) => setTimeout(resolve, 20));

  it("runs work at once while nothing waits for Rust", () => {
    const gate = new TurnEventGate();
    const ran: string[] = [];
    expect(gate.hold(() => ran.push("held"))).toBe(false);
    expect(ran).toEqual([]);
  });

  it("holds work while a Rust call is out and runs it in order after the caller went on", async () => {
    const gate = new TurnEventGate();
    const order: string[] = [];
    const caller = Effect.runPromise(
      Effect.gen(function* () {
        order.push("caller sends");
        const answer = yield* gate.around(later("answer"));
        order.push(`caller got ${answer}`);
        order.push("caller goes on");
      }),
    );
    expect(gate.hold(() => order.push("event 1"))).toBe(true);
    expect(gate.hold(() => order.push("event 2"))).toBe(true);
    await caller;
    await tick();
    expect(order).toEqual(["caller sends", "caller got answer", "caller goes on", "event 1", "event 2"]);
    expect(gate.hold(() => order.push("event 3"))).toBe(false);
  });

  it("waits for every call that is out, also when one fails", async () => {
    const gate = new TurnEventGate();
    const order: string[] = [];
    const first = Effect.runPromiseExit(gate.around(later("a", 5)));
    const second = Effect.runPromiseExit(gate.around(Effect.die(new Error("gone")).pipe(Effect.delay(80))));
    gate.hold(() => order.push("event"));
    await first;
    await tick();
    expect(order).toEqual([]);
    await second;
    await tick();
    expect(order).toEqual(["event"]);
  });

  it("holds the rest again when a released event starts a new call", async () => {
    const gate = new TurnEventGate();
    const order: string[] = [];
    const start = (name: string) => () => {
      order.push(`${name} starts`);
      void Effect.runPromise(
        gate.around(later(name)).pipe(Effect.tap(() => Effect.sync(() => order.push(`${name} ends`)))),
      );
    };
    const event = (name: string) => () => {
      if (!gate.hold(event(name))) order.push(name);
    };
    void Effect.runPromise(gate.around(later("first")));
    gate.hold(start("second"));
    gate.hold(event("event"));
    await tick();
    await tick();
    expect(order).toEqual(["second starts", "second ends", "event"]);
  });

  it("lets an Effect wait until the held work ran", async () => {
    const gate = new TurnEventGate();
    const order: string[] = [];
    const call = Effect.runPromise(gate.around(later("answer")));
    gate.hold(() => order.push("event"));
    const waiting = Effect.runPromise(gate.settled.pipe(Effect.tap(() => Effect.sync(() => order.push("waiter")))));
    await call;
    await waiting;
    expect(order).toEqual(["event", "waiter"]);
    await Effect.runPromise(gate.settled);
  });

  it("drops held events but lets waiters go on when it is cleared", async () => {
    const gate = new TurnEventGate();
    const order: string[] = [];
    const call = Effect.runPromise(gate.around(later("answer")));
    gate.hold(() => order.push("event"));
    gate.afterHeld(() => order.push("request"));
    const waiting = Effect.runPromise(gate.settled.pipe(Effect.tap(() => Effect.sync(() => order.push("waiter")))));
    gate.clear();
    await waiting;
    await call;
    await tick();
    expect(order).toEqual(["request", "waiter"]);
  });

  it("is opened by the Rust plan continuation port", async () => {
    const gate = new TurnEventGate();
    let answer: (value: unknown) => void = () => undefined;
    const rpc = {
      request: () => new Promise((resolve) => (answer = resolve)),
    };
    const plan = rustPlanContinuation(new RustRuntime(rpc as never), 5, gate);
    const waiting = Effect.runPromise(plan.waitsForCheck("a1", null));
    const order: string[] = [];
    expect(gate.hold(() => order.push("event"))).toBe(true);
    answer(true);
    await waiting;
    await tick();
    expect(order).toEqual(["event"]);
  });
});
