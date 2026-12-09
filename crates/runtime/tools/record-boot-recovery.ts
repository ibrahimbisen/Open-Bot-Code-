// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Boot-recovery recorder (RT-C). Records tests/fixtures/boot-recovery.json from the REAL BootRecovery: scripted operations
// (recoverPersistedTurns, orphanDeliveriesOf, reconcileUnresolvedDeliveries ...) go in, and every call to its dependencies
// (store, database, mailbox, provider client, conversation runtime, mailbox sync, plan continuation, hooks) comes out in
// order with the answer. Rust replays the file in tests/boot_recovery.rs with the same conventions as whole-turn.json:
// entries `{k, a, r?, e?}` (`e`: the call failed with that text), snapshots as `{"$snap": n}` blobs.
// Run from the repo root:  bun crates/runtime/tools/record-boot-recovery.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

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

const { BootRecovery } = await import("../../../src/backend/agent/boot-recovery");
const { LineTooLongError } = await import("../../../src/backend/jsonl");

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
  if (isSnapshot(v)) return blob(v);
  if (Array.isArray(v)) return v.map(plain);
  if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).filter(([, x]) => typeof x !== "function").map(([k, x]) => [k, plain(x)]));
  return v;
}
let log: any[] = [];
function record(name: string, args: any[], ret: any, fx = false, err?: string) {
  const entry: any = { k: name, a: args.map(plain) };
  if (ret !== undefined) entry.r = plain(ret);
  if (err !== undefined) entry.e = err;
  if (fx) entry.fx = true;
  log.push(entry);
}

// ---------------------------------------------------------------- scenario config
interface Cfg {
  agents: any[];
  unresolved: any[]; // delivery contexts
  deliveries?: Record<string, any>; // getDelivery answers by id
  byTurn?: Record<string, any[]>; // findDeliveriesByTurn answers by turn id
  lanes?: Record<string, string | null>;
  runtime?: Record<string, { activeTurnId: string | null }>;
  recovery?: Record<string, any[]>; // readConversationRecoveryMessages by `${agent}|${thread}`
  running?: Record<string, string[]>; // readRunningTurnIds
  sessions?: Record<string, any>; // activeProviderSession by thread
  history?: any[] | { error: string; unreadable?: boolean }; // fragments that the client gives
  hasReadHistory?: boolean;
  snapshots: Record<string, any>; // by `${agent}|${thread}`
  revision?: number;
  hooks?: { continues?: boolean; retries?: string[]; taskThreads?: any[]; executionThreads?: any[]; quietRoutine?: string[] };
  continuation?: any; // answer of planContinuation.afterProviderExit
  requeue?: Record<string, boolean>; // requeueAfterRestart answers
  failedAnswer?: Record<string, string | null | { error: string }>;
}

