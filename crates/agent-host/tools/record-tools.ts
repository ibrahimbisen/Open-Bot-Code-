// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/tools-router.json from the REAL TypeScript `CodeBotToolRouter.handle`: the server requests
// (approvals, prompts, elicitations, the current time, unknown methods), the shape and namespace checks of
// `item/tool/call`, the Codex subagent parent, the advanced-feature gate, the deferred catalog tools (`tool_search`,
// `tool_describe`, `tool_call`), the scope checks of the history tools, `ask_ui`, `acknowledge_request`,
// `request_location`, and the sender check of `#handleCodeBotTool`. Every service the router reaches is a fake built
// from the scenario's `state`; the fakes log their side effects. The Rust replay (tests/tools_router.rs) builds the same
// fakes from the same state and compares the responses and the effects.
// Run from the repo root:  ~/.bun/bin/bun crates/agent-host/tools/record-tools.ts
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { ADVANCED_FEATURE_IDS } from "../../../packages/contracts/src/ipc-advanced-features";
import { configureAdvancedFeatureGate } from "../../../src/backend/agent/advanced-feature-gate";
import { configureBrowserGate } from "../../../src/backend/agent/browser-gate";
import { CodeBotToolRouter } from "../../../src/backend/agent/codebot-tool-router";
import { SidebarLayoutStore } from "../../../src/backend/sidebar-layout-store";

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
  v === undefined
    ? null
    : JSON.parse(JSON.stringify(v).replace(UUID_PATTERN, (found) => (found === UUID ? found : UUID)));

let fx: any[] = [];
/** `RECORD_ONLY=engine-host` writes only tests/fixtures/tools-engine-host.json. */
const ONLY = process.env.RECORD_ONLY ?? null;
/** The sidebar layout store of the engine-host scenarios (a real `SidebarLayoutStore`); null elsewhere. */
let sidebarLayout: SidebarLayoutStore | null = null;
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

/** The answer of a tool family that the chain hands the call to (the family's own work is not part of this proof). */
const FAMILY = (tool: string) => ({ success: true, contentItems: [{ type: "inputText", text: `family:${tool}` }] });
const family = (tool: string) => {
  log("family", tool);
  return FAMILY(tool);
};
const ROUTINE_TOOLS = [
  "list_routines",
  "create_routine",
  "create_webhook_routine",
  "update_webhook_routine",
  "update_routine",
  "delete_routine",
  "test_routine",
];
const MEMORY_TOOLS = ["search_memories", "list_memories", "set_memory_inclusion", "remember", "forget_memory"];
const WAIT_TOOLS = ["await_event", "close_wait", "list_waits"];
const TASK_TOOLS = ["start_task", "message_task", "close_task"];

