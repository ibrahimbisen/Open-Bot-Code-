// biome-ignore-all lint: fixture recorder script, run by hand with bun.
// Drain-scheduler recorder (RT-C). Records tests/fixtures/drain-scheduler.json from the REAL DrainScheduler: scheduling and holds
// (scheduleDrain(s), the hold checks, slot waiters, the idle part of drainLane). Every call to its dependencies is logged in order
// with its answer. Answers come from the scenario's `answers` table: key `dep.method|arg|arg` (an object argument counts by its `id`)
// or `dep.method`, else a default. Scenarios never reach `startDelivery` (the queue is empty when a lane runs).
// Run from the repo root:  bun crates/runtime/tools/record-drain-scheduler.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const { DrainScheduler } = await import("../../../src/backend/agent/drain-scheduler");
const { setPersonAccountsSource } = await import("../../../src/backend/agent/person-accounts");

const plain = (v: any): any => {
  if (v === undefined) return null;
  if (v instanceof Map) return Object.fromEntries([...v].map(([k, x]) => [k, plain(x)]));
  if (v instanceof Set) return [...v].map(plain);
  if (Array.isArray(v)) return v.map(plain);
  if (v && typeof v === "object")
    return Object.fromEntries(
      Object.entries(v)
        .filter(([, x]) => typeof x !== "function")
        .map(([k, x]) => [k, plain(x)]),
    );
  return v;
};
let log: any[] = [];
// During the microtasks after an operation (the lanes that were scheduled run) the queue is empty, so a lane never reaches startDelivery.
let syncPhase = true;
const MAIN = "a1";
const CHANNEL = "\u0001channel:";
const MESSAGING = "\u0001messaging";

// kind: s sync, e effect, m answer object becomes a Map, x effect or null (answer truthy: an Effect)
const TABLE: Record<string, [string, any]> = {
  "store.list": ["s", []],
  "store.get": ["s", null],
  "mailbox.channelLanes": ["s", []],
  "mailbox.laneActive": ["s", false],
  "mailbox.nextQueued": ["s", null],
  "mailbox.queuedTaskIds": ["s", []],
  "mailbox.sideLanes": ["s", []],
  "mailbox.laneQueuedIds": ["s", []],
  "mailbox.getDelivery": ["s", null],
  "mailboxSync.emitQueue": ["s", null],
  "conversation.workingChannelSnapshots": ["s", []],
  "conversation.channelForThread": ["s", null],
  "conversation.workingTaskSnapshots": ["s", []],
  "conversation.activeSnapshots": ["m", {}],
  "conversation.isSideThread": ["s", false],
  "conversation.isExecutionThread": ["s", false],
  "conversation.isTaskThread": ["s", false],
  "conversation.workingSnapshot": ["s", null],
  "conversation.publicThreadId": ["p", null],
  "providers.isReady": ["s", true],
  "providers.isReplacingCli": ["s", false],
  "providers.reloadPending": ["s", false],
  "providers.runningAgentClient": ["s", null],
  "providers.configRevision": ["s", 1],
  "providers.agentClientCurrent": ["s", true],
  "providers.signInRequired": ["s", false],
  "duplication.mayDrain": ["s", true],
  "profileSave.mayDrain": ["s", true],
  "compaction.heldThreads": ["s", []],
  "routines.mayDrain": ["s", true],
  "memory.mayDrain": ["s", true],
  "memory.held": ["s", null],
  "memory.turnLimit": ["s", null],
  "usageLimits.mayDrain": ["s", true],
  "usageLimits.mayTry": ["s", true],
  "tasks.threadId": ["t", null],
  "tasks.openTaskIds": ["s", []],
  "tasks.limit": ["s", 2],
  "tasks.oneTurnAtATime": ["s", false],
  "channels.mayDrain": ["s", true],
  "channels.store.assignmentForDelivery": ["s", null],
  "messaging.inMessagingLane": ["s", false],
  "messaging.ownsDelivery": ["s", false],
  "hooks.isDeleting": ["s", false],
  "hooks.isStopping": ["s", false],
  "hooks.pendingRuntimeWaits": ["s", false],
  "hooks.servesModel": ["s", true],
  "hooks.runsAgainAfterEmptyAnswer": ["s", false],
  "routines.runsTooFarApartForLongCache": ["s", false],
  "hooks.followUsageLimit": ["s", false],
  "hooks.followPendingRuntime": ["s", false],
  "hooks.settleStaleTaskTurns": ["s", null],
  "hooks.signInWait": ["s", null],
  "hooks.startRequestedNewChat": ["e", null],
  "hooks.staleTurnSettlement": ["x", false],
  "hooks.orphanedDeliveryRecovery": ["x", false],
  "personAccounts.mayStart": ["s", true],
};

