// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/attention-host.json: what the Electron app gives for the attention channels of the agent host.
//
// 1. `decoders`: the payload decoders of the six channels (`parsePromptResponse`, `parseApprovalResponse`,
//    `parseReadPendingApprovalInput`, `parseBrowserTakeoverResponse`, `parseLocalBrowserSecretResponse` and the scoped
//    envelope `agentRequest`), each with its value or the text of its error.
// 2. `scenarios`: scripted flows over the REAL AttentionRegistry, with the parts of AgentService that the Rust host
//    does not have yet given as the Rust stand-ins give them (no Vault, no password manager, no secure input, no
//    browser tabs, no messaging, no routines). Each step records its result or error (message and reference, as the
//    local handler throws it: `runCauseEffect` throws the cause), the agent events in order, the client answers, and
//    the tool approval decisions that settled. The races: an approval answered while its turn stops, a prompt that
//    times out, a takeover that is cancelled.
//
// Faked in this process only: `Date` and `setTimeout` (a fake clock; "advance" fires the due timers in due order) and
// `randomUUID` (h1, h2, ...).
// Run from the repo root:  ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/agent-host/tools/record-attention-host.ts
import { mock } from "bun:test";
import * as realCrypto from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v ?? null));

let uuids = 0;
mock.module("node:crypto", () => ({ ...realCrypto, randomUUID: () => `h${++uuids}` }));

// ---- fake clock ----
const START = 1_765_000_000_000;
let now = START;
const RealDate = Date;
class FakeDate extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(now);
    else super(...(args as [any]));
  }
  static now() {
    return now;
  }
}
(globalThis as any).Date = FakeDate;
let seq = 0;
let timers: { seq: number; due: number; fn: () => void; cleared: boolean }[] = [];
(globalThis as any).setTimeout = (fn: () => void, ms?: number) => {
  const delay = typeof ms === "number" && ms >= 1 && ms <= 2147483647 ? ms : 1;
  const timer = { seq: ++seq, due: now + delay, fn, cleared: false, unref() { return timer; } };
  timers.push(timer);
  return timer;
};
(globalThis as any).clearTimeout = (timer: any) => {
  if (timer && typeof timer === "object" && "seq" in timer) timer.cleared = true;
};
const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise((resolve) => setImmediate(resolve));
};

const { Effect, Exit } = await import("effect");
const { AttentionRegistry } = await import(join(root, "src/backend/agent/attention-registry.ts"));
const inputs = await import(join(root, "src/main/ipc/agent-inputs.ts"));
const secrets = await import(join(root, "packages/contracts/src/ipc-browser-secret.ts"));
const { pendingPromptsWithinLimits } = await import(join(root, "packages/contracts/src/team-protocol/pending-prompts-v1.ts"));
const { errorReference } = await import(join(root, "packages/user-errors/src/reference.ts"));
const { redactText } = await import("@codebot/logging");

// ---- 1. decoders ----
const decoders: any[] = [];
const decode = (decoder: string, fn: (value: unknown) => unknown, input: unknown) => {
  try {
    decoders.push({ decoder, input, ok: clone(fn(input)) });
  } catch (error: any) {
    decoders.push({ decoder, input, error: String(error?.message ?? error) });
  }
};
const long = (n: number, c = "a") => c.repeat(n);
const scope = (value: unknown) => inputs.agentRequest((payload: unknown) => payload)(value);
for (const input of [
  { serverId: "local", payload: { a: 1 } },
  { serverId: "local" },
  { serverId: " ", payload: 1 },
  { serverId: long(129) },
  { payload: 1 },
  [],
  null,
  "local",
])
  decode("scope", scope, input);