function makeRouter(state: any) {
  const agents: any[] = state.agents ?? [];
  const deliveries: any[] = state.deliveries ?? [];
  const members: Record<string, any> = state.members ?? {};
  const remotePeople: string[] = state.remotePeople ?? [];
  const channelRecords: Record<string, any> = state.channelRecords ?? {};
  let routinesChanged = false;
  const threads: Record<string, string> = state.threads ?? {};
  const publicIds: Record<string, string> = state.public ?? {};
  const surface =
    (name: string) =>
    (...args: any[]) => {
      if (state.surfaceThrows) throw new Error(state.surfaceThrows);
      log(name, ...args);
    };
  const attention = strict("attention", {
    surfaceApproval: (_client: any, request: any, kind: string) =>
      surface("surfaceApproval")(kind, requestLog(request)),
    surfaceLegacyApproval: (_client: any, request: any) => surface("surfaceLegacyApproval")(requestLog(request)),
    surfacePrompt: (_client: any, request: any) => surface("surfacePrompt")(requestLog(request)),
    surfaceMcpElicitation: (_client: any, request: any) => surface("surfaceMcpElicitation")(requestLog(request)),
    surfaceDynamicPrompt: (_client: any, request: any) => surface("surfaceDynamicPrompt")(requestLog(request)),
    surfaceUiBlock: (_client: any, request: any, block: any, auto: any) =>
      surface("surfaceUiBlock")(requestLog(request), block, auto ?? null),
    cancelRequest: (_client: any, id: any, stopped: boolean) => log("cancelRequest", id, stopped),
    waitsFor: (agentId: string) => state.waitsFor?.[agentId] ?? [],
  });
  const conversation = strict("conversation", {
    agentForThread: (threadId: string) => threads[threadId] ?? null,
    publicThreadId: (_agentId: string, threadId: string) => publicIds[threadId] ?? threadId,
    historyScope: (threadId: string) => {
      const scope = state.scopes?.[threadId];
      return scope ? { agentId: scope[0], threadId: scope[1] } : null;
    },
    isExecutionThread: (threadId: string) => (state.executionThreads ?? []).includes(threadId),
    workingSnapshot: (agentId: string) => state.working?.[agentId],
    ensureSnapshot: (agentId: string, threadId: string) => {
      log("ensureSnapshot", agentId, threadId);
      return { agentId, threadId, messages: [] };
    },
    emitConversation: (snapshot: any) => log("emitConversation", snapshot),
    workingChannelSnapshots: (agentId: string) => state.channelWorking?.[agentId] ?? [],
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
          forAgent: (agentId: string) =>
            mcpConfigs.filter((config: any) => (config.agents ?? [agentId]).includes(agentId)),
        });
  const tasks: Record<string, string> = state.tasks ?? {};
  return new CodeBotToolRouter({
    store,
    mailbox: strict("mailbox", {
      findDeliveriesByTurn: () => deliveries,
      senderMember: (messageId: string) => members[messageId],
      requesterIds: (messageId: string) => state.requesterIds?.[messageId] ?? [],
      openTeammateRequestIds: () => state.openTeammateRequests ?? [],
      turnServesExternalChat: () => state.servesExternalChat === true,
      answersMessagingRequest: () => state.answersMessaging === true,
      unresolvedDeliveries: () => state.unresolved ?? [],
      listQueue: (agentId: string) => ({ deliveries: state.queues?.[agentId] ?? [] }),
      setReaction: (agentId: string, deliveryId: string, actor: any, emoji: string) => {
        log("setReaction", agentId, deliveryId, actor, emoji);
        // A `MailboxOperationFailed`: the error is its `cause`.
        return state.reactionFails
          ? Effect.fail({ _tag: "MailboxOperationFailed", cause: new Error("reaction failed") })
          : Effect.void;
      },
    }),
    mailboxSync: strict("mailboxSync", {
      syncMailboxMessages: (snapshot: any) => {
        log("syncMailboxMessages", snapshot.threadId);
        snapshot.synced = true;
      },
    }),
    conversation,
    attention,
    codexSubagentParent: (child: string) => state.subagentParents?.[child],
    browser: strict("browser", {}),
    browserUploads: strict("browserUploads", {}),
    attachments: strict("attachments", {
      attachFiles: () => Effect.sync(() => family("attach_files_to_response")),
    }),
    channels: strict("channels", {
      store: strict("channels.store", {
        channelForThread: (threadId: string) => channelThreads[threadId] ?? null,
        exists: (channelId: string) => channelRecords[channelId] !== undefined,
        get: (channelId: string) => channelRecords[channelId],
        ids: () => Object.keys(channelRecords),
      }),
      hooks: {
        remotePerson: (personId: string) => remotePeople.includes(personId),
        personAgentLevel: (personId: string, agentId: string) => state.levels?.[personId]?.[agentId] ?? "none",
      },
      tool: (channelId: string, _agentId: string, _turnId: string, _callId: string, tool: string, args: any) =>
        Effect.sync(() => {
          log("channelTool", channelId, tool, args ?? null);
          return state.channelToolResult ?? { accepted: true };
        }),
      handoffTargets: (archived: boolean) => {
        log("handoffTargets", archived);
        return state.handoffTargets ?? [];
      },
      requestedByLocalPerson: () => Effect.succeed(state.localPerson === true),
      handoff: (input: any) =>
        Effect.sync(() => {
          log("handoff", input);
          return { id: input.channelId, name: "Channel", extra: 1 };
        }),
      routineRunPart: () =>
        state.runPart === "fail" ? Effect.fail(new Error("no run")) : Effect.succeed(state.runPart ?? null),
    }),
    messaging: strict("messaging", {
      store: strict("messaging.store", {
        linkForThread: (threadId: string) =>
          links.includes(threadId)
            ? { linkId: "link-1", threadId, ...(state.linkAgent ? { agentId: state.linkAgent } : {}) }
            : null,
      }),
      outboundTool: (_agentId: string, _context: any, tool: string) => Effect.sync(() => family(tool)),
      tool: (_link: any, _turnId: string, _callId: string, tool: string) => Effect.sync(() => family(tool)),
    }),
    routines: strict("routines", {
      handleTool: (params: any, _agentId: string, requestedByPerson: () => boolean) =>
        Effect.sync(() => {
          if (!ROUTINE_TOOLS.includes(params.tool)) return null;
          routinesChanged = true;
          log("routines.handleTool", params.tool, requestedByPerson());
          return state.routineResult ?? FAMILY(params.tool);
        }),
      listFor: () => (routinesChanged && state.routinesAfter ? state.routinesAfter : (state.routines ?? [])),
      resumeAfterRunPause: (pause: any) => {
        log("resumeAfterRunPause", pause);
        return state.resumeResult ?? "resumed";
      },
      notePausedByRun: (...args: any[]) => log("notePausedByRun", ...args),
    }),
    memories: strict("memories", {
      handleTool: (params: any) => (MEMORY_TOOLS.includes(params.tool) ? family(params.tool) : null),
    }),
    waits: strict("waits", {
      countByAgent: () => new Map(Object.entries(state.openWaits ?? {})),
      handleTool: (params: any, caller: any) => {
        if (!WAIT_TOOLS.includes(params.tool)) return null;
        log("waits", caller);
        return FAMILY(params.tool);
      },
    }),
    tasks: strict("tasks", {
      taskForThread: (threadId: string) => tasks[threadId] ?? null,
      has: (agentId: string, taskId: string) => (state.agentTasks?.[agentId] ?? []).includes(taskId),
      require: (_agentId: string, taskId: string) => ({ id: taskId, threadId: `task-thread-${taskId}` }),
      isRoutineThread: (taskId: string) => (state.routineTasks ?? []).includes(taskId),
      isSideThread: (_agentId: string, taskId: string) => (state.sideTasks ?? []).includes(taskId),
      isPersonThread: (_agentId: string, threadId: string) => (state.personThreads ?? []).includes(threadId),
      handleTool: (params: any, caller: any) =>
        Effect.sync(() => {
          if (!TASK_TOOLS.includes(params.tool)) return null;
          log("tasks", caller);
          return state.taskResult ?? FAMILY(params.tool);
        }),
    }),
    messagePins: strict("messagePins", {
      findByQuote: (_agentId: string, threadId: string, quote: string, options: any) => {
        log("findByQuote", threadId, quote, [...options.exclude], options.pinned);
        return state.quoteMatch ?? undefined;
      },
      setByAgent: (input: any) => {
        log("setByAgent", input);
        return Effect.succeed(state.pinResult ?? { snapshot: { pins: [] } });
      },
    }),
    drain: strict("drain", {}),
    tables: null,
    sidebarLayout,
    libraryFolders: null,
    mcpServers,
    hooks: strict("hooks", {
      listAgents: () => agents,
      emitError: (code: string, error: unknown) =>
        log("emitError", code, error instanceof Error ? error.message : String(error)),
      redactMcp: (text: string) => text.replace(/mcp-secret-\d+/g, "[mcp]"),
      redactMcpForAgent: (text: string) => text,
      searchWeb: (_agentId: string, query: string) => Effect.succeed(`answer:${query}`),
      requestNewChat: (agentId: string) => log("requestNewChat", agentId),
      requestNoUpdate: (...args: any[]) => {
        log("requestNoUpdate", ...args);
        return Effect.succeed(state.noUpdate ?? null);
      },
      reportRoutineFailure: (...args: any[]) => {
        log("reportRoutineFailure", ...args);
        return Effect.succeed(state.reportFailure === true);
      },
      turnUnfinished: () => false,
      runsTurn: (agentId: string) => (state.runsTurn ?? []).includes(agentId),
      turnActivity: (agentId: string, turnId: string | null) => {
        log("turnActivity", agentId, turnId);
        return state.activity?.[agentId] ?? { startedAt: null, lastEventAt: null };
      },
      startedTask: (turnId: string) => log("startedTask", turnId),
    }),
    ...(state.crmVisible === undefined ? {} : { crmAgentVisibleToMembers: () => state.crmVisible }),
  } as any);
}