interface Scenario {
  name: string;
  answers: Record<string, any>;
  agents: any[];
  ops: any[];
}
const keyOf = (args: any[]) =>
  args.map((a) => (a && typeof a === "object" ? (a.id ?? JSON.stringify(a)) : String(a))).join("|");

function build(s: Scenario) {
  const answer = (name: string, args: any[]) => {
    if (name === "mailbox.nextQueued" && !syncPhase) return null;
    const withArgs = `${name}|${keyOf(args)}`;
    if (withArgs in s.answers) return s.answers[withArgs];
    if (name in s.answers) return s.answers[name];
    const [kind, fallback] = TABLE[name];
    if (name === "store.list") return s.agents;
    if (name === "store.get") return s.agents.find((a) => a.id === args[0]) ?? null;
    if (kind === "p") return args[1];
    if (kind === "t") return `thread-${args[0]}`;
    return fallback;
  };
  const dep = (prefix: string, methods: string[]) => {
    const target: any = {};
    for (const method of methods) {
      const name = `${prefix}.${method}`;
      const [kind] = TABLE[name];
      target[method] = (...args: any[]) => {
        const ret = answer(name, args);
        // A Map answer is logged as its entries (`[key, value]` pairs), as the host port answers it.
        log.push({
          k: name,
          a: args.map(plain),
          r: plain(kind === "x" ? !!ret : kind === "m" ? Object.entries(ret ?? {}) : ret),
        });
        if (kind === "e") return Effect.succeed(ret);
        if (kind === "m") return new Map(Object.entries(ret ?? {}));
        if (kind === "x") return ret ? Effect.void : null;
        return ret;
      };
    }
    return target;
  };
  const mailbox = dep("mailbox", [
    "channelLanes",
    "laneActive",
    "nextQueued",
    "queuedTaskIds",
    "sideLanes",
    "laneQueuedIds",
    "getDelivery",
  ]);
  const channels = { ...dep("channels", ["mayDrain"]), store: dep("channels.store", ["assignmentForDelivery"]) };
  setPersonAccountsSource(
    new Proxy(dep("personAccounts", ["mayStart"]), {
      get: (t, p: any) =>
        p in t
          ? t[p]
          : () => {
              throw new Error(`unmodeled personAccounts.${String(p)}`);
            },
    }) as any,
  );
  return new DrainScheduler({
    store: dep("store", ["list", "get"]),
    mailbox,
    mailboxSync: dep("mailboxSync", ["emitQueue"]),
    conversation: dep("conversation", [
      "workingChannelSnapshots",
      "channelForThread",
      "workingTaskSnapshots",
      "activeSnapshots",
      "isSideThread",
      "isExecutionThread",
      "isTaskThread",
      "workingSnapshot",
      "publicThreadId",
    ]),
    providers: dep("providers", [
      "isReady",
      "isReplacingCli",
      "reloadPending",
      "runningAgentClient",
      "configRevision",
      "agentClientCurrent",
      "signInRequired",
    ]),
    duplication: dep("duplication", ["mayDrain"]),
    profileSave: dep("profileSave", ["mayDrain"]),
    compaction: dep("compaction", ["heldThreads"]),
    routines: dep("routines", ["mayDrain", "runsTooFarApartForLongCache"]),
    threads: {} as any,
    memory: dep("memory", ["mayDrain", "held", "turnLimit"]),
    usageLimits: dep("usageLimits", ["mayDrain", "mayTry"]),
    planContinuation: {} as any,
    tasks: { ...dep("tasks", ["threadId", "openTaskIds", "limit", "oneTurnAtATime"]) } as any,
    hooks: dep("hooks", [
      "isDeleting",
      "isStopping",
      "pendingRuntimeWaits",
      "servesModel",
      "runsAgainAfterEmptyAnswer",
      "followUsageLimit",
      "followPendingRuntime",
      "settleStaleTaskTurns",
      "signInWait",
      "startRequestedNewChat",
      "staleTurnSettlement",
      "orphanedDeliveryRecovery",
    ]) as any,
    channels: channels as any,
    messaging: dep("messaging", ["inMessagingLane", "ownsDelivery"]) as any,
  } as any);
}