function build(cfg: Cfg) {
  const snapshots = new Map<string, any>(Object.entries(cfg.snapshots).map(([k, v]) => [k, clone(v)]));
  const call = (name: string, args: any[], ret: any, fx = false) => {
    record(name, args, ret, fx);
    return ret;
  };
  const eff = (name: string, args: any[], ret: any) => {
    record(name, args, ret, true);
    return Effect.succeed(ret);
  };
  const store: any = {
    list: () => call("store.list", [], cfg.agents),
    database: {
      activeProviderSession: (thread: string, provider: string) => call("store.database.activeProviderSession", [thread, provider], cfg.sessions?.[thread] ?? null),
      readConversationRuntime: (agent: string, thread: string) => call("store.database.readConversationRuntime", [agent, thread], cfg.runtime?.[`${agent}|${thread}`] ?? { activeTurnId: null }),
      readConversationRecoveryMessages: (agent: string, thread: string, turn: string | null) => call("store.database.readConversationRecoveryMessages", [agent, thread, turn], clone(cfg.recovery?.[`${agent}|${thread}`] ?? [])),
      readRunningTurnIds: () => {
        const ret = new Map(Object.entries(cfg.running ?? {}));
        record("store.database.readRunningTurnIds", [], ret);
        return ret;
      },
      persistConversationChanges: (input: any) => call("store.database.persistConversationChanges", [input], cfg.revision ?? 7),
    },
  };
  const mailbox: any = {
    unresolvedDeliveries: () => call("mailbox.unresolvedDeliveries", [], cfg.unresolved),
    getDelivery: (id: string) => call("mailbox.getDelivery", [id], cfg.deliveries?.[id] ?? cfg.unresolved.find((c) => c.delivery.id === id) ?? null),
    findDeliveriesByTurn: (agent: string, turn: string) => call("mailbox.findDeliveriesByTurn", [agent, turn], cfg.byTurn?.[turn] ?? []),
    laneIdForDelivery: (id: string) => call("mailbox.laneIdForDelivery", [id], cfg.lanes?.[id] ?? null),
    markRunning: (id: string, turn: string) => eff("mailbox.markRunning", [id, turn], undefined),
    markTerminal: (id: string, terminal: string, reason: string | null) => eff("mailbox.markTerminal", [id, terminal, reason], undefined),
    requeueForPlan: (id: string, turn: string) => eff("mailbox.requeueForPlan", [id, turn], undefined),
    requeueAfterRestart: (id: string, routine: boolean) => eff("mailbox.requeueAfterRestart", [id, routine], cfg.requeue?.[id] ?? false),
    answerFailedRequest: (id: string, taskOpen: any, agentExists: any, temporary: boolean, extra?: boolean) => {
      const answer = cfg.failedAnswer?.[id] ?? null;
      const args = [id, null, null, temporary, extra ?? null];
      if (answer && typeof answer === "object") {
        record("mailbox.answerFailedRequest", args, undefined, true, answer.error);
        return Effect.fail({ _tag: "MailboxFailed", cause: new Error(answer.error) });
      }
      // the callbacks are called by the real mailbox; the fake probes them once so the Rust port keeps the same reads
      return eff("mailbox.answerFailedRequest", args, answer);
    },
  };
  const readHistory = (request: any, consume: any) =>
    Effect.gen(function* () {
      const history = cfg.history ?? [];
      if (!Array.isArray(history)) {
        const error: any = history.unreadable ? new LineTooLongError("codex") : new Error(history.error);
        record("client.readHistory", [request], undefined, true, history.unreadable ? `unreadable-history: ${error.message}` : history.error);
        return yield* Effect.fail(error);
      }
      record("client.readHistory", [request], history, true);
      for (const fragment of history) {
        const keep = yield* consume(fragment);
        if (!keep) break;
      }
    });
  const providers: any = {
    clientForAgent: (agent: any) => {
      record("providers.clientForAgent", [agent], { $client: "c1", readsHistory: cfg.hasReadHistory !== false });
      return cfg.hasReadHistory === false ? { provider: agent.provider } : { provider: agent.provider, readHistory };
    },
  };
  const key = (agent: string, thread: string) => `${agent}|${thread}`;
  const conversation: any = {
    ensureSnapshot: (agent: string, thread: string) => {
      record("conversation.ensureSnapshot", [agent, thread], undefined);
      if (!snapshots.has(key(agent, thread))) snapshots.set(key(agent, thread), { agentId: agent, threadId: thread, activeTurnId: null, revision: 0, messages: [] });
      return snapshots.get(key(agent, thread));
    },
    setSnapshot: (agent: string, snapshot: any) => {
      record("conversation.setSnapshot", [agent, snapshot], undefined);
      snapshots.set(key(agent, snapshot.threadId), snapshot);
    },
    publishConversation: (snapshot: any, signature?: string) => record("conversation.publishConversation", [snapshot, signature ?? null], undefined),
    registerChannelThread: (agent: string, thread: string, channel: string) => record("conversation.registerChannelThread", [agent, thread, channel], undefined),
    registerExecutionThread: (agent: string, thread: string) => record("conversation.registerExecutionThread", [agent, thread], undefined),
    registerTaskThread: (agent: string, thread: string) => record("conversation.registerTaskThread", [agent, thread], undefined),
  };
  const mailboxSync: any = { emitQueue: (agent: string) => record("mailboxSync.emitQueue", [agent], undefined) };
  const planContinuation: any = {
    afterProviderExit: (input: any) => eff("planContinuation.afterProviderExit", [input], cfg.continuation ?? null),
  };
  const hooks: any = {
    executionThreads: () => call("hooks.executionThreads", [], cfg.hooks?.executionThreads ?? []),
    taskThreads: () => call("hooks.taskThreads", [], cfg.hooks?.taskThreads ?? []),
    deliveryThreadId: (id: string) => call("hooks.deliveryThreadId", [id], null),
    deliverySettled: (id: string, terminal: string) => record("hooks.deliverySettled", [id, terminal], undefined),
    taskOpen: (task: string) => call("hooks.taskOpen", [task], false),
    quietRoutineDelivery: (id: string) => call("hooks.quietRoutineDelivery", [id], cfg.hooks?.quietRoutine?.includes(id) ?? false),
    quietRunDelivery: (id: string) => call("hooks.quietRunDelivery", [id], false),
    isRoutineThread: (thread: string) => call("hooks.isRoutineThread", [thread], false),
    emitError: (code: string, error: unknown, agent?: string) => record("hooks.emitError", [code, error, agent ?? null], undefined),
    turnFailed: (agent: string, turn: string) => record("hooks.turnFailed", [agent, turn], undefined),
    continuesAfterProviderExit: (agent: string, turn: string, ids: string[]) => call("hooks.continuesAfterProviderExit", [agent, turn, ids], cfg.hooks?.continues ?? false),
    retriesAfterRestart: (id: string) => call("hooks.retriesAfterRestart", [id], cfg.hooks?.retries?.includes(id) ?? false),
  };
  const threads: any = {};
  const recovery = new BootRecovery({ store, mailbox, providers, conversation, mailboxSync, threads, planContinuation, hooks } as never);
  return { recovery, snapshots };
}