for (const input of [
  { requestId: 3, answers: { q1: ["Yes"] } },
  { requestId: 3.0, answers: { b: ["x"], "1": [], "0": ["y"] } },
  { requestId: "r1", answers: {} },
  { requestId: 1.5, answers: {} },
  { requestId: -0, answers: {} },
  { requestId: 9007199254740991, answers: {} },
  { requestId: 9007199254740992, answers: {} },
  { requestId: "", answers: {} },
  { requestId: long(128), answers: {} },
  { requestId: long(129), answers: {} },
  { requestId: true, answers: {} },
  { requestId: "r1" },
  { requestId: "r1", answers: [] },
  { requestId: "r1", answers: null },
  { requestId: "r1", answers: { q: [1] } },
  { requestId: "r1", answers: { q: "Yes" } },
  { requestId: "r1", answers: { [long(129)]: [] } },
  { requestId: "r1", answers: { q: Array.from({ length: 33 }, () => "x") } },
  { requestId: "r1", answers: Object.fromEntries(Array.from({ length: 33 }, (_, i) => [`q${i}`, []])) },
  { requestId: "r1", answers: { q: [long(100_001)] } },
  { requestId: "r1", answers: { q: [long(60_000)], p: [long(40_000)] } },
  { requestId: "r1", answers: { q: [long(60_000)], p: [long(40_001)] } },
  { requestId: "r1", answers: { q: ["é😀"] } },
  [],
  null,
])
  decode("prompt", inputs.parsePromptResponse, input);
for (const input of [
  { requestId: 1, decision: "accept" },
  { requestId: "a", decision: "decline" },
  { requestId: "a", decision: "cancel" },
  { requestId: 1.5, decision: "accept" },
  { requestId: "", decision: "accept" },
  { requestId: null, decision: "accept" },
  { decision: "accept" },
  [],
])
  decode("approval", inputs.parseApprovalResponse, input);
for (const input of [
  { agentId: "a1", requestId: 1 },
  { agentId: "a1", requestId: 1.5 },
  { agentId: "a1", requestId: "r" },
  { agentId: "a1", requestId: "" },
  { agentId: "", requestId: 1 },
  { agentId: long(129), requestId: 1 },
  { agentId: "a1" },
  { agentId: "a1", requestId: false },
  null,
])
  decode("readPending", inputs.parseReadPendingApprovalInput, input);
for (const input of [
  { requestId: 7, decision: "complete" },
  { requestId: "t", decision: "cancel" },
  { requestId: 7, decision: "accept" },
  { requestId: 7.5, decision: "complete" },
  { requestId: "", decision: "complete" },
  { decision: "complete" },
  "x",
])
  decode("takeover", inputs.parseBrowserTakeoverResponse, input);
for (const input of [
  { requestId: 1, agentId: "a1", decision: "cancel" },
  { requestId: 1.5, agentId: "a1", decision: "takeover" },
  { requestId: "r", agentId: "a1", decision: "submit", secret: "pw" },
  { requestId: "r", agentId: "a1", decision: "submit", secret: "pw", saveToVault: true },
  { requestId: "r", agentId: "a1", decision: "submit", secret: "pw", saveToVault: false },
  { requestId: "r", agentId: "a1", decision: "submit", secret: "pw", saveToVault: null },
  { requestId: "r", agentId: "a1", decision: "cancel", saveToVault: true },
  { requestId: "r", agentId: "a1", decision: "submit", secret: "" },
  { requestId: "r", agentId: "a1", decision: "submit", secret: long(4096) },
  { requestId: "r", agentId: "a1", decision: "submit", secret: long(4097) },
  { requestId: "r", agentId: "a1", decision: "submit" },
  { requestId: "r", agentId: "a1", decision: "other" },
  { requestId: "", agentId: "a1", decision: "cancel" },
  { requestId: "r", agentId: "", decision: "cancel" },
  { requestId: "r", decision: "cancel" },
  { requestId: true, agentId: "a1", decision: "cancel" },
  [],
])
  decode("secret", secrets.parseLocalBrowserSecretResponse, input);

// ---- 2. scenarios ----
// The threads of the Rust test host: t1 is a thread of a1 (public pub-t1), t2 of a2 (public pub-t2).
const THREADS: Record<string, string> = { t1: "a1", t2: "a2" };
const PUBLIC: Record<string, string> = { t1: "pub-t1", t2: "pub-t2" };
const MAIN: Record<string, string> = { a1: "pub-t1", a2: "pub-t2" };

