// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/queue-steer.json from the REAL QueueControls.steer with logging fakes for the store,
// providers, endpoints, conversation, mailbox, mailbox sync, drain, routines and hooks. The imported helpers that the
// Rust port takes as ports (agentSteersTurns, deliveryPromptInput, promptMessage) are wrapped with mock.module so their
// calls are logged too; steerNoteFor, quietTeammateTurnDelivery, agentNamesById and the texts stay real.
// Every logged call carries its return (`ret`); the Rust fakes answer from those in order.
// Run from the repo root:  bun crates/runtime/tools/record-queue-steer.ts
import { mock } from "bun:test";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import * as realProviders from "@codebot/contracts/agent-providers";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v ?? null));
let log: any[] = [];
const record = (entry: any) => log.push(clone(entry));
const world: any = {};

mock.module("@codebot/contracts/agent-providers", () => ({
  ...realProviders,
  agentSteersTurns: (runtime: any, models: any) => {
    const ret = world.steers;
    record({ k: "agentSteersTurns", runtime, models, ret });
    return ret;
  },
}));
const realDelivery = await import(join(root, "src/backend/agent/delivery-content.ts"));
mock.module(join(root, "src/backend/agent/delivery-content.ts"), () => ({
  ...realDelivery,
  deliveryPromptInput: (context: any, options: any) => {
    const ret = [{ type: "text", text: `prompt for ${context.delivery.id}` }, ...(world.promptExtra ? [{ type: "text", text: "extra" }] : [])];
    record({ k: "deliveryPromptInput", context, options: { ...options, agentNames: Object.fromEntries(options.agentNames) }, ret });
    return ret;
  },
}));
const realSnapshots = await import(join(root, "src/backend/conversation-snapshots.ts"));
// Taken before the mock: the module namespace is live, so `realSnapshots.promptMessage` becomes the mock afterwards.
const realPromptMessage = realSnapshots.promptMessage;
mock.module(join(root, "src/backend/conversation-snapshots.ts"), () => ({
  ...realSnapshots,
  promptMessage: (context: any, row: any) => {
    const ret = realPromptMessage(context, row);
    record({ k: "promptMessage", context, delivery: row, ret });
    return ret;
  },
}));

const { Effect, Result } = await import("effect");
const { QueueControls, SteerUnsupportedError } = await import(join(root, "src/backend/agent/queue-controls.ts"));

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

const PROVIDERS = ["claude", "codex", "grok", "acp", "gemini", "opencode"];
const AGENTS = ["a1", "a2", "a3"];
const scenarios: any[] = [];