const scenarios: any[] = [];

/** One scenario: `requests` run in order on one router (`{ method, params }`, the id is the index). */
async function run(name: string, state: any, requests: any[], into: any[] = scenarios) {
  if (ONLY === "engine-host" && into === scenarios) return;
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
  into.push({ name, state: plain(state), requests: plain(requests), responses, effects: fx });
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
  [
    "namespace a number",
    { threadId: "thread-1", turnId: "turn-1", callId: "c", namespace: 3, tool: "ask_user", arguments: {} },
  ],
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
await run("a subagent's call runs in the parent's turn", parentState, [
  call("ask_user", {}, { threadId: "child-thread" }),
]);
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
    for (const args of SEARCHES)
      await run(`tool_search ${provider} ${JSON.stringify(args)}`, state, [call("tool_search", args)]);
    for (const args of DESCRIBES)
      await run(`tool_describe ${provider} ${JSON.stringify(args)}`, state, [call("tool_describe", args)]);
  }
}
await run("tool_search with deferred MCP tools", { ...base, deferredMcpTools: true }, [
  call("tool_search", { query: "x" }),
]);
await run("tool_search of an unknown agent", { agents: [], threads: { "thread-1": "agent-x" } }, [
  call("tool_search", {}),
]);
await run("tool_search of an unbound thread", { agents: [ALICE], threads: {} }, [call("tool_search", {})]);
await run("tool_search after the client stopped", { ...base, running: false }, [call("tool_search", { query: "x" })]);
await run(
  "tool_search of a near agent id",
  {
    agents: [{ id: "agent-6f1c2d3e-4b5a-4c6d-8e7f-0a1b2c3d4e5f", name: "Near" }],
    threads: { "thread-1": "agent-6f1c2d3e-4b5a-4c6d-8e7f-0a1b2c3d4e5e" },
  },
  [call("tool_search", {})],
);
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
    for (const args of CALLS)
      await run(`tool_call ${provider} ${JSON.stringify(args)}`, state, [call("tool_call", args)]);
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
await run(
  "history of a task from a task chat",
  { ...historyState, scopes: { "thread-1": ["agent-alice", "thread-9"] } },
  [call("history_read", { taskId: "t1" })],
);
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
await run(
  "acknowledge_request turned off for the agent",
  {
    ...base,
    agents: [{ ...ALICE, quickAcknowledgement: false }],
    defaults: { quickAcknowledgement: true, planStartAfterMs: null },
  },
  [call("acknowledge_request", {})],
);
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
await run("request_location of an unknown agent", { ...base, threads: {} }, [
  call("request_location", { reason: "x" }),
]);
await run("request_location in an external chat", { ...base, links: ["thread-1"] }, [
  call("request_location", { reason: "x" }),
]);
await run("request_location in a channel", { ...base, channels: { "thread-1": "ch-1" } }, [
  call("request_location", { reason: "x" }),
]);