const approvalRequest = (id: any, threadId: string, turnId: string) => ({
  id,
  method: "item/commandExecution/requestApproval",
  params: { threadId, turnId, itemId: "item-1", command: "ls", cwd: "/work", reason: "List files" },
});
const promptRequest = (id: any, threadId: string, turnId: string, extra: any = {}) => ({
  id,
  method: "item/tool/requestUserInput",
  params: {
    threadId,
    turnId,
    itemId: "item-1",
    questions: [{ id: "q1", header: "Pick", question: "Which one?", options: [{ label: "Yes", description: "" }, { label: "No", description: "d" }] }],
  },
  ...extra,
});
const dynamicRequest = (id: any, threadId: string, turnId: string) => ({
  id,
  method: "item/tool/call",
  params: {
    threadId,
    turnId,
    callId: "call-q",
    namespace: null,
    tool: "request_user_input",
    arguments: { questions: [{ id: "name", header: "Name", question: "Your name?" }] },
  },
});
const takeoverRequest = (id: any, threadId: string, turnId: string) => ({
  id,
  method: "item/tool/call",
  params: { threadId, turnId, callId: "call-t", namespace: "codebot_browser", tool: "request_takeover", arguments: { tabId: "tab-1", reason: "captcha" } },
});
const toolApproval = (requestId: any) => ({
  requestId,
  agentId: "a1",
  threadId: "pub-t1",
  turnId: "turn-1",
  kind: "tool",
  command: "github.create_issue",
  cwd: null,
  reason: "Create an issue",
  grantRoot: null,
  permissions: null,
});

