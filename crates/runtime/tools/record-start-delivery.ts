// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Start-delivery recorder (RT-C2). Records tests/fixtures/start-delivery.json from the REAL DrainScheduler: a lane with a
// queued delivery runs `#drainLane` -> `startDelivery` (plan-continuation claim, compaction reserve, provider start, thread
// start, turn/start, start errors, busy-session retries, unconfirmed starts and `#settleUnstarted`). Every call to a
// dependency is logged in order with its answer; Rust replays the file in tests/start_delivery.rs.
//
// Conventions (as whole-turn.json): entries `{k, a, r?, e?}`; `e` is the failure of the call, here the JSON text of the
// error (`{kind, message, providerName?, method?, code?, data?}`, `kind` = the error class). Snapshots are `{"$snap": n}`
// blobs. Module functions that need the machine are ports too: `workspace.*` (workspace-sandbox), `sessionSettings.*`,
// `projectContext.chatRuntimeOverride`, `projectProviderUse.block`, `personAccounts.accountBlock`, `crypto.randomUUID`,
// `deliveryContent.deliveryPromptInput` (display references read files), `userErrors.classifyUserError` and
// `i18n.matchingSourceKeys` / `i18n.isFixedSourceText` (catalogs). Effect sleeps (busy-session retry, the grace of an
// unconfirmed start) go through a logging Clock: `timers.set [ms]` answers a handle, `timers.clear [handle]`; a `fire`
// operation ends the sleep of that handle.
// Run from the repo root:  bun crates/runtime/tools/record-start-delivery.ts
import { mock } from "bun:test";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
const SRC = "../../../src/backend";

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
const CLIENT = Symbol("client");
const isSnapshot = (v: any) =>
  v &&
  typeof v === "object" &&
  !Array.isArray(v) &&
  Array.isArray(v.messages) &&
  typeof v.threadId === "string" &&
  "revision" in v;
function plain(v: any): any {
  if (v === undefined) return null;
  if (typeof v === "function") return null;
  if (v && v[CLIENT]) return v.id;
  if (v instanceof Map) return Object.fromEntries([...v].map(([k, x]) => [k, plain(x)]));
  if (v instanceof Set) return [...v].map(plain);
  if (v instanceof Error) return { $error: v.message };
  if (isSnapshot(v)) return blob(v);
  if (Array.isArray(v)) return v.map(plain);
  if (v && typeof v === "object")
    return Object.fromEntries(
      Object.entries(v)
        .filter(([, x]) => typeof x !== "function")
        .map(([k, x]) => [k, plain(x)]),
    );
  return v;
}
function errorText(error: any): string {
  const out: any = { kind: error?.constructor?.name ?? "Error", message: String(error?.message ?? error) };
  for (const key of ["providerName", "method", "code", "data"]) if (error?.[key] !== undefined) out[key] = error[key];
  return JSON.stringify(out);
}
let log: any[] = [];
const record = (k: string, args: any[], r?: any, e?: any) => {
  const entry: any = { k, a: args.filter((a) => typeof a !== "function").map(plain) };
  if (e !== undefined) entry.e = errorText(e);
  else entry.r = plain(r);
  log.push(entry);
};

// ---------------------------------------------------------------- errors
const client = await import(`${SRC}/agent-client`);
const { AppServerError } = await import(`${SRC}/app-server-client`);
const { ProviderSignInError } = await import(`${SRC}/provider-client-effects`);
function makeError(d: any): Error {
  switch (d.kind) {
    case "ProviderTurnActiveError":
      return new client.ProviderTurnActiveError(d.providerName);
    case "ProviderSessionBusyError":
      return new client.ProviderSessionBusyError(d.providerName);
    case "ProviderSettingsConflictError":
      return new client.ProviderSettingsConflictError(d.providerName);
    case "ProviderStoppedError":
      return new client.ProviderStoppedError(d.providerName, d.message);
    case "ProviderModelNotOfferedError":
      return new client.ProviderModelNotOfferedError(d.providerName, d.model);
    case "ProviderModelLimitedError":
      return new client.ProviderModelLimitedError(d.message);
    case "RequestTimeoutError":
      return new client.RequestTimeoutError(d.providerName, d.method);
    case "MissingClaudeSessionError":
      return new client.MissingClaudeSessionError(d.thread);
    case "AppServerError":
      return new AppServerError(d.message, d.code, d.data);
    case "ProviderSignInError":
      return new ProviderSignInError({ message: d.message }) as any;
    default:
      return new Error(d.message);
  }
}
class DepFailed extends Error {
  constructor(readonly cause: unknown) {
    super(cause instanceof Error ? cause.message : String(cause));
  }
}

// ---------------------------------------------------------------- answers
interface Scenario {
  name: string;
  answers: Record<string, any>;
  agents: any[];
  deliveries: any[];
  snapshots: Record<string, any>;
  ops: any[];
}
let scenario: Scenario;
const calls = new Map<string, number>();
const keyOf = (args: any[]) =>
  args.map((a) => (a && typeof a === "object" ? (a.id ?? JSON.stringify(plain(a))) : String(a))).join("|");
function answerOf(name: string, args: any[], fallback: () => any) {
  const withArgs = `${name}|${keyOf(args)}`;
  const key = withArgs in scenario.answers ? withArgs : name in scenario.answers ? name : null;
  if (key === null) return fallback();
  const value = scenario.answers[key];
  if (value && typeof value === "object" && Array.isArray(value.$seq)) {
    const at = calls.get(key) ?? 0;
    calls.set(key, at + 1);
    return value.$seq[Math.min(at, value.$seq.length - 1)];
  }
  return value;
}
const failsWith = (v: any) => v && typeof v === "object" && !Array.isArray(v) && "$fail" in v;