// ---------------------------------------------------------------- the chain of #handleCodeBotTool
// The gates before each tool family (who may call it, where it works) and the routine-run state of a turn. A family
// that the chain hands a call to logs `["family", tool]` and answers `family:<tool>`.
const userTurn = [{ delivery: { id: "d-1", messageId: "m-1", sender: { kind: "user" } } }];
const agentTurn = [{ delivery: { id: "d-3", messageId: "m-3", sender: { kind: "agent" } } }];
const remoteTurn = { deliveries: userTurn, members: { "m-1": { id: "person-2" } }, remotePeople: ["person-2"] };
const routineTurn = [
  {
    delivery: {
      id: "d-2",
      messageId: "m-2",
      sender: { kind: "routine", routineId: "r-1", scheduledFor: "2026-06-01T11:00:00.000Z" },
    },
  },
];
const inChannel = { channels: { "thread-1": "ch-1" } };
const NO_UPDATE = "routine_no_update";
const REPORT_FAILURE = "routine_report_failure";

await run("a local skill tool without the part", base, [call("create_skill", {})]);
await run("messaging_post goes out", base, [call("messaging_post", { text: "hi" })]);
await run("messaging_history outside an external chat", base, [call("messaging_history", {})]);
await run("messaging_history of a place", { ...base, links: ["thread-1"] }, [
  call("messaging_history", { place: "p" }),
]);
await run("messaging_history in an external chat turn", { ...base, servesExternalChat: true }, [
  call("messaging_history", { place: null }),
]);
await run("messaging_history in a link", { ...base, links: ["thread-1"], linkAgent: "agent-alice" }, [
  call("messaging_history", {}),
]);
await run("a messaging tool without a link", base, [call("messaging_remember", { text: "x" })]);
await run("a messaging tool in the link of another agent", { ...base, links: ["thread-1"], linkAgent: "agent-bob" }, [
  call("messaging_remember", {}),
]);
await run("a messaging tool in its link", { ...base, links: ["thread-1"], linkAgent: "agent-alice" }, [
  call("messaging_remember", {}),
]);
await run("channel tools in a channel", { ...base, ...inChannel }, [
  call("channel_assign", { a: 1 }),
  call("channel_status", undefined),
]);
await run("send_message in a channel", { ...base, ...inChannel }, [call("send_message", { text: "x" })]);
await run("a channel tool outside a channel", base, [call("channel_assign", {})]);

const longText = `${"wörd ".repeat(59)}😀😀 end   tail`;
for (const args of [undefined, null, {}, { archived: true }, { archived: "yes" }, { archived: false, extra: 1 }, 3]) {
  await run(
    `list_channels ${JSON.stringify(args)}`,
    {
      ...base,
      handoffTargets: [
        { id: "ch-1", name: "One", instructions: longText },
        { id: "ch-2", name: "Two", instructions: "short" },
        { id: "ch-3", name: "Three", instructions: "x".repeat(300) },
        { id: "ch-4", name: "Four", instructions: `${"x".repeat(298)}  y` },
      ],
    },
    [call("list_channels", args)],
  );
}

await run("create_channel in a channel without the local person", { ...base, ...inChannel }, [
  call("create_channel", {}),
]);
await run("update_channel without a person's request", base, [call("update_channel", {})]);
await run("update_channel from a remote member", { ...base, ...remoteTurn }, [call("update_channel", {})]);
await run("update_channel from an agent", { ...base, deliveries: agentTurn }, [call("update_channel", {})]);

