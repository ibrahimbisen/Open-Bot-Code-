// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/tools-router.json from the REAL TypeScript `CodeBotToolRouter.handle`: the server requests
// (approvals, prompts, elicitations, the current time, unknown methods), the shape and namespace checks of
// `item/tool/call`, the Codex subagent parent, the advanced-feature gate, the deferred catalog tools (`tool_search`,
// `tool_describe`, `tool_call`), the scope checks of the history tools, `ask_ui`, `acknowledge_request`,
// `request_location`, and the sender check of `#handleCodeBotTool`. Every service the router reaches is a fake built
// from the scenario's `state`; the fakes log their side effects. The Rust replay (tests/tools_router.rs) builds the same
// fakes from the same state and compares the responses and the effects.
// Run from the repo root:  ~/.bun/bin/bun crates/agent-host/tools/record-tools.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { ADVANCED_FEATURE_IDS } from "../../../packages/contracts/src/ipc-advanced-features";
import { configureAdvancedFeatureGate } from "../../../src/backend/agent/advanced-feature-gate";
import { configureBrowserGate } from "../../../src/backend/agent/browser-gate";
import { CodeBotToolRouter } from "../../../src/backend/agent/codebot-tool-router";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const NOW = Date.parse("2026-06-01T12:00:00.250Z");
Date.now = () => NOW;
/** The UUID that the Rust fake gives: the recording writes every random UUID as this one. */
const UUID = "00000000-0000-4000-8000-000000000000";
const UUID_PATTERN = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g;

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
const r = rng(20261210);
const pick = <T>(l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
const chance = (p: number) => r() < p;
const plain = (v: any) =>
  v === undefined ? null : JSON.parse(JSON.stringify(v).replace(UUID_PATTERN, (found) => (found === UUID ? found : UUID)));

let fx: any[] = [];
const log = (...entry: any[]) => fx.push(plain(entry));

function strict(name: string, impl: Record<string, any>): any {
  return new Proxy(impl, {
    get(target, key) {
      if (key in target) return (target as any)[key];
      if (typeof key === "symbol" || key === "then" || key === "toJSON") return undefined;
      throw new Error(`fake ${name}.${String(key)} is missing`);
    },
  });
}

function features(state: any) {
  const off: string[] = state.featuresOff ?? [];
  return Object.fromEntries(ADVANCED_FEATURE_IDS.map((feature) => [feature, !off.includes(feature)]));
}

/** The request as the attention registry reads it (the signal is not data). */
const requestLog = (request: any) => {
  const { signal: _signal, ...rest } = request;
  return rest;
};

function makeRouter(state: any) {
  const agents: any[] = state.agents ?? [];
  const threads: Record<string, string> = state.threads ?? {};
  const publicIds: Record<string, string> = state.public ?? {};
  const surface = (name: string) => (...args: any[]) => {
    if (state.surfaceThrows) throw new Error(state.surfaceThrows);
    log(name, ...args);
  };
  const attention = strict("attention", {
    surfaceApproval: (_client: any, request: any, kind: string) => surface("surfaceApproval")(kind, requestLog(request)),
    surfaceLegacyApproval: (_client: any, request: any) => surface("surfaceLegacyApproval")(requestLog(request)),
    surfacePrompt: (_client: any, request: any) => surface("surfacePrompt")(requestLog(request)),
    surfaceMcpElicitation: (_client: any, request: any) => surface("surfaceMcpElicitation")(requestLog(request)),
    surfaceDynamicPrompt: (_client: any, request: any) => surface("surfaceDynamicPrompt")(requestLog(request)),
    surfaceUiBlock: (_client: any, request: any, block: any, auto: any) =>
      surface("surfaceUiBlock")(requestLog(request), block, auto ?? null),
    cancelRequest: (_client: any, id: any, stopped: boolean) => log("cancelRequest", id, stopped),
  });
  const conversation = strict("conversation", {
    agentForThread: (threadId: string) => threads[threadId] ?? null,
    publicThreadId: (_agentId: string, threadId: string) => publicIds[threadId] ?? threadId,
    historyScope: (threadId: string) => {
      const scope = state.scopes?.[threadId];
      return scope ? { agentId: scope[0], threadId: scope[1] } : null;
    },
  });
  const store = strict("store", {
    list: () => agents,
    agentDefaults: () => state.defaults ?? { quickAcknowledgement: false, planStartAfterMs: null },
  });
  const links: string[] = state.links ?? [];
  const channelThreads: Record<string, string> = state.channels ?? {};
  const mcpConfigs: any[] | null = state.mcpServers ?? null;
  const mcpServers =
    mcpConfigs === null
      ? null
      : strict("mcpServers", {
          list: () => mcpConfigs,
          forAgent: (agentId: string) => mcpConfigs.filter((config: any) => (config.agents ?? [agentId]).includes(agentId)),
        });
  const tasks: Record<string, string> = state.tasks ?? {};
  return new CodeBotToolRouter({
    store,
    mailbox: strict("mailbox", {}),
    mailboxSync: strict("mailboxSync", {}),
    conversation,
    attention,
    codexSubagentParent: (child: string) => state.subagentParents?.[child],
    browser: strict("browser", {}),
    browserUploads: strict("browserUploads", {}),
    attachments: strict("attachments", {}),
    channels: strict("channels", {
      store: strict("channels.store", { channelForThread: (threadId: string) => channelThreads[threadId] ?? null }),
    }),
    messaging: strict("messaging", {
      store: strict("messaging.store", {
        linkForThread: (threadId: string) => (links.includes(threadId) ? { linkId: "link-1", threadId } : null),
      }),
    }),
    routines: strict("routines", {}),
    memories: strict("memories", {}),
    waits: strict("waits", {}),
    tasks: strict("tasks", {
      taskForThread: (threadId: string) => tasks[threadId] ?? null,
      has: (agentId: string, taskId: string) => (state.agentTasks?.[agentId] ?? []).includes(taskId),
      require: (_agentId: string, taskId: string) => ({ id: taskId, threadId: `task-thread-${taskId}` }),
    }),
    messagePins: strict("messagePins", {}),
    drain: strict("drain", {}),
    tables: null,
    sidebarLayout: null,
    libraryFolders: null,
    mcpServers,
    hooks: strict("hooks", {
      listAgents: () => agents,
      emitError: (code: string, error: unknown) =>
        log("emitError", code, error instanceof Error ? error.message : String(error)),
      redactMcp: (text: string) => text.replace(/mcp-secret-\d+/g, "[mcp]"),
      redactMcpForAgent: (text: string) => text,
    }),
  } as any);
}

const scenarios: any[] = [];

/** One scenario: `requests` run in order on one router (`{ method, params }`, the id is the index). */
async function run(name: string, state: any, requests: any[]) {
  fx = [];
  configureAdvancedFeatureGate(() => features(state) as any);
  configureBrowserGate(() => state.browser !== false);
  const router = makeRouter(state);
  const responses: any[] = [];
  const client: any = {
    provider: state.provider ?? "codex",
    running: state.running !== false,
    deferredMcpTools: () => state.deferredMcpTools === true,
    respond: (id: any, result: any) => responses.push({ id, result: plain(result) }),
    respondError: (id: any, error: any) => {
      if (state.respondErrorThrows) throw new Error("closed");
      responses.push({ id, error: plain(error) });
    },
  };
  for (const [index, next] of requests.entries()) {
    const controller = new AbortController();
    if (state.aborted) controller.abort();
    const request = { id: next.id ?? index + 1, method: next.method, params: next.params, signal: controller.signal };
    await Effect.runPromise(
      router
        .handle(client, request as any)
        .pipe(Effect.catchCause((cause) => Effect.sync(() => responses.push({ crash: String(cause) })))),
    );
  }
  scenarios.push({ name, state: plain(state), requests: plain(requests), responses, effects: fx });
}

const call = (tool: string, args: any, extra: any = {}) => ({
  method: "item/tool/call",
  params: {
    threadId: "thread-1",
    turnId: "turn-1",
    callId: "call-1",
    namespace: "codebot",
    tool,
    ...(args === undefined ? {} : { arguments: args }),
    ...extra,
  },
});
const ALICE = { id: "agent-alice", name: "Alice", threadId: "thread-1" };
const base = { agents: [ALICE], threads: { "thread-1": "agent-alice" } };

// ---------------------------------------------------------------- server requests
const APPROVAL = { threadId: "thread-1", turnId: "turn-1", itemId: "item-1", command: "ls" };
for (const method of [
  "item/commandExecution/requestApproval",
  "item/fileChange/requestApproval",
  "item/permissions/requestApproval",
  "applyPatchApproval",
  "execCommandApproval",
  "item/tool/requestUserInput",
  "mcpServer/elicitation/request",
  "currentTime/read",
  "account/chatgptAuthTokens/refresh",
]) {
  await run(`server request ${method}`, base, [{ method, params: APPROVAL }]);
  await run(`server request ${method} that fails`, { ...base, surfaceThrows: "boom" }, [{ method, params: APPROVAL }]);
}
await run("a failure while the client stopped", { ...base, surfaceThrows: "boom", running: false }, [
  { method: "item/tool/requestUserInput", params: APPROVAL },
]);
await run("an aborted request", { ...base, aborted: true }, [{ method: "currentTime/read", params: {} }]);
await run("string request ids", base, [{ id: "req-a", method: "item/tool/requestUserInput", params: APPROVAL }]);

// ---------------------------------------------------------------- item/tool/call shape and namespaces
for (const [name, params] of [
  ["no params", undefined],
  ["params not an object", "x"],
  ["no callId", { threadId: "thread-1", turnId: "turn-1", namespace: "codebot", tool: "ask_user", arguments: {} }],
  ["namespace a number", { threadId: "thread-1", turnId: "turn-1", callId: "c", namespace: 3, tool: "ask_user", arguments: {} }],
  ["no arguments key", { threadId: "thread-1", turnId: "turn-1", callId: "c", namespace: "codebot", tool: "ask_user" }],
  ["tool missing", { threadId: "thread-1", turnId: "turn-1", callId: "c", namespace: "codebot", arguments: {} }],
] as const) {
  await run(`tool call: ${name}`, base, [{ method: "item/tool/call", params }]);
}
await run("unsupported namespace", base, [call("x", {}, { namespace: "other" })]);
await run("null namespace", base, [call("x", {}, { namespace: null })]);
await run("ask_user", base, [call("ask_user", { questions: [] })]);
await run("ask_user with arguments null", base, [call("ask_user", null)]);

// ---------------------------------------------------------------- the Codex subagent parent
const parentState = {
  ...base,
  threads: { "thread-1": "agent-alice", "parent-thread": "agent-alice" },
  subagentParents: { "child-thread": { agentId: "agent-alice", threadId: "parent-thread", turnId: "parent-turn" } },
};
await run("a subagent's call runs in the parent's turn", parentState, [call("ask_user", {}, { threadId: "child-thread" })]);
await run("a subagent whose parent moved", { ...parentState, threads: { "parent-thread": "agent-bob" } }, [
  call("ask_user", {}, { threadId: "child-thread" }),
]);
await run("no parent", base, [call("ask_user", {}, { threadId: "stray-thread" })]);

// ---------------------------------------------------------------- the advanced-feature gate
await run("a tool of a feature that is off", { ...base, featuresOff: ["routines"] }, [call("list_routines", {})]);
await run("a channel tool with channels off", { ...base, featuresOff: ["channels"] }, [call("channel_history", {})]);
await run("a feature tool through tool_call", { ...base, featuresOff: ["marketplace"] }, [
  call("tool_call", { name: "codebot.suggest_marketplace_app", arguments: {} }),
]);

// ---------------------------------------------------------------- the sender check of #handleCodeBotTool
for (const tool of ["start_new_chat", "send_message", "web_search", "list_channels", "crm_find", "read_workflow"]) {
  await run(`unknown sender for ${tool}`, { agents: [ALICE], threads: {} }, [call(tool, {})]);
}

// ---------------------------------------------------------------- tool_search, tool_describe, tool_call
const SEARCHES = [
  {},
  { query: "browser" },
  { query: "send a message to another agent" },
  { query: "" },
  { queries: ["memory", "remember"] },
  { query: "zzzz nothing" },
  { query: "vault", limit: 2 },
  { limit: 0 },
  { query: 3 },
  null,
  "text",
  { query: "mcp server", extra: true },
];
const DESCRIBES = [
  { names: ["codebot.remember"] },
  { names: ["remember", "codebot_browser.open"] },
  { names: ["mcp__github__create_issue"] },
  { names: ["codebot.tool_search"] },
  { names: ["codebot.tool_call", "nothing_here"] },
  { names: [] },
  {},
  { names: "codebot.remember" },
];
const MCP = [
  { id: "srv-1", name: "zzz-tracker", enabled: true, transport: "stdio" },
  { id: "computer-use", name: "Computer Use", enabled: true, transport: "stdio" },
];
for (const provider of ["codex", "claude", "opencode", "antigravity"]) {
  for (const mcpServers of [null, [], MCP]) {
    const state = { ...base, provider, mcpServers };
    for (const args of SEARCHES) await run(`tool_search ${provider} ${JSON.stringify(args)}`, state, [call("tool_search", args)]);
    for (const args of DESCRIBES) await run(`tool_describe ${provider} ${JSON.stringify(args)}`, state, [call("tool_describe", args)]);
  }
}
await run("tool_search with deferred MCP tools", { ...base, deferredMcpTools: true }, [call("tool_search", { query: "x" })]);
await run("tool_search of an unknown agent", { agents: [], threads: { "thread-1": "agent-x" } }, [call("tool_search", {})]);
await run("tool_search of an unbound thread", { agents: [ALICE], threads: {} }, [call("tool_search", {})]);
await run("tool_search after the client stopped", { ...base, running: false }, [call("tool_search", { query: "x" })]);
await run("tool_search of a near agent id", {
  agents: [{ id: "agent-6f1c2d3e-4b5a-4c6d-8e7f-0a1b2c3d4e5f", name: "Near" }],
  threads: { "thread-1": "agent-6f1c2d3e-4b5a-4c6d-8e7f-0a1b2c3d4e5e" },
}, [call("tool_search", {})]);
const CALLS = [
  { name: "codebot.ask_user", arguments: { questions: [] } },
  { name: "ask_user", arguments: {} },
  { name: "codebot.ask_ui", arguments: { block: null } },
  { tool: "codebot.request_location", arguments: { reason: "for the weather" } },
  { name: "codebot.tool_search", arguments: {} },
  { name: "codebot.tool_describe", arguments: {} },
  { name: "codebot.nothing", arguments: {} },
  { name: "nothing", arguments: {} },
  { name: "mcp__github__create_issue", arguments: {} },
  { arguments: {} },
  { name: "codebot.ask_user", arguments: "x" },
  { name: "codebot.ask_user", arguments: {}, extra: 1 },
  { name: "codebot.ask_ui", arguments: { block: { type: "confirm", title: "t", actions: [null] } } },
  { name: "codebot.acknowledge_request", arguments: { steps: [null] } },
  {},
  null,
  "codebot.ask_user",
];
for (const provider of ["codex", "claude", "antigravity"]) {
  for (const mcpServers of [null, MCP]) {
    const state = { ...base, provider, mcpServers };
    for (const args of CALLS) await run(`tool_call ${provider} ${JSON.stringify(args)}`, state, [call("tool_call", args)]);
  }
}

// ---------------------------------------------------------------- the history tools (scope checks)
const historyState = {
  ...base,
  scopes: { "thread-1": ["agent-alice", "thread-1"] },
  tasks: { "task-thread-t1": "t1" },
  agentTasks: { "agent-alice": ["t1"] },
};
await run("history without a scope", base, [call("history_search", { query: "x" })]);
await run("history in a channel", { ...historyState, channels: { "thread-1": "ch-1" } }, [call("history_read", {})]);
await run("history browse of a task chat", { ...historyState, scopes: { "thread-1": ["agent-alice", "thread-9"] } }, [
  call("history_search", {}),
]);
await run("history of an unknown task", historyState, [call("history_read", { taskId: "t9" })]);
await run("history of a task from a task chat", { ...historyState, scopes: { "thread-1": ["agent-alice", "thread-9"] } }, [
  call("history_read", { taskId: "t1" }),
]);
await run("history of a null task", historyState, [call("history_read", { taskId: null })]);

// ---------------------------------------------------------------- ask_ui
const LABELS = ["Send", "Edit", "Keep draft", "", "x".repeat(120), "x".repeat(121), 3, null];
const IDS = ["send", "edit_preview", "botId", "_bad", "a:b.c-d", "x".repeat(64), "", 7, "keep", "send"];
function randomAction() {
  const action: any = {};
  if (chance(0.95)) action.id = pick(IDS);
  if (chance(0.95)) action.label = pick(LABELS);
  if (chance(0.3)) action.style = pick(["primary", "secondary", "ghost", "danger", "loud"]);
  if (chance(0.2)) action.confirm = pick([true, false, "yes"]);
  if (chance(0.05)) action.extra = 1;
  return action;
}
function randomField() {
  if (chance(0.5)) {
    const field: any = { label: pick(LABELS) };
    if (chance(0.9)) field.value = pick(["a", "", "x".repeat(2000), "x".repeat(2001), 4]);
    if (chance(0.1)) field.select = "s";
    return field;
  }
  const field: any = { label: pick(LABELS), select: pick(IDS) };
  if (chance(0.9)) field.options = pick([["a"], ["a", "b"], [], ["a", "a"], Array(51).fill("o"), [""], "a"]);
  return field;
}
function randomBlock() {
  const block: any = {};
  if (chance(0.95)) block.type = pick(["confirm", "confirm", "confirm", "choice", 1]);
  if (chance(0.95)) block.title = pick(["Send the letter?", "", "t".repeat(200), "t".repeat(201), null]);
  if (chance(0.2)) block.danger = pick([true, false, "no"]);
  if (chance(0.2)) block.confirmHold = pick([400, 3000, 399, 3001, 1000.5, "1000"]);
  if (chance(0.4)) block.fields = chance(0.1) ? "x" : Array.from({ length: pick([0, 1, 2, 9]) }, randomField);
  if (chance(0.3)) block.preview = pick(["Dear Bob", "", "p".repeat(8001)]);
  if (chance(0.95)) block.actions = chance(0.05) ? {} : Array.from({ length: pick([0, 1, 2, 3, 5]) }, randomAction);
  if (chance(0.05)) block.extra = true;
  return block;
}
for (let index = 0; index < 160; index++) {
  const args: any = {};
  if (chance(0.95)) args.block = chance(0.03) ? null : randomBlock();
  if (chance(0.3)) args.blockId = pick(IDS);
  if (chance(0.05)) args.other = 1;
  await run(`ask_ui ${index}`, base, [call("ask_ui", chance(0.02) ? pick([null, "x", undefined]) : args)]);
}

// ---------------------------------------------------------------- acknowledge_request
const ackOn = { ...base, agents: [{ ...ALICE, quickAcknowledgement: true }] };
function randomAck() {
  const args: any = {};
  if (chance(0.95)) args.message = pick(["On it.", "", "m".repeat(200), "m".repeat(201), 5]);
  if (chance(0.95))
    args.steps = Array.from({ length: pick([0, 1, 2, 4, 5]) }, () => {
      const step: any = {};
      if (chance(0.95)) step.label = pick(LABELS);
      if (chance(0.95)) step.step = pick(["Read the logs", "", "s".repeat(2001)]);
      if (chance(0.05)) step.extra = 1;
      return step;
    });
  if (chance(0.95)) args.startLabel = pick(["Start", "Go", "", "Cancel"]);
  if (chance(0.95)) args.cancelLabel = pick(["Cancel", "Stop", "Start"]);
  if (chance(0.4)) args.alternativeLabel = pick(["Only find the cause", "Start", "", "Cancel"]);
  if (chance(0.05)) args.extra = true;
  return args;
}
for (let index = 0; index < 60; index++) {
  const state = pick([
    ackOn,
    { ...ackOn, defaults: { quickAcknowledgement: false, planStartAfterMs: 5000 } },
    { ...base, defaults: { quickAcknowledgement: true, planStartAfterMs: 0 } },
  ]);
  await run(`acknowledge_request ${index}`, state, [call("acknowledge_request", randomAck())]);
}
await run("acknowledge_request off", base, [call("acknowledge_request", randomAck())]);
await run("acknowledge_request turned off for the agent", {
  ...base,
  agents: [{ ...ALICE, quickAcknowledgement: false }],
  defaults: { quickAcknowledgement: true, planStartAfterMs: null },
}, [call("acknowledge_request", {})]);
await run("acknowledge_request of an unknown agent", { ...ackOn, threads: {} }, [call("acknowledge_request", {})]);
await run("acknowledge_request in an external chat", { ...ackOn, public: { "thread-1": "pub-1" }, links: ["pub-1"] }, [
  call("acknowledge_request", { bad: 1 }),
]);

// ---------------------------------------------------------------- request_location
for (const args of [
  { reason: "For the weather where you are." },
  { reason: "" },
  { reason: "r".repeat(200) },
  { reason: "r".repeat(201) },
  { reason: "x", extra: 1 },
  {},
  null,
  "x",
]) {
  await run(`request_location ${JSON.stringify(args)}`, base, [call("request_location", args)]);
}
await run("request_location of an unknown agent", { ...base, threads: {} }, [call("request_location", { reason: "x" })]);
await run("request_location in an external chat", { ...base, links: ["thread-1"] }, [call("request_location", { reason: "x" })]);
await run("request_location in a channel", { ...base, channels: { "thread-1": "ch-1" } }, [
  call("request_location", { reason: "x" }),
]);

writeFileSync(join(out, "tools-router.json"), `${JSON.stringify({ uuid: UUID, scenarios }, null, 1)}\n`);
console.log(`${scenarios.length} scenarios`);