// mailbox state: the status of every delivery, kept by the fakes so `getDelivery` answers what the code did
const status = new Map<string, { status: string; turnId: string | null }>();
const contextOf = (id: string) => {
  const context = scenario.deliveries.find((c) => c.delivery.id === id);
  if (!context) return null;
  const now = status.get(id) ?? { status: context.delivery.status, turnId: context.delivery.turnId ?? null };
  return { ...context, delivery: { ...context.delivery, status: now.status, turnId: now.turnId } };
};
const snapshots = new Map<string, any>();
const clients = new Map<string, any>();
const clientFor = (id: string, provider: string) => {
  if (!clients.has(id)) clients.set(id, { [CLIENT]: true, id, provider });
  return clients.get(id);
};

// sync defaults (also every hold check of #drainLane)
const SYNC: Record<string, (args: any[]) => any> = {
  "store.list": () => scenario.agents,
  "store.get": (a) => scenario.agents.find((x) => x.id === a[0]) ?? null,
  "store.sharedRoot": () => "/codebot/Shared",
  "store.database.activeProviderSession": () => null,
  "mailbox.channelLanes": () => [],
  "mailbox.laneActive": () => false,
  "mailbox.nextQueued": (a) => {
    // one start per operation: after it, the lanes that the run schedules again find nothing (no loop of retries)
    if (startedInOp) return null;
    const lane = a[1] ?? null;
    const queued = scenario.deliveries.find(
      (c) =>
        (status.get(c.delivery.id)?.status ?? c.delivery.status) === "queued" &&
        (c.lane ?? null) === lane &&
        c.delivery.recipientAgentId === a[0],
    );
    return queued ? contextOf(queued.delivery.id) : null;
  },
  "mailbox.queuedTaskIds": () => [
    ...new Set(
      scenario.deliveries
        .filter(
          (c) =>
            c.lane &&
            !c.lane.startsWith("\u0001") &&
            (status.get(c.delivery.id)?.status ?? c.delivery.status) === "queued",
        )
        .map((c) => c.lane),
    ),
  ],
  "mailbox.sideLanes": () => [
    ...new Set(
      scenario.deliveries
        .filter(
          (c) => c.lane?.startsWith("\u0001") && (status.get(c.delivery.id)?.status ?? c.delivery.status) === "queued",
        )
        .map((c) => c.lane),
    ),
  ],
  "mailbox.laneQueuedIds": (a) =>
    scenario.deliveries
      .filter(
        (c) =>
          (status.get(c.delivery.id)?.status ?? c.delivery.status) === "queued" && (c.lane ?? null) === (a[1] ?? null),
      )
      .map((c) => c.delivery.id)
      .slice(1),
  "mailbox.getDelivery": (a) => contextOf(a[0]),
  "mailbox.taskIdForDelivery": (a) => contextOf(a[0])?.taskId ?? null,
  "mailbox.laneIdForDelivery": (a) => contextOf(a[0])?.lane ?? null,
  "mailbox.repliesToStartWith": () => [],
  "mailbox.planContinuationsToStartWith": () => [],
  "mailbox.userMessagesToStartWith": () => [],
  "mailbox.stillWorkingRecipients": () => [],
  "mailbox.unansweredRecipients": () => [],
  "mailbox.followsUpOwnAnswer": () => false,
  "mailbox.isWelcomeDelivery": () => false,
  "mailbox.routineDeliveryOfRequest": () => null,
  "mailbox.taskBusy": () => false,
  "mailbox.taskRunsInProvider": () => false,
  "mailbox.taskAwaitsTeammate": () => false,
  "mailbox.heldRequestIdsOf": () => [],
  "mailbox.hasReplyFrom": () => false,
  "mailbox.heldByTask": () => false,
  "mailbox.requestSenderAgentId": () => null,
  "mailboxSync.emitQueue": () => undefined,
  "mailboxSync.syncDeliveryMessage": () => null,
  "mailboxSync.retryDeliveryReconciliation": () => undefined,
  "conversation.workingChannelSnapshots": () => [],
  "conversation.channelForThread": () => null,
  "conversation.workingTaskSnapshots": () => [],
  "conversation.activeSnapshots": () => new Map(),
  "conversation.isSideThread": () => false,
  "conversation.isExecutionThread": () => false,
  "conversation.isTaskThread": () => false,
  "conversation.workingSnapshot": () => null,
  "conversation.publicThreadId": (a) => (a[1] === "ext-a1" ? "pub-a1" : a[1] === "ext-a2" ? "pub-a2" : a[1]),
  "conversation.registerChannelThread": () => undefined,
  "conversation.registerTaskThread": () => undefined,
  "conversation.ensureSnapshot": (a) => {
    const key = `${a[0]}|${a[1] === "ext-a1" ? "pub-a1" : a[1] === "ext-a2" ? "pub-a2" : a[1]}`;
    if (!snapshots.has(key))
      snapshots.set(key, { agentId: a[0], threadId: key.split("|")[1], activeTurnId: null, revision: 0, messages: [] });
    return snapshots.get(key);
  },
  "conversation.emitConversation": () => undefined,
  "conversation.loadedSnapshot": (a) => snapshots.get(`${a[0]}|pub-${a[0]}`) ?? null,
  "conversation.executionSnapshot": () => null,
  "conversation.loadedClientFor": () => null,
  "conversation.unloadThread": () => undefined,
  "providers.isReady": () => true,
  "providers.isReplacingCli": () => false,
  "providers.reloadPending": () => false,
  "providers.runningAgentClient": () => null,
  "providers.configRevision": () => 1,
  "providers.agentClientCurrent": () => true,
  "providers.signInRequired": () => false,
  "providers.agentClientRunning": () => true,
  "providers.accountModels": () => [],
  "providers.listModels": () => [],
  "providers.status": () => ({ providers: [] }),
  "duplication.mayDrain": () => true,
  "profileSave.mayDrain": () => true,
  "compaction.heldThreads": () => [],
  "compaction.holdForRefusal": () => undefined,
  "routines.mayDrain": () => true,
  "routines.runForDelivery": () => null,
  "routines.linkedRunForDelivery": () => null,
  "routines.skippedBefore": () => null,
  "routines.workflowRunSource": () => null,
  "routines.wokenWaits": () => [],
  "routines.continuesWait": () => false,
  "routines.timezoneForDelivery": () => "UTC",
  "memory.mayDrain": () => true,
  "memory.held": () => null,
  "memory.turnLimit": () => null,
  "memory.reserveTurn": () => "reservation-1",
  "usageLimits.mayDrain": () => true,
  "usageLimits.mayTry": () => true,
  "usageLimits.tryStarted": () => undefined,
  "usageLimits.failed": () => undefined,
  "usageLimits.notOffered": () => undefined,
  "tasks.threadId": (a) => `thread-${a[0]}`,
  "tasks.openTaskIds": () => [],
  "tasks.limit": () => 2,
  "tasks.oneTurnAtATime": () => false,
  "tasks.isRoutineThread": () => false,
  "tasks.taskReport": () => null,
  "channels.mayDrain": () => true,
  "channels.store.assignmentForDelivery": () => null,
  "channels.store.context": () => ({ threadId: "chan-thread" }),
  "channels.delta": () => null,
  "channels.sendsDelta": () => false,
  "channels.resumesAfterSubtasks": () => false,
  "channels.deliveryUncertain": () => undefined,
  "messaging.inMessagingLane": () => false,
  "messaging.ownsDelivery": () => false,
  "messaging.threadForDelivery": () => null,
  "messaging.delta": () => null,
  "messaging.sendsDelta": () => false,
  "messaging.accepted": () => undefined,
  "messaging.deliverySettled": () => undefined,
  "messaging.deliveryFailed": () => undefined,
  "threads.holdRuntimeRefresh": () => "refresh-hold-1",
  "threads.consumePendingHandoff": () => undefined,
  "threads.approvalPolicy": () => "on-request",
  "threads.logRecovery": () => undefined,
  "hooks.isDeleting": () => false,
  "hooks.isStopping": () => false,
  "hooks.pendingRuntimeWaits": () => false,
  "hooks.servesModel": () => true,
  "hooks.runsAgainAfterEmptyAnswer": () => false,
  "routines.runsTooFarApartForLongCache": () => false,
  "hooks.followUsageLimit": () => false,
  "hooks.followPendingRuntime": () => false,
  "hooks.settleStaleTaskTurns": () => undefined,
  "hooks.signInWait": () => undefined,
  "hooks.staleTurnSettlement": () => null,
  "hooks.orphanedDeliveryRecovery": () => null,
  "hooks.dropRequestedNewChat": () => undefined,
  "hooks.redactMcp": (a) => String(a[0]).replace(/sk-[a-z0-9]+/g, "[redacted]"),
  "hooks.tagReferences": () => ({ tab: () => null, thread: () => null }),
  "hooks.liveVoiceRelayed": () => null,
  "hooks.fromChrome": () => false,
  "hooks.mayContinueOnBackup": () => false,
  "hooks.mayFailOver": () => false,
  "hooks.turnEnded": () => false,
  "hooks.turnRestarting": () => undefined,
  "hooks.deliveriesStarting": () => undefined,
  "hooks.emitError": () => undefined,
  "personAccounts.mayStart": () => true,
  "personAccounts.accountBlock": () => null,
  "projectContext.chatRuntimeOverride": () => null,
  "projectProviderUse.block": () => null,
  "sessionSettings.sessionSettingsOverrides": () => ({}),
  "workspace.agentWorkingDirectory": (a) => a[0].workspacePath ?? "/codebot/agents/a1",
  "workspace.workspaceWritableRoots": (a) => [a[0].workspacePath ?? "/codebot/agents/a1", a[1]],
  "workspace.codexSandboxPolicy": () => ({ type: "workspaceWrite", writableRoots: [], networkAccess: true }),
  "crypto.randomUUID": () => "00000000-0000-4000-8000-000000000001",
  "userErrors.classifyUserError": () => "unknown",
  "i18n.matchingSourceKeys": () => [],
  "i18n.isFixedSourceText": () => false,
};
// effect defaults: the answer, or `{$fail: error}`
const EFFECTS: Record<string, (args: any[]) => any> = {
  "planContinuation.claim": () => "Continue with the next step of your plan.",
  "planContinuation.cancel": () => undefined,
  "mailbox.settlePlanContinuations": () => [],
  "hooks.startRequestedNewChat": () => undefined,
  "hooks.requeueChannelDelivery": () => false,
  "compaction.expectInput": () => undefined,
  "compaction.reserve": () => false,
  "compaction.request": () => undefined,
  "mailbox.markStarting": () => undefined,
  "mailbox.verifyDeliveryAttachments": () => undefined,
  "mailbox.markTerminal": () => undefined,
  "mailbox.restoreQueued": () => undefined,
  "mailbox.markRunning": () => undefined,
  "mailbox.answerFailedRequest": () => null,
  "store.getOrCreate": (a) => scenario.agents.find((x) => x.id === a[0]),
  "store.ensureThreadId": (a) => `pub-${a[0]}`,
  "workspace.checkAgentFolders": () => undefined,
  "threads.applyPendingRuntimeRefresh": () => undefined,
  "threads.startRoutineThread": () => "ext-routine-1",
  "threads.ensureThread": (a) => `ext-${a[0].id}`,
  "threads.requestWithArchivedThreadRecovery": () => ({ turn: { id: "t1" } }),
  "threads.deletePendingHandoff": () => undefined,
  "threads.closeRoutineThread": () => undefined,
  "providers.ensureAgentClient": (a) => clientFor(`c-${a[0].id}`, a[0].provider),
  "providers.refreshProvider": () => undefined,
  "messaging.prepare": () => ({ threadId: "msg-thread" }),
  "channels.prepare": () => null,
  "channels.accepted": () => undefined,
  "channels.deliveryFailed": () => undefined,
  "usageLimits.reached": () => undefined,
};
let startedInOp = false;
const STATE: Record<string, (args: any[]) => void> = {
  "mailbox.markStarting": (a) => {
    startedInOp = true;
    status.set(a[0], { status: "starting", turnId: null });
  },
  "mailbox.markRunning": (a) => status.set(a[0], { status: "running", turnId: a[1] }),
  "mailbox.markTerminal": (a) => status.set(a[0], { status: a[1], turnId: contextOf(a[0])?.delivery.turnId ?? null }),
  "mailbox.restoreQueued": (a) => status.set(a[0], { status: "queued", turnId: null }),
  // the other ends of a lane run that picked its delivery
  "planContinuation.cancel": () => {
    startedInOp = true;
  },
  "compaction.request": () => {
    startedInOp = true;
  },
};
const HANDLES: Record<string, string> = {
  "memory.reserveTurn": "memory.releaseTurn",
  "threads.holdRuntimeRefresh": "threads.releaseRuntimeRefresh",
};