await run("send_to_channel in a channel", { ...base, ...inChannel }, [call("send_to_channel", {})]);
await run("send_to_channel in an external chat", { ...base, links: ["thread-1"] }, [call("send_to_channel", {})]);
await run("send_to_channel for a messaging request", { ...base, answersMessaging: true }, [
  call("send_to_channel", {}),
]);
for (const args of [
  undefined,
  null,
  {},
  { channelId: "ch-1", text: "  " },
  { channelId: "ch-1", text: " Do it ", extra: 1 },
  { channelId: "", text: "x", paths: [] },
  { channelId: "ch-1", text: "Do it", recipientAgentIds: ["agent-bob"], paths: ["/tmp/a"] },
  { channelId: "ch-1", text: " Do it " },
  { channelId: "ch-1", text: "x", recipientAgentIds: [""], paths: "a" },
]) {
  await run(`send_to_channel ${JSON.stringify(args)}`, base, [call("send_to_channel", args)]);
}
await run("send_to_channel from a task", { ...base, tasks: { "thread-1": "task-1" } }, [
  call("send_to_channel", { channelId: "ch-1", text: "x" }),
]);

for (const args of [
  undefined,
  null,
  { query: " what " },
  { query: "" },
  { query: "q", extra: 1 },
  { query: 5 },
  { query: "x".repeat(1001) },
]) {
  await run(`web_search ${JSON.stringify(args)}`, base, [call("web_search", args)]);
}

for (const args of [
  undefined,
  { paths: "a" },
  { paths: [] },
  { paths: Array(11).fill("a") },
  { paths: [" "] },
  { paths: [3] },
  { paths: ["a"], folder: 3 },
  { paths: ["a"], folder: null },
  { paths: ["x".repeat(4097)] },
  { paths: ["a", "b"], folder: "F" },
  [["a"]],
]) {
  await run(`attach_files_to_response ${JSON.stringify(args)}`, base, [call("attach_files_to_response", args)]);
}

await run("start_new_chat not allowed", base, [call("start_new_chat", {})]);
await run("start_new_chat allowed by the defaults", { ...base, defaults: { allowNewChat: true } }, [
  call("start_new_chat", {}),
]);
await run(
  "start_new_chat from a task",
  { ...base, agents: [{ ...ALICE, allowNewChat: true }], public: { "thread-1": "task-thread" } },
  [call("start_new_chat", {})],
);
await run(
  "start_new_chat refused by the agent",
  { ...base, agents: [{ ...ALICE, allowNewChat: false }], defaults: { allowNewChat: true } },
  [call("start_new_chat", {})],
);
await run("start_new_chat of an agent not in the store", { ...base, agents: [], defaults: { allowNewChat: true } }, [
  call("start_new_chat", {}),
]);