// ---------------------------------------------------------------- fixtures
const agent = { id: "a1", threadId: "pub-a1", provider: "codex", model: "m1", workspacePath: "/work" };
const snap = (messages: any[], active: string | null = null) => ({ agentId: "a1", threadId: "pub-a1", activeTurnId: active, revision: 3, messages });
const user = (id: string, text: string, delivery?: string) => ({ id, author: "user", source: "user", status: "completed", createdAt: "2025-12-31T23:59:50.000Z", text, ...(delivery ? { delivery: { id: delivery } } : {}) });
const assistant = (id: string, turnId: string, text: string, status = "streaming", extra: any = {}) => ({ id, turnId, author: "assistant", text, createdAt: "2025-12-31T23:59:55.000Z", status, itemType: "agentMessage", ...extra });
const delivery = (id: string, status: string, turnId: string | null, extra: any = {}, ctx: any = {}) => ({
  delivery: { id, messageId: `m-${id}`, recipientAgentId: "a1", sender: { kind: "user" }, text: "Please fix the bug", attachments: [], replyToMessageId: null, status, position: null, turnId, error: null, createdAt: "2025-12-31T23:59:50.000Z", ...extra },
  ...ctx,
});
const session = { id: "s1", provider: "codex", externalSessionId: "ext-a1", state: "active" };

type Op = { op: "recover" } | { op: "orphan"; provider: string; own: boolean } | { op: "orphanAgent"; agent: string } | { op: "reconcile"; own?: string } | { op: "hasOwn"; agent: string };
interface Scenario {
  name: string;
  cfg: Cfg;
  ops: Op[];
}
const scenarios: Scenario[] = [];
const add = (name: string, cfg: Cfg, ops: Op[]) => scenarios.push({ name, cfg, ops });
const base = (over: Partial<Cfg> = {}): Cfg => ({ agents: [agent], unresolved: [], snapshots: { "a1|pub-a1": snap([user("u1", "Please fix the bug", "d1")], "t1") }, ...over });