function port(name: string, ...args: any[]): any {
  if (name in EFFECTS) {
    const ret = answerOf(name, args, () => EFFECTS[name](args));
    if (failsWith(ret)) {
      const error = makeError(ret.$fail);
      record(name, args, undefined, error);
      return Effect.fail(new DepFailed(error));
    }
    record(name, args, ret);
    STATE[name]?.(args);
    if (name === "providers.ensureAgentClient" && ret && !ret[CLIENT])
      return Effect.succeed(clientFor(ret.id, ret.provider));
    return Effect.succeed(ret);
  }
  const fallback = SYNC[name];
  if (!fallback) throw new Error(`unmodeled ${name}`);
  const ret = answerOf(name, args, () => fallback(args));
  if (failsWith(ret)) {
    const error = makeError(ret.$fail);
    record(name, args, undefined, error);
    throw error;
  }
  record(name, args, ret);
  if (name === "conversation.loadedClientFor" && typeof ret === "string") return clients.get(ret) ?? null;
  if (name in HANDLES) return () => record(HANDLES[name], [ret], null);
  return ret;
}
const dep = (prefix: string, props: string[] = []) =>
  new Proxy({} as any, {
    get(_t, p: any) {
      if (typeof p !== "string" || p === "then") return undefined;
      const name = `${prefix}.${p}`;
      if (p === "database") return dep(name);
      if (props.includes(p)) return port(name);
      return (...args: any[]) => port(name, ...args);
    },
  });