for (const noUpdate of [null, "unanswered", "quiet", "shown"]) {
  await run(`routine_no_update ${noUpdate}`, { ...base, noUpdate }, [call(NO_UPDATE, {})]);
}
await run("routine_no_update quiet on antigravity", { ...base, provider: "antigravity", noUpdate: "quiet" }, [
  call(NO_UPDATE, {}),
]);
await run(
  "routine_no_update quiet on antigravity in a channel run",
  { ...base, ...inChannel, provider: "antigravity", noUpdate: "quiet", runPart: { part: "owner", quiet: true } },
  [call(NO_UPDATE, {})],
);
await run("routine_no_update by a channel member", { ...base, ...inChannel, runPart: { part: "member" } }, [
  call(NO_UPDATE, {}),
]);
await run("routine_no_update by the channel owner", { ...base, ...inChannel, runPart: { part: "owner" } }, [
  call(NO_UPDATE, {}),
]);
await run("routine_no_update without a channel run", { ...base, ...inChannel, runPart: "fail", noUpdate: "shown" }, [
  call(NO_UPDATE, {}),
]);
const pausing = {
  ...base,
  deliveries: routineTurn,
  routines: [{ id: "r-1", active: true, updatedAt: "2026-06-01T11:00:00.000Z" }],
};
await run("a quiet routine run, then its pause", { ...pausing, noUpdate: "quiet" }, [
  call(NO_UPDATE, {}),
  call("update_routine", { routineId: "r-1", active: false }),
  call(NO_UPDATE, {}),
]);
await run("a run pauses its own routine, then has nothing to report", pausing, [
  call("update_routine", { routineId: "r-1", active: false }),
  call(NO_UPDATE, {}),
]);
await run(
  "a run pauses its own routine, and it stays paused",
  {
    ...pausing,
    routinesAfter: [{ id: "r-1", active: false, updatedAt: "2026-06-01T12:00:00.000Z" }],
    resumeResult: "kept",
  },
  [call("update_routine", { routineId: "r-1", active: false }), call(NO_UPDATE, {}), call(NO_UPDATE, {})],
);
await run(
  "a run that pauses with a failed answer",
  { ...pausing, routineResult: { success: false, contentItems: [] } },
  [call("update_routine", { routineId: "r-1", active: false }), call(NO_UPDATE, {})],
);
await run("a run pauses another agent's routine", pausing, [
  call("update_routine", { agentId: "agent-bob", routineId: "r-1", active: false }),
  call("update_routine", { agentId: "agent-alice", routineId: "r-1", active: false }),
  call("update_routine", { routineId: "r-2", active: false }),
  call("update_routine", { routineId: "r-1", active: true }),
]);
await run("a failed run after its pause", { ...pausing, reportFailure: true, resumeResult: "failed" }, [
  call("update_routine", { routineId: "r-1", active: false }),
  call(REPORT_FAILURE, { reason: " broke " }),
  call("update_routine", { routineId: "r-1", active: false }),
]);
await run("a failed run with a resumed routine", { ...pausing, reportFailure: true }, [
  call("update_routine", { routineId: "r-1", active: false }),
  call(REPORT_FAILURE, { reason: "x" }),
  call(NO_UPDATE, {}),
]);
for (const args of [
  undefined,
  {},
  { reason: "  " },
  { reason: "x".repeat(501) },
  { reason: "ok", extra: 1 },
  { reason: 1 },
]) {
  await run(`routine_report_failure ${JSON.stringify(args)}`, base, [call(REPORT_FAILURE, args)]);
}
await run("routine_report_failure by a channel member", { ...base, ...inChannel, runPart: { part: "member" } }, [
  call(REPORT_FAILURE, { reason: "x" }),
]);
await run(
  "routine_report_failure by the channel owner",
  { ...base, ...inChannel, runPart: { part: "owner" }, reportFailure: true },
  [call(REPORT_FAILURE, { reason: "x" })],
);

for (const [name, extra] of [
  ["a person", { deliveries: userTurn }],
  ["a person in their thread", { deliveries: userTurn, executionThreads: ["thread-1"], personThreads: ["thread-1"] }],
  ["a person in a task thread", { deliveries: userTurn, executionThreads: ["thread-1"] }],
  [
    "a person in a linked thread",
    { deliveries: userTurn, executionThreads: ["thread-1"], personThreads: ["thread-1"], links: ["thread-1"] },
  ],
  [
    "a person in a channel thread",
    { deliveries: userTurn, executionThreads: ["thread-1"], personThreads: ["thread-1"], ...inChannel },
  ],
  ["a remote member", remoteTurn],
  ["a local member", { deliveries: userTurn, members: { "m-1": { id: "person-1" } } }],
  ["an agent", { deliveries: agentTurn }],
  ["a person and an agent", { deliveries: [...userTurn, ...agentTurn] }],
  ["nobody", {}],
] as const) {
  await run(`list_routines asked by ${name}`, { ...base, ...extra }, [call("list_routines", {})]);
}

await run("a CRM tool from a remote member", { ...base, ...remoteTurn }, [call("crm_find", {})]);
await run("a CRM tool of an agent that members see", base, [call("crm_find", {})]);
await run("a CRM tool in an external chat", { ...base, crmVisible: false, links: ["thread-1"] }, [
  call("crm_find", {}),
]);
await run("a CRM tool in a channel", { ...base, crmVisible: false, ...inChannel }, [call("crm_customer", {})]);
await run("edit_workflow without a person's request", base, [call("edit_workflow", {})]);
await run("run_workflow from a remote member", { ...base, ...remoteTurn }, [call("run_workflow", {})]);
await run("read_workflow from a remote member", { ...base, ...remoteTurn }, [call("read_workflow", {})]);

const isolated = { ...base, ...inChannel, channelRecords: { "ch-1": { id: "ch-1", isolated: true } } };
await run("remember in an isolated channel", isolated, [call("remember", { text: "fact" }), call("remember", "x")]);
await run("remember a change in an isolated channel", isolated, [
  call("remember", { text: "fact", memoryId: "mem-1" }),
]);
await run(
  "remember refused in an isolated channel",
  { ...isolated, channelToolResult: { accepted: false, reason: "no" } },
  [call("remember", {})],
);
await run(
  "remember in a shared channel",
  { ...isolated, channelRecords: { "ch-1": { id: "ch-1", isolated: false } } },
  [call("remember", { text: "x" })],
);
await run("remember with CodeBot memory off", { ...base, agents: [{ ...ALICE, memory: false }] }, [
  call("remember", { text: "x" }),
  call("search_memories", {}),
  call("list_routines", {}),
]);
await run("the memory tools", base, [call("search_memories", { query: "x" }), call("forget_memory", {})]);