type Step = { op: string; [key: string]: any };
const SCRIPTS: Record<string, Step[]> = {
  approval: [
    { op: "surfaceApproval", client: "c1", request: approvalRequest(1, "t1", "turn-1"), kind: "command" },
    { op: "readPendingApproval", payload: { agentId: "a1", requestId: 1 } },
    { op: "readPendingApproval", payload: { agentId: "a2", requestId: 1 } },
    { op: "readPendingApproval", payload: { agentId: "a1", requestId: "1" } },
    { op: "listPendingPrompts" },
    { op: "respondToApproval", payload: { requestId: 1, decision: "accept" } },
    { op: "respondToApproval", payload: { requestId: 1, decision: "accept" } },
    { op: "readPendingApproval", payload: { agentId: "a1", requestId: 1 } },
    { op: "surfaceApproval", client: "c2", request: approvalRequest("r3", "t2", "turn-2"), kind: "fileChange" },
    { op: "respondToApproval", payload: { requestId: "r3", decision: "decline" } },
    { op: "surfaceApproval", client: "c1", request: approvalRequest(4, "tx", "turn-1"), kind: "command" },
  ],
  "approval-while-stopping": [
    { op: "surfaceApproval", client: "c1", request: approvalRequest("r3", "t1", "turn-1"), kind: "command" },
    { op: "clearForTurn", threadId: "t1", turnId: "turn-1", completed: false },
    { op: "respondToApproval", payload: { requestId: "r3", decision: "accept" } },
    { op: "surfaceApproval", client: "c2", request: approvalRequest(5, "t2", "turn-2"), kind: "command" },
    { op: "running", value: false },
    { op: "respondToApproval", payload: { requestId: 5, decision: "decline" } },
    { op: "running", value: true },
    { op: "surfaceApproval", client: "c2", request: approvalRequest(6, "t2", "turn-2"), kind: "command" },
    { op: "cancelRequest", client: "c2", requestId: 6, stopped: true },
    { op: "respondToApproval", payload: { requestId: 6, decision: "accept" } },
    { op: "hasAttention", agentId: "a2", threadId: "t2", turnId: "turn-2" },
  ],
  "tool-approval": [
    { op: "awaitToolApproval", label: "A", client: "c1", request: { id: 7, params: { threadId: "t1", turnId: "turn-1" } }, approval: toolApproval(7), aborted: false },
    { op: "hasAttention", agentId: "a1", threadId: "t1", turnId: "turn-1" },
    { op: "respondToApproval", payload: { requestId: 7, decision: "decline" } },
    { op: "awaitToolApproval", label: "B", client: "c1", request: { id: 8, params: { threadId: "t1", turnId: "turn-1" } }, approval: toolApproval(8), aborted: true },
    { op: "awaitToolApproval", label: "C", client: "c1", request: { id: 9, params: { threadId: "t1", turnId: "turn-1" } }, approval: toolApproval(9), aborted: false },
    { op: "awaitToolApproval", label: "D", client: "c1", request: { id: 9, params: { threadId: "t1", turnId: "turn-1" } }, approval: toolApproval(9), aborted: false },
    { op: "respondToApproval", payload: { requestId: 9, decision: "accept" } },
    { op: "awaitToolApproval", label: "E", client: "c1", request: { id: 10, params: { threadId: "t1", turnId: "turn-1" } }, approval: toolApproval(10), aborted: false, ownerOnly: true },
    { op: "cancelRequest", client: "c1", requestId: 10, stopped: false },
    { op: "awaitToolApproval", label: "F", client: "c1", request: { id: 11, params: { threadId: "t1", turnId: "turn-1" } }, approval: toolApproval(11), aborted: false },
    { op: "clearForTurn", threadId: "t1", turnId: "turn-1", completed: true },
    { op: "respondToApproval", payload: { requestId: 11, decision: "accept" } },
  ],
  "prompt-timeout": [
    { op: "surfacePrompt", client: "c1", request: promptRequest(2, "t1", "turn-1", { answerBeforeMs: 3_000 }) },
    { op: "listPendingPrompts" },
    { op: "advance", ms: 1_000 },
    { op: "listPendingPrompts" },
    { op: "advance", ms: 4_000 },
    { op: "listPendingPrompts" },
    { op: "respondToPrompt", payload: { requestId: 2, answers: { q1: ["Yes"] } } },
    { op: "surfacePrompt", client: "c2", request: promptRequest(4, "t2", "turn-2", { detachAfterMs: 5_000 }) },
    { op: "advance", ms: 6_000 },
    { op: "listPendingPrompts" },
    { op: "respondToPrompt", payload: { requestId: 4, answers: { q1: ["No"] } } },
    { op: "listPendingPrompts" },
    { op: "advance", ms: 650_000 },
    { op: "listPendingPrompts" },
  ],
  "prompt-answer": [
    { op: "surfacePrompt", client: "c2", request: promptRequest("r6", "t2", "turn-2") },
    { op: "readPendingApproval", payload: { agentId: "a2", requestId: "r6" } },
    { op: "respondToPrompt", payload: { requestId: "r7", answers: { q1: ["Yes"] } } },
    { op: "respondToPrompt", payload: { requestId: "r6", answers: {} } },
    { op: "listPendingPrompts" },
    { op: "respondToPrompt", payload: { requestId: "r6", answers: { q1: ["Yes"] } } },
    { op: "respondToPrompt", payload: { requestId: "r6", answers: { q1: ["Yes"] } } },
    { op: "surfaceDynamicPrompt", client: "c1", request: dynamicRequest(12, "t1", "turn-1") },
    { op: "listPendingPrompts" },
    { op: "respondToPrompt", payload: { requestId: 12, answers: { name: ["Ada"] } } },
    { op: "surfacePrompt", client: "c1", request: promptRequest(13, "t1", "turn-1") },
    { op: "cancelRequest", client: "c1", requestId: 13, stopped: true },
    { op: "listPendingPrompts" },
    { op: "surfacePrompt", client: "c1", request: promptRequest(14, "t1", "turn-1") },
    { op: "clearForTurn", threadId: "t1", turnId: "turn-1", completed: false },
    { op: "listPendingPrompts" },
  ],
  "takeover-cancelled": [
    { op: "surfaceBrowserTakeover", label: "T", client: "c1", request: takeoverRequest(20, "t1", "turn-1") },
    { op: "respondToBrowserTakeover", payload: { requestId: 20, decision: "cancel" } },
    { op: "respondToBrowserSecret", payload: { requestId: 20, agentId: "a1", decision: "cancel" } },
    { op: "respondToBrowserSecret", payload: { requestId: 20, agentId: "a1", decision: "submit", secret: "pw", saveToVault: true } },
    { op: "cancelRequest", client: "c1", requestId: 20, stopped: false },
    { op: "hasAttention", agentId: "a1", threadId: "t1", turnId: "turn-1" },
  ],
};