// ---------------------------------------------------------------- module ports
const real = (path: string) => import(path);
const sandbox = await real(`${SRC}/agent/workspace-sandbox`);
mock.module(`${SRC}/agent/workspace-sandbox`, () => ({
  ...sandbox,
  agentWorkingDirectory: (...a: any[]) => port("workspace.agentWorkingDirectory", ...a),
  workspaceWritableRoots: (...a: any[]) => port("workspace.workspaceWritableRoots", ...a),
  codexSandboxPolicy: (...a: any[]) => port("workspace.codexSandboxPolicy", ...a),
  checkAgentFolders: (...a: any[]) => port("workspace.checkAgentFolders", ...a),
}));
const settings = await real(`${SRC}/agent/session-settings`);
mock.module(`${SRC}/agent/session-settings`, () => ({
  ...settings,
  sessionSettingsOverrides: (...a: any[]) => port("sessionSettings.sessionSettingsOverrides", ...a),
}));
const project = await real(`${SRC}/projects/project-context`);
mock.module(`${SRC}/projects/project-context`, () => ({
  ...project,
  chatRuntimeOverride: (...a: any[]) => port("projectContext.chatRuntimeOverride", ...a),
  projectProviderUse: () => ({ block: (...a: any[]) => port("projectProviderUse.block", ...a) }),
}));
const accounts = await real(`${SRC}/agent/person-accounts`);
mock.module(`${SRC}/agent/person-accounts`, () => ({
  ...accounts,
  accountBlock: (...a: any[]) => port("personAccounts.accountBlock", ...a),
}));
const crypto = await import("node:crypto");
mock.module("node:crypto", () => ({ ...crypto, randomUUID: () => port("crypto.randomUUID") }));
const content = await real(`${SRC}/agent/delivery-content`);
const realPromptInput = content.deliveryPromptInput;
mock.module(`${SRC}/agent/delivery-content`, () => ({
  ...content,
  deliveryPromptInput: (item: any, options: any) => {
    const ret = realPromptInput(item, options);
    record("deliveryContent.deliveryPromptInput", [item, options], ret);
    return ret;
  },
}));
const userErrors = await import("@codebot/user-errors");
const realClassify = userErrors.classifyUserError;
mock.module("@codebot/user-errors", () => ({
  ...userErrors,
  classifyUserError: (e: any) => {
    const ret = answerOf("userErrors.classifyUserError", [e?.message ?? ""], () => realClassify(e));
    record("userErrors.classifyUserError", [e instanceof Error ? { $error: e.message } : e], ret);
    return ret;
  },
}));
const i18n = await import("@codebot/i18n/source");
const realMatching = i18n.matchingSourceKeys;
const realFixed = i18n.isFixedSourceText;
let insideI18n = false;
mock.module("@codebot/i18n/source", () => ({
  ...i18n,
  // isFixedSourceText calls matchingSourceKeys itself: only the outer call is the scheduler's
  matchingSourceKeys: (text: string) => {
    const ret = realMatching(text);
    if (!insideI18n) record("i18n.matchingSourceKeys", [text], ret);
    return ret;
  },
  isFixedSourceText: (text: string) => {
    insideI18n = true;
    let ret: boolean;
    try {
      ret = realFixed(text);
    } finally {
      insideI18n = false;
    }
    record("i18n.isFixedSourceText", [text], ret);
    return ret;
  },
}));
accounts.setPersonAccountsSource(dep("personAccounts"));