const flush = async () => {
  for (let i = 0; i < 4; i++) await new Promise((r) => setImmediate(r));
};

const codex = { id: "a1", name: "Mia", provider: "codex", model: "m1", threadId: "pub-a1", workspacePath: "/work" };
const claude = { id: "a2", name: "Noah", provider: "claude", model: "m2", threadId: "pub-a2", workspacePath: "/work" };
const queued = (id: string, kind = "user", createdAt = "2026-01-01T00:00:00.000Z") => ({
  delivery: { id, sender: { kind }, createdAt, status: "queued", recipientAgentId: "a1" },
});
const active = (agent: string, threadId: string, turn = "t1") => ({
  [agent]: { agentId: agent, threadId, activeTurnId: turn },
});

const scenarios: Scenario[] = [];
const add = (name: string, answers: Record<string, any>, ops: any[], agents = [codex]) =>
  scenarios.push({ name, answers, agents, ops });

add("idle-main", {}, [
  { op: "scheduleDrain", agent: "a1" },
  { op: "mayDrain", agent: "a1" },
  { op: "ownChatHold", agent: "a1" },
]);
add("stopping", { "hooks.isStopping": true }, [{ op: "scheduleDrain", agent: "a1" }]);
add("deleting", { "hooks.isDeleting": true, "mailbox.nextQueued": queued("d1") }, [
  { op: "scheduleDrain", agent: "a1" },
  { op: "ownChatHold", agent: "a1" },
]);
add("borrow-wait", { "personAccounts.mayStart": false, "mailbox.nextQueued": queued("d1") }, [
  { op: "scheduleDrain", agent: "a1" },
]);
add(
  "active-turn-settles",
  {
    "conversation.activeSnapshots": active("a1", "pub-a1"),
    "mailbox.nextQueued": queued("d1"),
    "hooks.staleTurnSettlement": true,
    "conversation.workingSnapshot": { threadId: "pub-a1", activeTurnId: "t1" },
  },
  [
    { op: "scheduleDrain", agent: "a1" },
    { op: "scheduleDrain", agent: "a1" },
    { op: "ownChatHold", agent: "a1" },
  ],
);
add(
  "active-turn-side-thread",
  { "conversation.activeSnapshots": active("a1", "side-1"), "conversation.isSideThread|side-1": true },
  [
    { op: "ownChatHold", agent: "a1" },
    { op: "messagingTurnActive", agent: "a1" },
  ],
);
add(
  "messaging-turn",
  {
    "conversation.activeSnapshots": active("a1", "msg-1"),
    "conversation.isExecutionThread|msg-1": true,
    "messaging.inMessagingLane|a1|msg-1": true,
  },
  [
    { op: "messagingTurnActive", agent: "a1" },
    { op: "ownChatHold", agent: "a1" },
  ],
);
add("session-settings", { "mailbox.nextQueued": queued("d1") }, [
  { op: "holdSettings", agent: "a1", id: "h1" },
  { op: "holdSettings", agent: "a1", id: "h2" },
  { op: "scheduleDrain", agent: "a1" },
  { op: "releaseSettings", id: "h1" },
  { op: "releaseSettings", id: "h1" },
  { op: "releaseSettings", id: "h2" },
]);
add(
  "one-turn",
  {
    "tasks.oneTurnAtATime": true,
    "tasks.openTaskIds": ["t9"],
    "mailbox.laneActive|a1|t9": true,
    "mailbox.nextQueued|a1|null": queued("d1"),
  },
  [
    { op: "scheduleDrain", agent: "a1" },
    { op: "ownChatHold", agent: "a1" },
  ],
);
add(
  "task-lanes",
  {
    "tasks.openTaskIds": ["t8", "t9"],
    "mailbox.queuedTaskIds": ["t8"],
    "mailbox.nextQueued|a1|t8": queued("d8"),
    "mailbox.laneActive|a1|t9": true,
    "tasks.limit": 1,
  },
  [
    { op: "scheduleDrain", agent: "a1" },
    { op: "taskHold", agent: "a1", task: "t8" },
    { op: "taskHold", agent: "a1", task: "t7" },
  ],
);
add(
  "task-closed",
  { "mailbox.nextQueued|a1|t8": queued("d8"), "tasks.threadId|t8": null, "mailbox.queuedTaskIds": ["t8"] },
  [
    { op: "taskHold", agent: "a1", task: "t8" },
    { op: "scheduleDrain", agent: "a1" },
  ],
);
add(
  "task-turn-active",
  {
    "mailbox.nextQueued|a1|t8": queued("d8"),
    "tasks.openTaskIds": ["t8"],
    "conversation.workingTaskSnapshots": [{ threadId: "thread-t8", activeTurnId: "x1" }],
  },
  [{ op: "taskHold", agent: "a1", task: "t8" }],
);
add(
  "channel-lanes",
  {
    "mailbox.channelLanes": [`${CHANNEL}c1`],
    "conversation.workingChannelSnapshots": [{ threadId: "ch-2", activeTurnId: "t5" }],
    "conversation.channelForThread|ch-2": "c2",
    "mailbox.laneActive": false,
    "hooks.staleTurnSettlement": true,
  },
  [
    { op: "channelTurnFull", agent: "a1", channel: "c1" },
    { op: "channelTurnFull", agent: "a1", channel: "c3" },
    { op: "channelTurnLimit", agent: "a1" },
  ],
);
add(
  "channel-side-lane",
  {
    "mailbox.sideLanes": [`${CHANNEL}c1`],
    "mailbox.nextQueued|a1|\u0001channel:c1": queued("dc"),
    "mailbox.channelLanes": [`${CHANNEL}c1`, `${CHANNEL}c2`],
    "mailbox.laneActive|a1|\u0001channel:c2": true,
    "tasks.limit": 2,
  },
  [
    { op: "scheduleDrain", agent: "a1" },
    { op: "taskHold", agent: "a1", task: `${CHANNEL}c1` },
  ],
);
add(
  "messaging-lane",
  {
    "mailbox.sideLanes": [MESSAGING],
    "mailbox.nextQueued|a1|\u0001messaging": queued("dm"),
    "conversation.activeSnapshots": active("a1", "msg-1"),
    "conversation.isExecutionThread|msg-1": true,
    "messaging.inMessagingLane|a1|msg-1": true,
  },
  [
    { op: "scheduleDrain", agent: "a1" },
    { op: "taskHold", agent: "a1", task: MESSAGING },
  ],
);
add(
  "providers-not-ready",
  { "providers.isReady": false, "mailbox.nextQueued": queued("d1"), "mailbox.nextQueued|a1|t1": queued("d2") },
  [
    { op: "scheduleDrain", agent: "a1" },
    { op: "taskHold", agent: "a1", task: "t1" },
  ],
);
add(
  "cli-replaced",
  { "providers.isReplacingCli|codex": true, "mailbox.nextQueued|a1|t1": queued("d2"), "tasks.openTaskIds": ["t1"] },
  [{ op: "taskHold", agent: "a1", task: "t1" }],
);
add(
  "cli-replaced-unknown-agent",
  { "providers.isReplacingCli|mistral": true, "mailbox.nextQueued|zz|t1": queued("d2") },
  [{ op: "taskHold", agent: "zz", task: "t1" }],
);
add(
  "endpoint-reload",
  {
    "providers.reloadPending|codex": true,
    "providers.runningAgentClient": { id: "client-1" },
    "hooks.servesModel|m1|codex|null": true,
    "hooks.servesModel|m1|codex|1": false,
    "mailbox.nextQueued|a1|t1": queued("d2"),
  },
  [
    { op: "awaitsEndpointReload", agent: "a1" },
    { op: "taskHold", agent: "a1", task: "t1" },
    { op: "awaitsEndpointReload", agent: "zz" },
  ],
);
add("endpoint-no-client", { "providers.reloadPending|codex": true }, [{ op: "awaitsEndpointReload", agent: "a1" }]);
add(
  "agent-client-changing",
  {
    "providers.agentClientCurrent|a1": false,
    "tasks.openTaskIds": ["t9"],
    "mailbox.laneActive|a1|t9": true,
    "mailbox.nextQueued": queued("d1"),
  },
  [{ op: "scheduleDrain", agent: "a1" }],
);
add(
  "sign-in",
  { "providers.signInRequired|codex": true, "mailbox.nextQueued": queued("d1"), "hooks.followPendingRuntime": true },
  [
    { op: "scheduleDrain", agent: "a1" },
    { op: "scheduleDrain", agent: "a1", follow: false },
  ],
);
add(
  "sign-in-owned",
  {
    "providers.signInRequired|codex": true,
    "mailbox.nextQueued": queued("d1"),
    "channels.store.assignmentForDelivery|d1": { channelId: "c1" },
  },
  [{ op: "scheduleDrain", agent: "a1" }],
);
add("sign-in-empty-queue", { "providers.signInRequired|codex": true }, [{ op: "scheduleDrain", agent: "a1" }]);
add("channel-gate", { "tasks.oneTurnAtATime": true, "channels.mayDrain": false, "mailbox.nextQueued": queued("d1") }, [
  { op: "scheduleDrain", agent: "a1" },
]);
add("profile-save", { "profileSave.mayDrain": false, "mailbox.nextQueued": queued("d1") }, [
  { op: "scheduleDrain", agent: "a1" },
]);
add("duplication", { "duplication.mayDrain": false, "mailbox.nextQueued": queued("d1") }, [
  { op: "scheduleDrain", agent: "a1" },
]);
add("routine", { "routines.mayDrain": false, "mailbox.nextQueued": queued("d1") }, [
  { op: "scheduleDrain", agent: "a1" },
]);
add(
  "usage-limit",
  {
    "usageLimits.mayDrain": false,
    "usageLimits.mayTry": false,
    "hooks.followUsageLimit": true,
    "mailbox.nextQueued": queued("d1"),
  },
  [
    { op: "scheduleDrain", agent: "a1" },
    { op: "scheduleDrain", agent: "a1", follow: false },
  ],
);
add(
  "usage-limit-may-try",
  { "usageLimits.mayDrain": false, "usageLimits.mayTry": true, "hooks.followUsageLimit": true },
  [
    { op: "scheduleDrain", agent: "a1" },
    { op: "ownChatHold", agent: "a1" },
  ],
);
add("pending-runtime", { "hooks.pendingRuntimeWaits": true, "mailbox.nextQueued": queued("d1") }, [
  { op: "scheduleDrain", agent: "a1" },
  { op: "ownChatHold", agent: "a1" },
]);
add(
  "compaction-main",
  {
    "compaction.heldThreads": ["ext-1"],
    "conversation.publicThreadId|a1|ext-1": "pub-a1",
    "mailbox.nextQueued": queued("d1"),
  },
  [
    { op: "scheduleDrain", agent: "a1" },
    { op: "ownChatHold", agent: "a1" },
  ],
);
add(
  "compaction-lanes",
  {
    "compaction.heldThreads": ["ext-1", "ext-2", "ext-3"],
    "conversation.publicThreadId|a1|ext-1": "task-thread",
    "conversation.isTaskThread|task-thread": true,
    "conversation.publicThreadId|a1|ext-2": "ch-thread",
    "conversation.channelForThread|ch-thread": "c1",
    "conversation.publicThreadId|a1|ext-3": "msg-thread",
    "messaging.inMessagingLane|a1|msg-thread": true,
    "tasks.openTaskIds": ["t8"],
    "tasks.threadId|t8": "task-thread",
    "mailbox.nextQueued|a1|t8": queued("d8"),
    "mailbox.channelLanes": [`${CHANNEL}c1`],
  },
  [
    { op: "taskHold", agent: "a1", task: "t8" },
    { op: "taskHold", agent: "a1", task: `${CHANNEL}c1` },
    { op: "ownChatHold", agent: "a1" },
  ],
);
add("machine-memory", { "memory.mayDrain": false, "mailbox.nextQueued": queued("d1") }, [
  { op: "scheduleDrain", agent: "a1" },
  { op: "taskHold", agent: "a1", task: "t1" },
]);
add(
  "machine-slots",
  {
    "memory.turnLimit": 1,
    "tasks.openTaskIds": ["t9"],
    "mailbox.laneActive|a1|t9": true,
    "mailbox.nextQueued|a1|null": queued("d1"),
    "mailbox.nextQueued|a1|t9": queued("d9"),
  },
  [{ op: "scheduleDrain", agent: "a1" }, { op: "taskHold", agent: "a1", task: "t9" }, { op: "retrySlotWaiters" }],
);
add(
  "machine-slots-order",
  {
    "memory.turnLimit": 1,
    "mailbox.nextQueued|a1|null": queued("d1", "routine", "2026-01-01T00:00:05.000Z"),
    "mailbox.nextQueued|a2|null": queued("d2", "user", "2026-01-01T00:00:09.000Z"),
    "mailbox.laneActive|a1|t9": false,
  },
  [{ op: "scheduleDrains", agents: ["a1", "a2"] }, { op: "retrySlotWaiters" }],
  [codex, claude],
);
add(
  "forget-agent",
  {
    "memory.turnLimit": 1,
    "mailbox.nextQueued|a1|null": queued("d1"),
    "tasks.openTaskIds": ["t9"],
    "mailbox.laneActive|a1|t9": true,
  },
  [
    { op: "scheduleDrain", agent: "a1" },
    { op: "forgetAgent", agent: "a1" },
  ],
);
add("drain-agent", {}, [{ op: "drainAgent", agent: "a1" }]);
add("drain-agent-held", { "hooks.isDeleting": true, "mailbox.nextQueued": queued("d1") }, [
  { op: "drainAgent", agent: "a1" },
  { op: "drainAgent", agent: "a1" },
]);
add(
  "drain-recovers-idle-lane",
  { "mailbox.laneActive": true, "hooks.orphanedDeliveryRecovery": true, "conversation.activeSnapshots": {} },
  [
    { op: "scheduleDrain", agent: "a1" },
    { op: "drainAgent", agent: "a1" },
  ],
);
add(
  "side-lane-idle",
  { "mailbox.queuedTaskIds": ["t8"], "mailbox.nextQueued|a1|t8": queued("d8"), "tasks.openTaskIds": ["t8"] },
  [{ op: "scheduleDrain", agent: "a1" }],
);