for (let seed = 1; seed <= 900; seed++) {
  const r = rng(seed * 7919);
  const chance = (p: number) => r() < p;
  const pick = <T>(l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
  log = [];

  const agentId = pick(AGENTS);
  const provider = pick(PROVIDERS);
  const agent = { id: agentId, name: `Agent ${agentId}`, provider, model: "m1", ...(chance(0.85) ? { threadId: "thread-main" } : chance(0.5) ? { threadId: null } : {}) };
  const deliveryId = pick(["d1", "d2"]);
  const senderKind = pick(["user", "user", "agent", "agent", "routine"]);
  const sender =
    senderKind === "agent" ? { kind: "agent", agentId: pick(["a1", "a2", "a3"]) } : { kind: senderKind };
  const delivery: any = {
    id: deliveryId,
    recipientAgentId: chance(0.93) ? agentId : "other",
    status: chance(0.9) ? "queued" : pick(["running", "starting"]),
    sender,
    text: chance(0.2) ? "/compact now" : "please also check the tests",
    createdAt: "2026-01-01T00:00:00.000Z",
    position: 2,
    ...(chance(0.3) ? { replyToMessageId: "m-9" } : {}),
    ...(senderKind === "agent" && chance(0.5) ? { expectsReply: chance(0.5) } : {}),
    ...(chance(0.2) ? { attachments: [{ id: "att-1", name: "a.txt" }] } : {}),
  };
  const context: any = chance(0.93) ? { delivery, ...(chance(0.3) ? { senderTaskId: "task-9" } : {}) } : null;
  Object.assign(world, {
    existingFails: chance(0.03),
    clientThrows: chance(0.03),
    taskThread: chance(0.3) ? "task-thread-1" : null,
    routineSession: chance(0.08) ? "routine-session" : undefined,
    session: chance(0.93) ? "sess-1" : chance(0.5) ? "" : undefined,
    activeTurnId: chance(0.92) ? "turn-1" : null,
    expected: chance(0.9) ? "turn-1" : "turn-0",
    channel: chance(0.04),
    modelForTurn: chance(0.5) ? "m2" : undefined,
    serves: chance(0.94),
    fallbackFails: chance(0.06),
    steers: chance(0.8),
    steeringFails: chance(0.05),
    runForDelivery: chance(0.6) ? { id: "run-1", kind: "scheduled" } : null,
    turnDeliveries: Array.from({ length: pick([0, 1, 1, 2, 3]) }, (_, i) => ({
      delivery: {
        id: chance(0.2) ? deliveryId : `t${i}`,
        recipientAgentId: agentId,
        sender: chance(0.75) ? { kind: "agent", agentId: pick(["a1", "a2", "a3"]) } : { kind: "user" },
        ...(chance(0.6) ? { expectsReply: chance(0.6) ? false : true } : {}),
        ...(chance(0.35) ? { replyToMessageId: pick(["m-1", ""]) } : {}),
      },
    })),
    ownReply: chance(0.5),
    follows: chance(0.5),
    linkedRun: chance(0.3) ? { id: "run-2" } : null,
    requestFails: chance(0.15),
    restoreFails: chance(0.1),
    joins: chance(0.65),
    joinTurn: chance(0.9) ? "turn-1" : "turn-7",
    runningFails: chance(0.05),
    execution: chance(0.75),
    hasMessage: chance(0.2),
    promptExtra: chance(0.3),
    others: [
      { id: "a1", name: "Ada" },
      { id: "a2", name: "Bo" },
      ...(chance(0.3) ? [{ id: "a1", name: "Ada again" }] : []),
    ],
  });
  const busyModeSteer = chance(0.5);
  const input = { agentId, deliveryId, expectedTurnId: world.expected };
  const snapshots = new Map<string, any>();
  let current: any = context ? clone(context) : null;
  const snapshotFor = (a: string, t: string | null | undefined) => {
    const key = `${a}|${t ?? null}`;
    if (!snapshots.has(key))
      snapshots.set(key, {
        agentId: a,
        threadId: t ?? "thread-main",
        activeTurnId: world.activeTurnId,
        messages: [{ id: "m-1", text: "hi" }, ...(world.hasMessage ? [{ id: deliveryId, text: "queued" }] : [])],
      });
    return snapshots.get(key);
  };
  const keyOf = (snapshot: any) => [...snapshots.entries()].find(([, v]) => v === snapshot)?.[0] ?? null;
  const fail = (kind: string, fields: any, fails: boolean) => {
    record({ k: kind, ...fields, ret: fails ? "fail" : "ok" });
    return fails ? Effect.fail({ cause: new Error(`${kind} failed`) }) : Effect.void;
  };
  const value = (kind: string, fields: any, ret: any) => {
    record({ k: kind, ...fields, ret: ret ?? null });
    return ret;
  };

  const store: any = {
    existing: (id: string) => {
      record({ k: "existing", id, ret: world.existingFails ? "fail" : agent });
      return world.existingFails ? Effect.fail({ cause: new Error("existing failed") }) : Effect.succeed({ ...agent });
    },
    database: {
      activeProviderSession: (threadId: string, p: string) => {
        const ret = value("taskSession", { threadId, provider: p }, world.session);
        return ret === undefined ? undefined : { externalSessionId: ret };
      },
    },
    activeProviderSession: (id: string) => {
      const ret = value("agentSession", { agentId: id }, world.session);
      return ret === undefined ? undefined : { externalSessionId: ret };
    },
    list: () => value("storeList", {}, world.others),
  };
  const client = { name: "client-1", provider: provider === "acp" ? "acp" : provider };
  const providers: any = {
    requireReadyClientForAgent: (a: any) => {
      record({ k: "requireReadyClient", agentId: a.id, ret: world.clientThrows ? "throw" : client });
      if (world.clientThrows) throw new Error("client not ready");
      return client;
    },
    configRevision: (c: any) => value("configRevision", { client: c.name }, 3),
  };
  const endpoints: any = {
    servesClient: (model: string, p: string, revision: number) => value("servesClient", { model, provider: p, revision }, world.serves),
    available: () => value("available", {}, [{ provider, id: "m1", steersTurns: true }]),
  };
  const conversation: any = {
    routineSession: (a: string, t: string) => value("routineSession", { agentId: a, threadId: t }, world.routineSession),
    ensureSnapshot: (a: string, t: string | null | undefined) => {
      const snapshot = snapshotFor(a, t);
      record({ k: "ensureSnapshot", agentId: a, threadId: t ?? null, ret: snapshot });
      return snapshot;
    },
    isExecutionThread: (threadId: string) => value("isExecutionThread", { threadId }, world.execution),
    emitConversation: (snapshot: any, reason?: string, details?: any) =>
      record({ k: "emitConversation", key: keyOf(snapshot), messages: snapshot.messages, reason: reason ?? null, details: details ?? null }),
  };
  const mailbox: any = {
    getDelivery: (id: string) => value("getDelivery", { id }, id === deliveryId && current ? clone(current) : null) ?? undefined,
    markSteerFallback: (id: string, reason: string) => fail("markSteerFallback", { id, reason }, world.fallbackFails),
    markSteering: (id: string, turnId: string) => fail("markSteering", { id, turnId }, world.steeringFails),
    findDeliveriesByTurn: (a: string, turnId: string) => value("findDeliveriesByTurn", { agentId: a, turnId }, world.turnDeliveries),
    hasOwnReplyFrom: (id: string) => value("hasOwnReplyFrom", { id }, world.ownReply),
    followsUpOwnAnswer: (d: any) => value("followsUpOwnAnswer", { id: d.id }, world.follows),
    restoreUnsteered: (id: string, turnId: string) => fail("restoreUnsteered", { id, turnId }, world.restoreFails),
    markRunning: (id: string, turnId: string) => fail("markRunning", { id, turnId }, world.runningFails),
  };
  const mailboxSync: any = {
    emitQueue: (a: string) => record({ k: "emitQueue", agentId: a }),
    syncMailboxMessages: (snapshot: any) => record({ k: "syncMailboxMessages", key: keyOf(snapshot), messages: snapshot.messages }),
    syncDeliveryMessage: (snapshot: any, id: string) => record({ k: "syncDeliveryMessage", key: keyOf(snapshot), id, messages: snapshot.messages }),
  };
  const drain: any = {
    modelForTurn: (a: string, turnId: string) => value("modelForTurn", { agentId: a, turnId }, world.modelForTurn),
    scheduleDrain: (a: string) => record({ k: "scheduleDrain", agentId: a }),
    answeredRoutine: (d: any) => value("answeredRoutine", { id: d.id }, d.sender.kind === "routine" ? null : { task: "check" }),
    taskReport: (c: any) => value("taskReport", { id: c.delivery.id }, chance(0.3) ? { taskId: "task-1" } : null),
    taskReportWaiting: (c: any) => value("taskReportWaiting", { id: c.delivery.id }, chance(0.3)),
  };
  const routines: any = {
    runForDelivery: (id: string) => value("runForDelivery", { id }, world.runForDelivery),
    linkedRunForDelivery: (id: string) => value("linkedRunForDelivery", { id }, world.linkedRun),
    skippedBefore: (run: any) => value("skippedBefore", { run: run.id }, chance(0.5) ? { count: 2 } : null),
    workflowRunSource: (id: string) => value("workflowRunSource", { id }, chance(0.3) ? { workflowId: "w1" } : null),
    wokenWaits: (id: string) => value("wokenWaits", { id }, chance(0.3) ? [{ id: "wait-1" }] : []),
    continuesWait: (id: string) => value("continuesWait", { id }, chance(0.3)),
    timezoneForDelivery: (id: string) => value("timezoneForDelivery", { id }, chance(0.6) ? "Europe/Berlin" : null),
  };
  const hooks: any = {
    channelAssignment: (id: string) => {
      record({ k: "channelAssignment", deliveryId: id, ret: world.channel });
      return world.channel ? { channelId: "c1" } : null;
    },
    taskThreadId: (id: string) => value("taskThreadId", { id }, world.taskThread),
    tagReferences: (a: string, t: string | null) => value("tagReferences", { agentId: a, threadId: t ?? null }, { agents: [], skills: [] }),
    liveVoiceRelayed: (id: string) => value("liveVoiceRelayed", { id }, chance(0.2) ? { at: "2026-01-01" } : null),
    fromChrome: (id: string) => value("fromChrome", { id }, chance(0.2)),
  };
  // The provider client: `turn/steer` fails, or succeeds and may join the message to the turn.
  (client as any).request = (method: string, params: any) => {
    record({ k: "steerRequest", client: client.name, method, params, ret: world.requestFails ? "fail" : { ok: true } });
    if (world.requestFails) return Effect.fail({ cause: new Error("turn/steer failed") });
    if (world.joins && current) current = { ...current, delivery: { ...current.delivery, status: "starting", turnId: world.joinTurn } };
    return Effect.succeed({ ok: true });
  };
  const controls = new QueueControls({ store, mailbox, mailboxSync, conversation, providers, endpoints, drain, routines, hooks } as never);
  let failure: any = null;
  const outcome: any = Effect.runSync(Effect.result(controls.steer(input as never, busyModeSteer)) as any);
  if (Result.isFailure(outcome)) {
    const cause = outcome.failure.cause;
    failure = { message: String(cause?.message ?? cause), unsupported: cause instanceof SteerUnsupportedError };
  }
  scenarios.push({ input, busyModeSteer, failure, log: clone(log) });
}

writeFileSync(join(out, "queue-steer.json"), `${JSON.stringify({ scenarios })}\n`);
const kinds: Record<string, number> = {};
for (const s of scenarios) for (const e of s.log) kinds[e.k] = (kinds[e.k] ?? 0) + 1;
const failures: Record<string, number> = {};
for (const s of scenarios) failures[s.failure?.message?.slice(0, 40) ?? "ok"] = (failures[s.failure?.message?.slice(0, 40) ?? "ok"] ?? 0) + 1;
console.log("queue-steer:", scenarios.length, "scenarios", JSON.stringify(kinds), JSON.stringify(failures));