const { DrainScheduler } = await import(`${SRC}/agent/drain-scheduler`);

// ---------------------------------------------------------------- timers
// Effect sleeps (the default clock) end in setTimeout; delays of a second or more are the scheduler's timers.
let nextHandle = 0;
const sleeps = new Map<number, () => void>();
const realSetTimeout = globalThis.setTimeout;
const realClearTimeout = globalThis.clearTimeout;
(globalThis as any).setTimeout = (fn: any, ms?: number, ...rest: any[]) => {
  if (!ms || ms < 1000) return realSetTimeout(fn, ms, ...rest);
  const handle = ++nextHandle;
  record("timers.set", [ms], handle);
  sleeps.set(handle, () => fn(...rest));
  return { $timer: handle };
};
(globalThis as any).clearTimeout = (handle: any) => {
  if (handle && typeof handle === "object" && "$timer" in handle) {
    if (sleeps.delete(handle.$timer)) record("timers.clear", [handle.$timer], null);
    return;
  }
  return realClearTimeout(handle);
};

function build() {
  return new DrainScheduler({
    store: dep("store", ["sharedRoot"]),
    mailbox: dep("mailbox"),
    mailboxSync: dep("mailboxSync"),
    conversation: dep("conversation"),
    providers: dep("providers"),
    duplication: dep("duplication"),
    profileSave: dep("profileSave"),
    compaction: dep("compaction"),
    routines: dep("routines"),
    threads: dep("threads"),
    memory: dep("memory"),
    usageLimits: dep("usageLimits"),
    planContinuation: dep("planContinuation"),
    tasks: dep("tasks"),
    hooks: dep("hooks"),
    channels: {
      ...Object.fromEntries(
        [
          "mayDrain",
          "delta",
          "sendsDelta",
          "resumesAfterSubtasks",
          "deliveryUncertain",
          "prepare",
          "accepted",
          "deliveryFailed",
        ].map((m) => [m, (...a: any[]) => port(`channels.${m}`, ...a)]),
      ),
      store: dep("channels.store"),
    } as any,
    messaging: dep("messaging"),
  } as any);
}
const flush = async () => {
  for (let i = 0; i < 6; i++) await new Promise((r) => setImmediate(r));
};

// ---------------------------------------------------------------- scenarios
const codex = {
  id: "a1",
  name: "Mia",
  provider: "codex",
  model: "m1",
  reasoningEffort: "medium",
  threadId: "pub-a1",
  workspacePath: "/work",
  access: "workspace",
};
const claude = {
  id: "a2",
  name: "Noah",
  provider: "claude",
  model: "m2",
  reasoningEffort: "high",
  threadId: "pub-a2",
  workspacePath: "/work2",
  access: "workspace",
};
const delivery = (id: string, text: string, extra: any = {}, context: any = {}) => ({
  delivery: {
    id,
    messageId: `m-${id}`,
    recipientAgentId: "a1",
    sender: { kind: "user" },
    text,
    createdAt: "2025-12-31T23:59:00.000Z",
    status: "queued",
    attachments: [],
    replyToMessageId: null,
    turnId: null,
    ...extra,
  },
  managedAttachments: [],
  ...context,
});
const snap = (agentId: string, threadId: string, messages: any[] = [], active: string | null = null) => ({
  agentId,
  threadId,
  activeTurnId: active,
  revision: 2,
  messages,
});
const scenarios: Scenario[] = [];
const add = (name: string, cfg: Partial<Scenario>, ops: any[] = [{ op: "drainAgent", agent: "a1" }]) =>
  scenarios.push({
    name,
    answers: {},
    agents: [codex, claude],
    deliveries: [],
    snapshots: { "a1|pub-a1": snap("a1", "pub-a1") },
    ops,
    ...cfg,
  } as Scenario);
const fail = (kind: string, extra: any = {}) => ({ $fail: { kind, message: extra.message ?? kind, ...extra } });