const result: any[] = [];
let failures = 0;
for (const s of scenarios) {
  log = [];
  const scheduler: any = build(s);
  const holds = new Map<string, () => void>();
  const ops: any[] = [];
  for (const op of s.ops) {
    log = [];
    let value: any = null;
    let error: string | null = null;
    try {
      syncPhase = true;
      if (op.op === "scheduleDrain") scheduler.scheduleDrain(op.agent, op.follow ?? true);
      else if (op.op === "scheduleDrains") scheduler.scheduleDrains(op.agents);
      else if (op.op === "mayDrain") value = scheduler.mayDrain(op.agent);
      else if (op.op === "ownChatHold") value = scheduler.ownChatHold(op.agent);
      else if (op.op === "taskHold") value = scheduler.taskHold(op.agent, op.task);
      else if (op.op === "channelTurnFull") value = scheduler.channelTurnFull(op.agent, op.channel);
      else if (op.op === "channelTurnLimit") value = scheduler.channelTurnLimit(op.agent);
      else if (op.op === "messagingTurnActive") value = scheduler.messagingTurnActive(op.agent);
      else if (op.op === "awaitsEndpointReload") value = scheduler.awaitsEndpointReload(op.agent);
      else if (op.op === "holdSettings") {
        holds.set(op.id, scheduler.holdSessionSettings(op.agent));
        value = scheduler.holdsSessionSettings(op.agent);
      } else if (op.op === "releaseSettings") holds.get(op.id)?.();
      else if (op.op === "retrySlotWaiters") scheduler.retrySlotWaiters();
      else if (op.op === "forgetAgent") scheduler.forgetAgent(op.agent);
      else if (op.op === "drainAgent") await Effect.runPromise(scheduler.drainAgent(op.agent));
      syncPhase = false;
      await flush();
      syncPhase = true;
      if (op.op === "holdSettings" || op.op === "releaseSettings")
        value = scheduler.holdsSessionSettings(op.agent ?? "a1");
    } catch (e: any) {
      error = String(e?.message ?? e);
      failures++;
      console.error(`scenario ${s.name} op ${op.op} failed: ${error}`);
    }
    ops.push({ op, calls: log, result: value === undefined ? null : value, error });
  }
  scheduler.dispose();
  result.push({ name: s.name, agents: s.agents, ops });
}
writeFileSync(join(out, "drain-scheduler.json"), JSON.stringify({ scenarios: result }));
console.log(
  `wrote drain-scheduler.json ${result.length} scenarios, ${result.reduce((n, s) => n + s.ops.reduce((m: number, o: any) => m + o.calls.length, 0), 0)} calls, ${failures} failures`,
);