for (const [name, extra] of [
  ["the main chat", {}],
  ["an execution thread", { executionThreads: ["thread-1"] }],
  ["a side thread", { executionThreads: ["thread-1"], tasks: { "thread-1": "task-1" }, sideTasks: ["task-1"] }],
  ["a routine thread", { executionThreads: ["thread-1"], tasks: { "thread-1": "task-1" }, routineTasks: ["task-1"] }],
  ["a task of the main chat", { tasks: { "thread-1": "task-1" }, sideTasks: ["task-1"] }],
  ["a member's request", remoteTurn],
  ["an agent's request", { deliveries: [...agentTurn, ...userTurn], requesterIds: { "m-3": ["p-1", "p-2", "p-1"] } }],
] as const) {
  await run(`waits and tasks in ${name}`, { ...base, ...extra }, [
    call("await_event", {}),
    call("list_waits", {}),
    call("start_task", {}),
  ]);
}
await run("a task tool that fails", { ...base, taskResult: { success: false, contentItems: [] } }, [
  call("close_task", {}),
]);

const team = {
  ...base,
  agents: [
    { ...ALICE, title: "Lead", description: "d".repeat(400) },
    { id: "agent-bob", name: "Bob", threadId: "thread-2", description: "Bob does things", title: null },
    { id: "agent-cy", name: "Cy", threadId: "thread-3", description: "" },
  ],
  unresolved: [{ delivery: { recipientAgentId: "agent-cy" } }],
  queues: {
    "agent-bob": [
      { status: "queued", createdAt: "2026-06-01T10:00:00.000Z" },
      { status: "running", createdAt: "bad" },
    ],
    "agent-cy": [{ status: "queued", createdAt: "2026-06-01T09:00:00.000Z" }],
  },
  openWaits: { "agent-bob": 2 },
  runsTurn: ["agent-alice"],
  working: { "agent-alice": { activeTurnId: "turn-9" }, "agent-bob": { activeTurnId: null } },
  channelWorking: {
    "agent-bob": [{ activeTurnId: "" }, { activeTurnId: "turn-c" }],
    "agent-cy": [{ activeTurnId: null }],
  },
  activity: {
    "agent-alice": { startedAt: 1780315000000.7, lastEventAt: 1780315100000 },
    "agent-bob": { startedAt: null, lastEventAt: 1780315200000 },
  },
  waitsFor: { "agent-alice": ["approval"], "agent-cy": ["answer", "takeover"] },
};
await run("list_agents", team, [call("list_agents", {})]);
await run(
  "list_agents for a member",
  { ...team, ...remoteTurn, levels: { "person-2": { "agent-bob": "chat", "agent-cy": "view" } } },
  [call("list_agents", {})],
);
await run(
  "list_agents for a teammate's requesters",
  {
    ...team,
    deliveries: agentTurn,
    requesterIds: { "m-3": ["p-1", "p-2"] },
    levels: {
      "p-1": { "agent-bob": "manage", "agent-cy": "manage" },
      "p-2": { "agent-bob": "chat", "agent-cy": "bogus" },
    },
  },
  [call("list_agents", {})],
);
await run("list_agents with nobody else", base, [call("list_agents", undefined)]);

const reactTurn = {
  ...base,
  deliveries: [...userTurn, ...agentTurn, { delivery: { id: "d-4", messageId: "m-4", sender: { kind: "user" } } }],
};
for (const args of [
  undefined,
  null,
  {},
  { emoji: "👍" },
  { emoji: "👍👍" },
  { emoji: "a" },
  { emoji: "👨‍👩‍👧" },
  { emoji: 1 },
  "👍",
]) {
  await run(`react_to_user_message ${JSON.stringify(args)}`, reactTurn, [call("react_to_user_message", args)]);
}
await run("react_to_user_message in a thread", { ...reactTurn, executionThreads: ["thread-1"] }, [
  call("react_to_user_message", { emoji: "👍" }),
]);
await run(
  "react_to_user_message in a thread of the public id",
  { ...reactTurn, public: { "thread-1": "pub-1" }, executionThreads: ["pub-1"] },
  [call("react_to_user_message", { emoji: "👍" })],
);
await run("react_to_user_message without a user message", { ...base, deliveries: agentTurn }, [
  call("react_to_user_message", { emoji: "👍" }),
]);
await run("react_to_user_message that fails", { ...reactTurn, reactionFails: true }, [
  call("react_to_user_message", { emoji: "👍" }),
]);
const pins = {
  snapshot: {
    pins: [
      { taskId: null, text: "x".repeat(200), pinnedBy: { kind: "agent", agentId: "agent-alice" } },
      { taskId: "task-1", text: "other", pinnedBy: { kind: "person" } },
      { text: "no task", pinnedBy: { kind: "agent", agentId: "agent-bob" } },
      { taskId: null, text: "é😀".repeat(10), pinnedBy: { kind: "agent", agentId: "agent-bob" } },
      { taskId: "task-1", text: "", pinnedBy: { kind: "agent", agentId: "agent-alice" } },
    ],
  },
};
await run("pin_message of the last user message", { ...reactTurn, pinResult: pins }, [call("pin_message", {})]);
await run("pin_message in a task", { ...reactTurn, pinResult: pins, tasks: { "thread-1": "task-1" } }, [
  call("pin_message", { pinned: false }),
]);
await run("pin_message by quote", { ...reactTurn, quoteMatch: { id: "msg-9" }, public: { "thread-1": "pub-1" } }, [
  call("pin_message", { quote: "  hello " }),
  call("pin_message", { quote: "x", pinned: false }),
]);
await run("pin_message by a quote that matches nothing", reactTurn, [
  call("pin_message", { quote: "x" }),
  call("pin_message", { quote: "x", pinned: false }),
]);
await run("pin_message without a user message", base, [call("pin_message", {}), call("pin_message", { quote: "   " })]);
for (const refused of ["not-found", "limit", "pinned-by-person", "not-pinnable-chat", "other"]) {
  await run(`pin_message refused ${refused}`, { ...reactTurn, pinResult: { refused } }, [call("pin_message", {})]);
}
await run("pin_message with odd arguments", reactTurn, [
  call("pin_message", "x"),
  call("pin_message", { quote: 3, pinned: "no" }),
  call("pin_message", null),
]);