// starts that run
add("user-start", { deliveries: [delivery("d1", "Please fix the bug")] });
add("user-batch", {
  deliveries: [
    delivery("d1", "Please fix the bug"),
    delivery("d2", "Also the tests", { createdAt: "2025-12-31T23:59:10.000Z" }),
    delivery("d3", "And the docs", { createdAt: "2025-12-31T23:59:20.000Z" }),
  ],
  answers: {
    "mailbox.userMessagesToStartWith": [delivery("d2", "Also the tests"), delivery("d3", "And the docs")],
    "mailbox.verifyDeliveryAttachments|d3": fail("Error", { message: "The file sk-abc123 is gone." }),
  },
});
add("agent-request", {
  deliveries: [
    delivery(
      "d1",
      "Check the logs",
      { sender: { kind: "agent", agentId: "a2" }, replyToMessageId: "m-x", expectsReply: false },
      { senderTaskId: "task7" },
    ),
  ],
  answers: {
    "mailbox.repliesToStartWith": [
      delivery("d4", "Here are more", { sender: { kind: "agent", agentId: "a3" }, replyToMessageId: "m-x" }),
    ],
    "mailbox.followsUpOwnAnswer": true,
    "mailbox.stillWorkingRecipients": ["a3"],
    "mailbox.unansweredRecipients": ["a3", "a4"],
  },
});
add("routine-own-session", {
  deliveries: [
    delivery("d1", "Check the inbox", {
      sender: {
        kind: "routine",
        routineId: "r1",
        runId: "run1",
        routineName: "Inbox",
        scheduledFor: "2026-01-01T00:00:00.000Z",
      },
    }),
  ],
  answers: {
    "routines.runForDelivery": { id: "run1" },
    "routines.skippedBefore": { count: 2, reasons: ["The computer was asleep."] },
  },
});
add("routine-turn-ends-at-once", {
  deliveries: [
    delivery("d1", "Check the inbox", {
      sender: {
        kind: "routine",
        routineId: "r1",
        runId: "run1",
        routineName: "Inbox",
        scheduledFor: "2026-01-01T00:00:00.000Z",
      },
    }),
  ],
  answers: { "hooks.turnEnded": true, "channels.store.assignmentForDelivery": null },
});
add("plan-continuation", {
  agents: [{ ...codex, provider: "claude" }, claude],
  deliveries: [delivery("d1", "Continue", {}, { planContinuation: { queued: true } })],
  answers: {
    "mailbox.planContinuationsToStartWith": [],
    "threads.consumePendingHandoff": "Earlier chat: ...",
    "mailbox.laneQueuedIds": [],
  },
});
add("plan-continuation-ended", {
  deliveries: [delivery("d1", "Continue", {}, { planContinuation: { queued: true } })],
  answers: {
    "planContinuation.claim": null,
    "mailbox.settlePlanContinuations": ["d1"],
    "conversation.loadedSnapshot": snap("a1", "pub-a1", [{ id: "d1", text: "Continue" }]),
  },
});
add("plan-continuation-end-fails", {
  deliveries: [delivery("d1", "Continue", {}, { planContinuation: { queued: true } })],
  answers: {
    "planContinuation.claim": null,
    "mailbox.settlePlanContinuations": fail("Error", { message: "database locked" }),
  },
});
add("compaction-reserved", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: { "store.database.activeProviderSession": { externalSessionId: "ext-a1" }, "compaction.reserve": true },
});
add("resume-after-usage-limit", {
  agents: [{ ...codex, provider: "claude", fastMode: true }, claude],
  deliveries: [
    delivery("d1", "Please fix the bug", {}, { resumeAfterUsageLimit: { turnId: "t0", workSteps: "ran tests" } }),
  ],
  answers: {
    "providers.agentClientRunning": false,
    "providers.listModels": [{ provider: "claude", id: "m1", fastServiceTier: "priority" }],
  },
});
add(
  "task-thread-archived",
  {
    deliveries: [delivery("d1", "Do the task", {}, { lane: "task1", taskId: "task1" })],
    answers: { "tasks.threadId": null },
  },
  [{ op: "scheduleDrain", agent: "a1" }],
);
add(
  "task-thread-runs",
  {
    deliveries: [delivery("d1", "Do the task", {}, { lane: "task1", taskId: "task1" })],
    snapshots: { "a1|thread-task1": snap("a1", "thread-task1") },
  },
  [{ op: "scheduleDrain", agent: "a1" }],
);
add(
  "channel-assignment",
  {
    deliveries: [delivery("d1", "Build the page", {}, { lane: "\u0001channel:c1" })],
    answers: {
      "channels.store.assignmentForDelivery": { channelId: "c1", agentId: "a1" },
      "channels.prepare": { threadId: "chan-thread", text: "Channel brief" },
      "channels.delta": { text: "Only the new lines" },
      "channels.sendsDelta": true,
      "channels.resumesAfterSubtasks": true,
    },
  },
  [{ op: "scheduleDrain", agent: "a1" }],
);
add(
  "channel-deleted",
  {
    deliveries: [delivery("d1", "Build the page", {}, { lane: "\u0001channel:c1" })],
    answers: { "channels.store.assignmentForDelivery": { channelId: "c1", agentId: "a1" }, "channels.prepare": null },
  },
  [{ op: "scheduleDrain", agent: "a1" }],
);
add(
  "messaging-delivery",
  {
    deliveries: [delivery("d1", "hi from the phone", {}, { lane: "\u0001messaging" })],
    answers: {
      "messaging.ownsDelivery": true,
      "messaging.threadForDelivery": "msg-thread",
      "messaging.prepare": { threadId: "msg-thread", text: "From the phone" },
    },
  },
  [{ op: "scheduleDrain", agent: "a1" }],
);
add("snapshot-busy", {
  deliveries: [delivery("d1", "Please fix the bug")],
  snapshots: { "a1|pub-a1": snap("a1", "pub-a1", [], "t9") },
});
add("welcome-and-handoff", {
  deliveries: [delivery("d1", "Hello")],
  answers: {
    "mailbox.isWelcomeDelivery": true,
    "threads.consumePendingHandoff": "Earlier chat: the user asked for X.",
    "threads.deletePendingHandoff": fail("Error", { message: "file locked" }),
  },
});
add("service-tier", {
  agents: [{ ...codex, fastMode: true, ultrafast: true }, claude],
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: {
    "providers.accountModels": [{ provider: "codex", id: "m1", fastServiceTier: "fast", ultrafastServiceTier: "flex" }],
  },
});