// 1. persisted turns after a restart: a streaming answer, an open question, a stale turn
add(
  "recover-persisted-turns",
  base({
    unresolved: [delivery("d1", "running", "t1")],
    runtime: { "a1|pub-a1": { activeTurnId: "t1" } },
    running: { "pub-a1": ["t1", "t0"] },
    snapshots: { "a1|pub-a1": snap([user("u1", "Please fix the bug", "d1"), assistant("msg1", "t1", "Partial answer"), assistant("q1", "t1", "Which one?", "completed", { itemType: "question_prompt", questionPrompt: { resolution: null } })], "t1") },
    recovery: {
      "a1|pub-a1": [
        assistant("msg1", "t1", "Partial answer"),
        assistant("q1", "t1", "Which one?", "completed", { itemType: "question_prompt", questionPrompt: { resolution: null } }),
        assistant("done", "t0", "Old", "completed"),
      ],
    },
  }),
  [{ op: "recover" }, { op: "hasOwn", agent: "a1" }],
);
// 2. a quiet restart: nothing to recover
add("recover-nothing", base({ runtime: { "a1|pub-a1": { activeTurnId: null } } }), [{ op: "recover" }]);
// 3. a delivery that the provider history shows as completed
add(
  "reconcile-completed",
  base({
    unresolved: [delivery("d1", "running", "t1")],
    sessions: { "pub-a1": session },
    history: [{ turnId: "t0", status: "completed", items: [], complete: true }, { turnId: "t1", status: "completed", items: [], complete: true }, { turnId: "t2", items: [], complete: true }],
    runtime: { "a1|pub-a1": { activeTurnId: "t1" } },
    recovery: { "a1|pub-a1": [assistant("msg1", "t1", "Done", "streaming")] },
  }),
  [{ op: "recover" }, { op: "reconcile" }],
);
// 4. the history shows a failed turn
add(
  "reconcile-failed",
  base({
    unresolved: [delivery("d1", "running", "t1")],
    sessions: { "pub-a1": session },
    history: [{ turnId: "t1", status: "failed", items: [], complete: true }],
    runtime: { "a1|pub-a1": { activeTurnId: "t1" } },
    recovery: { "a1|pub-a1": [] },
  }),
  [{ op: "recover" }, { op: "reconcile" }],
);
// 5. no history: interrupted, requeued for a retry
add(
  "reconcile-interrupted-requeued",
  base({
    unresolved: [delivery("d1", "starting", null)],
    sessions: { "pub-a1": session },
    history: [{ turnId: "t5", status: "completed", items: [{ type: "userMessage", clientId: "other" }], complete: true }],
    requeue: { d1: true },
    runtime: { "a1|pub-a1": { activeTurnId: null } },
  }),
  [{ op: "recover" }, { op: "reconcile" }],
);
// 6. unconfirmed start found by its client id in the full history
add(
  "reconcile-found-by-client-id",
  base({
    unresolved: [delivery("d1", "starting", null), delivery("d2", "starting", null, { messageId: "m-d2" })],
    sessions: { "pub-a1": session },
    history: [{ turnId: "t7", status: "completed", items: [{ type: "userMessage", clientId: "d2" }], complete: true }],
    runtime: { "a1|pub-a1": { activeTurnId: null } },
  }),
  [{ op: "recover" }, { op: "reconcile" }],
);
// 7. a cut answer: failed with the cut-off text
add(
  "reconcile-cut-answer",
  base({
    unresolved: [delivery("d1", "running", "t1")],
    sessions: { "pub-a1": session },
    history: [],
    byTurn: { t1: [delivery("d1", "running", "t1")] },
    runtime: { "a1|pub-a1": { activeTurnId: "t1" } },
    recovery: { "a1|pub-a1": [assistant("msg1", "t1", "Half an ans")] },
    snapshots: { "a1|pub-a1": snap([user("u1", "Please fix the bug", "d1"), assistant("msg1", "t1", "Half an ans")], "t1") },
  }),
  [{ op: "recover" }, { op: "reconcile" }],
);
// 8. a cut answer that continues after a provider exit
add(
  "reconcile-cut-continues",
  base({
    unresolved: [delivery("d1", "running", "t1")],
    sessions: { "pub-a1": session },
    history: [],
    byTurn: { t1: [delivery("d1", "running", "t1")] },
    runtime: { "a1|pub-a1": { activeTurnId: "t1" } },
    recovery: { "a1|pub-a1": [assistant("msg1", "t1", "Half an ans")] },
    snapshots: { "a1|pub-a1": snap([user("u1", "Please fix the bug", "d1"), assistant("msg1", "t1", "Half an ans")], "t1") },
    hooks: { continues: true },
    continuation: { kind: "providerExit" },
  }),
  [{ op: "recover" }, { op: "reconcile" }],
);
// 9. the provider process died while a person waited: stopped-before-answer text
add(
  "reconcile-provider-exit-no-answer",
  base({
    unresolved: [delivery("d1", "running", "t1")],
    sessions: { "pub-a1": session },
    history: [],
    byTurn: { t1: [delivery("d1", "running", "t1")] },
    runtime: { "a1|pub-a1": { activeTurnId: "t1" } },
    recovery: { "a1|pub-a1": [] },
  }),
  [{ op: "orphan", provider: "codex", own: false }, { op: "hasOwn", agent: "a1" }, { op: "reconcile" }, { op: "hasOwn", agent: "a1" }],
);
// 10. unreadable history is remembered and the delivery is interrupted
add(
  "reconcile-unreadable-history",
  base({
    unresolved: [delivery("d1", "running", "t1")],
    sessions: { "pub-a1": session },
    history: { error: "line too long", unreadable: true },
    runtime: { "a1|pub-a1": { activeTurnId: "t1" } },
    recovery: { "a1|pub-a1": [] },
  }),
  [{ op: "recover" }, { op: "reconcile" }],
);
// 11. a client without history: interrupted
add(
  "reconcile-no-history-client",
  base({
    unresolved: [delivery("d1", "running", "t1")],
    sessions: { "pub-a1": session },
    hasReadHistory: false,
    runtime: { "a1|pub-a1": { activeTurnId: "t1" } },
    recovery: { "a1|pub-a1": [] },
    failedAnswer: { d1: "a2" },
  }),
  [{ op: "recover" }, { op: "reconcile" }],
);
// 12. a failed-request answer that fails; a task thread and an execution thread are registered
add(
  "reconcile-answer-fails",
  base({
    agents: [agent, { ...agent, id: "a2", threadId: "pub-a2" }],
    unresolved: [delivery("d1", "running", "t1")],
    sessions: { "pub-a1": session },
    history: [{ turnId: "t1", status: "failed", items: [], complete: true }],
    runtime: { "a1|pub-a1": { activeTurnId: "t1" } },
    recovery: { "a1|pub-a1": [] },
    failedAnswer: { d1: { error: "no mailbox" } },
    hooks: { taskThreads: [{ id: "a1", threadId: "task-1" }], executionThreads: [{ id: "a1", threadId: "exec-1", channelId: "c9" }, { id: "a2", threadId: "exec-2" }] },
    snapshots: { "a1|pub-a1": snap([user("u1", "Please fix the bug", "d1")], "t1") },
  }),
  [{ op: "recover" }, { op: "reconcile" }],
);