const scenarios: any[] = [];
for (const [name, script] of Object.entries(SCRIPTS)) {
  now = START;
  timers = [];
  uuids = 0;
  let events: any[] = [];
  let responds: any[] = [];
  const settled: any[] = [];
  let running = true;
  const clients: Record<string, any> = {};
  const providers: Record<string, string> = { c1: "codex", c2: "claude" };
  const clientOf = (label: string) =>
    (clients[label] ??= {
      provider: providers[label],
      userInputNote: false,
      respond: (requestId: any, reply: any) => responds.push(clone({ client: label, requestId, reply })),
      get running() {
        return running;
      },
    });
  const snapshots = new Map<string, any>();
  const emit = (event: any) => events.push(clone(event));
  const registry = new AttentionRegistry({
    conversation: {
      agentForThread: (threadId: string) => THREADS[threadId],
      publicThreadId: (agentId: string, threadId: string) => PUBLIC[threadId] ?? MAIN[agentId] ?? threadId,
      ensureSnapshot: (agentId: string, threadId: string) => {
        const key = `${agentId}|${threadId}`;
        if (!snapshots.has(key)) snapshots.set(key, { agentId, threadId, activeTurnId: null, revision: null, messages: [] });
        return snapshots.get(key);
      },
      emitConversation: () => undefined,
    },
    browser: {
      listTabs: () => [],
      toolCanUseTab: () => false,
      beginTakeover: () => Effect.void,
      endTakeover: () => undefined,
    },
    routines: { markNeedsAttention: () => undefined, markRunningForTurn: () => undefined, runsTurn: () => false },
    workspaceSandboxed: () => false,
    confinedWritesAllowed: () => false,
    messagingThread: () => false,
    messagingRequestTurn: () => false,
    approvalChatThread: (_agentId: string, threadId: string) => threadId,
    emit,
    // `#emitError` of AgentService: the `error` event with the redacted text.
    emitError: (code: string, error: unknown, agentId?: string) =>
      emit({
        type: "error",
        ...(agentId !== undefined ? { agentId } : {}),
        code,
        message: redactText(error instanceof Error ? error.message : String(error)),
      }),
    // The runtime snapshot is not compared (AGENT-PROV's part of the host).
    emitRuntimeSnapshot: () => undefined,
    agentName: () => undefined,
    noteVaultChange: () => undefined,
    apiKeys: null,
    codexSubagentParent: () => undefined,
    lateAnswerTarget: () => null,
    sendLateAnswer: (agentId: string, target: any, text: string, sender: any) =>
      events.push(clone({ lateAnswer: { agentId, target, text, sender: sender ?? null } })),
  } as never);

  const fail = (error: any) => ({ message: String(error?.message ?? error), reference: errorReference(error) });
  const run = async (effect: any) => {
    const exit: any = await Effect.runPromiseExit(effect);
    if (Exit.isSuccess(exit)) return { result: clone(exit.value ?? null) };
    const failed = exit.cause.reasons.find((reason: any) => reason._tag === "Fail")?.error;
    // `AgentLifecycleFailed({ cause: failure.cause })`, and `runCauseEffect` throws the cause.
    if (failed) return { error: fail(failed.cause) };
    return { defect: String(exit.cause) };
  };
  const steps: any[] = [];
  for (const step of script) {
    events = [];
    responds = [];
    settled.length = 0;
    let outcome: any = { result: null };
    try {
      switch (step.op) {
        case "surfaceApproval":
          registry.surfaceApproval(clientOf(step.client), clone(step.request), step.kind);
          break;
        case "surfacePrompt":
          registry.surfacePrompt(clientOf(step.client), clone(step.request));
          break;
        case "surfaceDynamicPrompt":
          registry.surfaceDynamicPrompt(clientOf(step.client), clone(step.request));
          break;
        case "surfaceBrowserTakeover": {
          const fiber = Effect.runFork(registry.surfaceBrowserTakeover(clientOf(step.client), clone(step.request)));
          fiber.addObserver((exit: any) => settled.push({ label: step.label, value: Exit.isSuccess(exit) ? clone(exit.value) : String(exit.cause) }));
          break;
        }
        case "awaitToolApproval": {
          const request = clone(step.request);
          if (step.aborted) {
            const controller = new AbortController();
            controller.abort();
            request.signal = controller.signal;
          }
          const options = step.ownerOnly ? { ownerOnly: true } : {};
          const fiber = Effect.runFork(registry.awaitToolApproval(clientOf(step.client), request, clone(step.approval), options));
          fiber.addObserver((exit: any) => settled.push({ label: step.label, decision: Exit.isSuccess(exit) ? exit.value : String(exit.cause) }));
          break;
        }
        case "respondToApproval":
          outcome = await run(registry.respondToApproval(inputs.parseApprovalResponse(step.payload)));
          break;
        case "respondToPrompt":
          outcome = await run(registry.respondToPrompt(inputs.parsePromptResponse(step.payload), { privileged: true }));
          break;
        case "respondToBrowserTakeover":
          outcome = await run(registry.respondToBrowserTakeover(inputs.parseBrowserTakeoverResponse(step.payload), false));
          break;
        case "respondToBrowserSecret":
          outcome = await run(registry.respondToBrowserSecret(secrets.parseLocalBrowserSecretResponse(step.payload)));
          break;
        case "readPendingApproval": {
          const { agentId, requestId } = inputs.parseReadPendingApprovalInput(step.payload);
          const approval = registry.pendingApproval(requestId);
          outcome = { result: clone(approval?.agentId === agentId ? approval : null) };
          break;
        }
        case "listPendingPrompts":
          outcome = { result: clone(pendingPromptsWithinLimits(registry.pendingPrompts())) };
          break;
        case "clearForTurn":
          registry.clearForTurn(step.threadId, step.turnId, step.completed);
          break;
        case "cancelRequest":
          registry.cancelRequest(clientOf(step.client), step.requestId, step.stopped);
          break;
        case "hasAttention":
          outcome = {
            result: {
              hasAttentionFor: registry.hasAttentionFor(step.agentId),
              hasAttentionForTurn: registry.hasAttentionForTurn(step.threadId, step.turnId),
            },
          };
          break;
        case "running":
          running = step.value;
          break;
        case "advance": {
          const target = now + step.ms;
          for (;;) {
            const due = timers.filter((t) => !t.cleared && t.due <= target).sort((a, b) => a.due - b.due || a.seq - b.seq)[0];
            if (!due) break;
            due.cleared = true;
            now = Math.max(now, due.due);
            due.fn();
            await flush();
          }
          now = target;
          break;
        }
        default:
          throw new Error(`unknown op ${step.op}`);
      }
    } catch (error: any) {
      outcome = { thrown: String(error?.message ?? error) };
    }
    await flush();
    steps.push({ ...clone(step), ...outcome, events: clone(events), responds: clone(responds), settled: clone(settled) });
  }
  scenarios.push({ name, steps });
}

const file = join(out, "attention-host.json");
writeFileSync(file, `${JSON.stringify({ start: START, decoders, scenarios }, null, 1)}\n`);
console.log(`wrote ${decoders.length} decoder cases and ${scenarios.length} scenarios to ${file}`);