// start errors
const start = (error: any) => ({ "threads.requestWithArchivedThreadRecovery": error });
add("compaction-refusal", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: start(
    fail("AppServerError", {
      message: "failed to submit turn input: ActiveTurnNotSteerable { turn_kind: Compact }",
      code: -32603,
    }),
  ),
});
add("missing-session-recovered", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: {
    "threads.requestWithArchivedThreadRecovery": {
      $seq: [fail("AppServerError", { message: "thread not found: ext-a1", code: -32600 }), { turn: { id: "t2" } }],
    },
    "conversation.loadedClientFor": "c-a1",
  },
});
add("turn-active", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: start(fail("ProviderTurnActiveError", { providerName: "Codex" })),
});
add(
  "session-busy-retries",
  {
    deliveries: [delivery("d1", "Please fix the bug")],
    answers: start(fail("ProviderSessionBusyError", { providerName: "Kimi" })),
  },
  [
    { op: "drainAgent", agent: "a1" },
    { op: "fire", handle: 1 },
  ],
);
add(
  "resume-timeouts",
  {
    deliveries: [delivery("d1", "Please fix the bug")],
    answers: {
      "threads.ensureThread": fail("RequestTimeoutError", { providerName: "Codex", method: "thread/resume" }),
    },
  },
  [
    { op: "drainAgent", agent: "a1" },
    { op: "fire", handle: 1 },
    { op: "fire", handle: 2 },
    { op: "fire", handle: 3 },
  ],
);
add("provider-stopped", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: {
    "providers.ensureAgentClient": fail("ProviderStoppedError", { providerName: "Codex", message: "Codex exited." }),
  },
});
add("model-not-offered", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: {
    ...start(fail("ProviderModelNotOfferedError", { providerName: "Codex", model: "m1" })),
    "hooks.mayFailOver": true,
  },
});
add("model-limited", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: {
    ...start(fail("ProviderModelLimitedError", { message: "Rate limited. Try again in 20 minutes." })),
    "hooks.mayFailOver": true,
    "hooks.followUsageLimit": true,
  },
});
add(
  "routine-provider-start-retry",
  {
    deliveries: [
      delivery(
        "d1",
        "Check the inbox",
        {
          sender: {
            kind: "routine",
            routineId: "r1",
            runId: "run1",
            routineName: "Inbox",
            scheduledFor: "2026-01-01T00:00:00.000Z",
          },
        },
        { lane: "task9", taskId: "task9" },
      ),
    ],
    answers: {
      "providers.ensureAgentClient": fail("Error", { message: "codex did not start" }),
      "mailbox.laneQueuedIds": [],
    },
  },
  [{ op: "scheduleDrain", agent: "a1" }],
);
{
  const routineRun = () =>
    delivery(
      "d1",
      "Check the inbox",
      {
        sender: {
          kind: "routine",
          routineId: "r1",
          runId: "run1",
          routineName: "Inbox",
          scheduledFor: "2026-01-01T00:00:00.000Z",
        },
      },
      { lane: "task9", taskId: "task9" },
    );
  const startFails = {
    "providers.ensureAgentClient": fail("Error", { message: "codex did not start" }),
    "mailbox.laneQueuedIds": [],
  };
  add(
    "routine-start-retry-waits-again",
    {
      deliveries: [routineRun()],
      answers: { ...startFails, "providers.isReady": { $seq: [true, true, true, true, false] } },
    },
    [
      { op: "scheduleDrain", agent: "a1" },
      { op: "fire", handle: 1 },
    ],
  );
  add(
    "routine-start-retry-provider-back",
    {
      deliveries: [routineRun()],
      answers: { ...startFails, "providers.status": { providers: [{ id: "codex", state: "available" }] } },
    },
    [
      { op: "scheduleDrain", agent: "a1" },
      { op: "fire", handle: 1 },
    ],
  );
  add("routine-start-retry-provider-resumed", { deliveries: [routineRun()], answers: startFails }, [
    { op: "scheduleDrain", agent: "a1" },
    { op: "providerResumed", provider: "codex" },
  ]);
}
add(
  "turn-start-unconfirmed-resumed",
  {
    deliveries: [delivery("d1", "Please fix the bug")],
    answers: start(fail("RequestTimeoutError", { providerName: "Codex", method: "turn/start" })),
  },
  [
    { op: "drainAgent", agent: "a1" },
    { op: "settleUnconfirmedStart", delivery: "d1" },
  ],
);
add(
  "turn-start-unconfirmed-abandoned",
  {
    deliveries: [
      delivery("d1", "Check the inbox", {
        sender: {
          kind: "routine",
          routineId: "r1",
          runId: "run1",
          routineName: "Inbox",
          scheduledFor: "2026-01-01T00:00:00.000Z",
        },
      }),
    ],
    answers: {
      ...start(fail("RequestTimeoutError", { providerName: "Codex", method: "turn/start" })),
      "channels.store.assignmentForDelivery": null,
    },
  },
  [
    { op: "drainAgent", agent: "a1" },
    { op: "fire", handle: 1 },
  ],
);
add(
  "turn-start-unconfirmed-settle-fails",
  {
    deliveries: [delivery("d1", "Please fix the bug")],
    answers: {
      ...start(fail("RequestTimeoutError", { providerName: "Codex", method: "turn/start" })),
      "mailbox.markTerminal": fail("Error", { message: "mailbox closed" }),
    },
  },
  [
    { op: "drainAgent", agent: "a1" },
    { op: "fire", handle: 1 },
  ],
);
add("plan-limit", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: start(fail("Error", { message: "You've hit your usage limit. Upgrade to Pro or try again later." })),
});
add(
  "plan-limit-channel",
  {
    deliveries: [
      delivery(
        "d1",
        "Build the page",
        {},
        { lane: "\u0001channel:c1", resumeAfterUsageLimit: { turnId: "t0", workSteps: "" } },
      ),
    ],
    answers: {
      ...start(fail("Error", { message: "You've hit your usage limit. Upgrade to Pro or try again later." })),
      "channels.store.assignmentForDelivery": { channelId: "c1", agentId: "a1" },
      "channels.prepare": { threadId: "chan-thread" },
      "hooks.mayContinueOnBackup": true,
      "hooks.requeueChannelDelivery": true,
    },
  },
  [{ op: "scheduleDrain", agent: "a1" }],
);
add(
  "plan-limit-channel-requeued",
  {
    deliveries: [delivery("d1", "Build the page", {}, { lane: "\u0001channel:c1" })],
    answers: {
      ...start(fail("Error", { message: "You've hit your usage limit. Upgrade to Pro or try again later." })),
      "channels.store.assignmentForDelivery": { channelId: "c1", agentId: "a1" },
      "channels.prepare": { threadId: "chan-thread" },
      "hooks.requeueChannelDelivery": true,
    },
  },
  [{ op: "scheduleDrain", agent: "a1" }],
);
add("start-failed", {
  deliveries: [
    delivery("d1", "Please fix the bug", { sender: { kind: "agent", agentId: "a2" }, replyToMessageId: "m-x" }),
    delivery("d4", "More", { sender: { kind: "agent", agentId: "a3" } }),
  ],
  answers: {
    ...start(fail("Error", { message: "The request failed: sk-abc123 invalid." })),
    "mailbox.repliesToStartWith": [delivery("d4", "More", { sender: { kind: "agent", agentId: "a3" } })],
    "mailbox.answerFailedRequest": "a2",
  },
});
add("start-failed-sign-in", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: {
    "providers.ensureAgentClient": fail("ProviderSignInError", { message: "Sign in to Codex again." }),
    "mailbox.answerFailedRequest": fail("Error", { message: "no mailbox" }),
    "providers.signInRequired": { $seq: [false, false, true] },
  },
});
add("start-failed-auth", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: {
    ...start(fail("Error", { message: "401 Unauthorized" })),
    "providers.status": { providers: [{ id: "codex", message: "401 Unauthorized" }] },
  },
});
add("thread-in-use", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: start(fail("AppServerError", { message: "thread ext-a1 already has an active writer", code: -32600 })),
});
add("session-start-timeout", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: { "threads.ensureThread": fail("RequestTimeoutError", { providerName: "Codex", method: "thread/start" }) },
});
add("endpoint-removed", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: { "hooks.servesModel|m1|codex|1": false },
});
add("account-blocked", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: { "personAccounts.accountBlock": "This account is paused." },
});
add("confirmed-then-failed", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: { "mailbox.markRunning": fail("Error", { message: "database locked" }) },
});
add("settings-conflict", {
  deliveries: [delivery("d1", "Please fix the bug")],
  answers: { "threads.ensureThread": fail("ProviderSettingsConflictError", { providerName: "Kimi" }) },
});