// 13. generated media and subagents in a turn cut by a restart
{
  const image = (id: string, turn: string, extra: any = {}) =>
    assistant(id, turn, "", "streaming", { itemType: "image_generation", imageGeneration: { prompt: "A cat", status: "generating", ...extra } });
  const video = assistant("vid1", "t1", "", "streaming", { itemType: "video_generation", videoGeneration: { prompt: "A dog", status: "generating" } });
  const sub = (id: string, status: string, background = false) => ({ id, title: `Look at ${id}`, agentType: "explore", prompt: "Look", status, startedAt: "2025-12-31T23:59:00.000Z", endedAt: status === "running" ? null : "2025-12-31T23:59:30.000Z", steps: [{ id: `${id}-s1`, kind: "read", text: "a.ts" }], error: null, ...(background ? { background: true } : {}) });
  const subagents = (id: string, turn: string, status: string, list: any[]) => assistant(id, turn, "- x", status, { itemType: "subagents", subagents: list });
  const rows = [
    user("u1", "Draw a cat", "d1"),
    image("img1", "t1"),
    image("img2", "t1", { error: "Image generation failed." }),
    video,
    subagents("sa1", "t1", "streaming", [sub("s1", "running"), sub("s2", "completed")]),
    subagents("sa0", "t0", "completed", [sub("s3", "running", true)]),
    subagents("sa9", "t0", "completed", [sub("s4", "completed")]),
  ];
  add(
    "recover-media-and-subagents",
    base({ runtime: { "a1|pub-a1": { activeTurnId: "t1" } }, snapshots: { "a1|pub-a1": snap(rows, "t1") }, recovery: { "a1|pub-a1": rows.slice(1) } }),
    [{ op: "recover" }],
  );
  // the same turn reconciled after a provider exit: the streaming media fail
  add(
    "reconcile-media-failed",
    base({
      unresolved: [delivery("d1", "running", "t1")],
      sessions: { "pub-a1": session },
      history: [{ turnId: "t1", status: "failed", items: [], complete: true }],
      runtime: { "a1|pub-a1": { activeTurnId: "t1" } },
      recovery: { "a1|pub-a1": [image("img1", "t1"), video] },
      snapshots: { "a1|pub-a1": snap([user("u1", "Draw a cat", "d1"), image("img1", "t1"), video], "t1") },
    }),
    [{ op: "orphan", provider: "codex", own: false }, { op: "reconcile" }],
  );
  add(
    "reconcile-media-interrupted",
    base({
      unresolved: [delivery("d1", "running", "t1")],
      sessions: { "pub-a1": session },
      history: [],
      byTurn: { t1: [delivery("d1", "running", "t1")] },
      runtime: { "a1|pub-a1": { activeTurnId: "t1" } },
      recovery: { "a1|pub-a1": [image("img1", "t1")] },
      snapshots: { "a1|pub-a1": snap([user("u1", "Draw a cat", "d1"), image("img1", "t1")], "t1") },
    }),
    [{ op: "orphan", provider: "codex", own: false }, { op: "reconcile" }],
  );
}