if (ONLY !== "engine-host") {
  writeFileSync(join(out, "tools-router.json"), `${JSON.stringify({ uuid: UUID, scenarios }, null, 1)}\n`);
  console.log(`${scenarios.length} scenarios`);
}

// ---------------------------------------------------------------- tools-engine-host.json
// The sidebar tools on a real `SidebarLayoutStore`, answered by the TypeScript router (the Rust runtime off). The Rust
// test (tests/tools_engine_host.rs) sends the same calls to a real Rust host, whose router asks the Rust tools engine
// (`runtime:tools.call`), and compares the answers. A request's `"$section"` is the id of the section that the
// scenario's first `create_section` made; every UUID is recorded as `uuid`.
const engineHost: any[] = [];
async function engineScenario(name: string, requests: any[]) {
  sidebarLayout = new SidebarLayoutStore(join(mkdtempSync(join(tmpdir(), "codebot-sidebar-")), "sidebar-layout.json"));
  await Effect.runPromise(sidebarLayout.initialize());
  let section: string | null = null;
  const resolved = requests.map((request) => request);
  const responses: any[] = [];
  const router = makeRouter(base);
  configureAdvancedFeatureGate(() => features(base) as any);
  configureBrowserGate(() => true);
  const client: any = {
    provider: "codex",
    running: true,
    deferredMcpTools: () => false,
    respond: (id: any, result: any) => responses.push({ id, result: plain(result) }),
    respondError: (id: any, error: any) => responses.push({ id, error: plain(error) }),
  };
  fx = [];
  for (const [index, next] of resolved.entries()) {
    const params = JSON.parse(JSON.stringify(next.params).replaceAll('"$section"', JSON.stringify(section)));
    const request = { id: index + 1, method: next.method, params, signal: new AbortController().signal };
    await Effect.runPromise(router.handle(client, request as any));
    const created = sidebarLayout.getSnapshot().sections[0]?.id ?? null;
    section ??= created;
  }
  engineHost.push({ name, requests: plain(requests), responses, layout: plain(sidebarLayout.getSnapshot()) });
  sidebarLayout = null;
}
await engineScenario("sidebar sections", [
  call("list_sections", {}),
  call("create_section", { name: "  Work  " }),
  call("rename_section", { sectionId: "$section", name: "Home" }),
  call("rename_section", { sectionId: "nope", name: "Home" }),
  call("assign_agent_section", { agentId: "nobody", sectionId: null }),
  call("assign_agent_section", { agentId: "nobody", sectionId: "$section" }),
  call("list_sections"),
  call("delete_section", { sectionId: "$section" }),
  call("list_sections", {}),
]);
await engineScenario("sidebar tools with bad arguments", [
  call("create_section", { name: "" }),
  call("create_section", { name: "x".repeat(200) }),
  call("create_section", { name: "Work", extra: true }),
  call("create_section", "Work"),
  call("rename_section", { name: "Home" }),
  call("assign_agent_section", { agentId: "", sectionId: null }),
  call("delete_section", {}),
]);
writeFileSync(
  join(out, "tools-engine-host.json"),
  `${JSON.stringify({ uuid: UUID, scenarios: engineHost }, null, 1)}\n`,
);
console.log(`${engineHost.length} engine-host scenarios`);