// ---------------------------------------------------------------- run
const outScenarios: any[] = [];
let failures = 0;
for (const s of scenarios) {
  if (process.env.TRACE) process.stderr.write(`> ${s.name}\n`);
  scenario = s;
  nowMs = Date.parse("2026-01-01T00:00:00.000Z");
  calls.clear();
  status.clear();
  snapshots.clear();
  clients.clear();
  sleeps.clear();
  nextHandle = 0;
  for (const [k, v] of Object.entries(s.snapshots)) snapshots.set(k, structuredClone(v));
  const scheduler: any = build();
  const ops: any[] = [];
  let error: string | null = null;
  for (const op of s.ops) {
    nowMs += 1000;
    log = [];
    startedInOp = false;
    try {
      const run = (effect: any) => Effect.runFork(effect);
      if (op.op === "drainAgent") run(scheduler.drainAgent(op.agent));
      else if (op.op === "scheduleDrain") scheduler.scheduleDrain(op.agent);
      else if (op.op === "providerResumed") scheduler.providerResumed(op.provider);
      else if (op.op === "settleUnconfirmedStart") run(scheduler.settleUnconfirmedStart(op.delivery));
      else if (op.op === "fire") {
        const wake = sleeps.get(op.handle);
        if (!wake) throw new Error(`no sleep ${op.handle}`);
        sleeps.delete(op.handle);
        wake();
      }
      await flush();
    } catch (e: any) {
      error = String(e?.message ?? e);
    }
    ops.push({ op, now: nowMs, calls: log });
    if (error) break;
  }
  if (error) {
    failures++;
    console.error(`scenario ${s.name} failed: ${error}`);
  }
  const unmodeled = log.find((c) => String(c.k).startsWith("unmodeled"));
  if (unmodeled) console.error(`scenario ${s.name}: ${unmodeled.k}`);
  log = [];
  scheduler.dispose();
  const final: Record<string, any> = {};
  for (const [k, v] of snapshots) final[k] = blob(v);
  outScenarios.push({
    name: s.name,
    setup: {
      agents: s.agents,
      snapshots: Object.fromEntries(Object.entries(s.snapshots).map(([k, v]) => [k, blob(v)])),
    },
    ops,
    final,
    error,
  });
}
writeFileSync(join(out, "start-delivery.json"), JSON.stringify({ blobs, scenarios: outScenarios }));
console.log(
  `wrote start-delivery.json ${outScenarios.length} scenarios, ${outScenarios.reduce((n, s) => n + s.ops.reduce((m: number, o: any) => m + o.calls.length, 0), 0)} calls, ${blobs.length} snapshots, ${failures} failures`,
);