// ---------------------------------------------------------------- run
const out_scenarios: any[] = [];
let failures = 0;
for (const s of scenarios) {
  nowMs = Date.parse("2026-01-01T00:00:00.000Z");
  log = [];
  const rec = build(s.cfg);
  const ops: any[] = [];
  let error: string | null = null;
  for (const op of s.ops) {
    nowMs += 10;
    const start = log.length;
    let result: any = null;
    try {
      if (op.op === "recover") rec.recovery.recoverPersistedTurns();
      else if (op.op === "orphan") rec.recovery.orphanDeliveriesOf(op.provider as any, () => op.own);
      else if (op.op === "orphanAgent") rec.recovery.orphanDeliveriesOfAgent(op.agent);
      else if (op.op === "reconcile") await Effect.runPromise(rec.recovery.reconcileUnresolvedDeliveries(op.own) as never);
      else if (op.op === "hasOwn") result = rec.recovery.hasOrphanedOwnChatDelivery(op.agent);
    } catch (e: any) {
      error = String(e?.message ?? e);
    }
    ops.push({ op, now: nowMs, calls: log.slice(start), result });
    if (error) break;
  }
  if (error) {
    failures++;
    console.error(`scenario ${s.name} failed: ${error}`);
  }
  const final: Record<string, any> = {};
  for (const [k, v] of rec.snapshots) final[k] = blob(v);
  out_scenarios.push({ name: s.name, setup: { cfg: { agents: s.cfg.agents, projectWorkspace: null }, snapshots: Object.fromEntries(Object.entries(s.cfg.snapshots).map(([k, v]) => [k, blob(v)])) }, ops, final, error });
}
writeFileSync(join(out, "boot-recovery.json"), JSON.stringify({ blobs, scenarios: out_scenarios }));
console.log(`wrote boot-recovery.json ${out_scenarios.length} scenarios, ${out_scenarios.reduce((n, s) => n + s.ops.reduce((m: number, o: any) => m + o.calls.length, 0), 0)} calls, ${blobs.length} snapshots, ${failures} failures`);
