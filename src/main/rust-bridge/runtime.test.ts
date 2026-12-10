// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test doubles stand in for the sidecar client.
import { describe, expect, it } from "vitest";
import { createRustRuntime, RustRuntime, rustRuntimeEnabled, rustRuntimeParts, TOOL_CALL_TIMEOUT_MS } from "./runtime";

function fake(reply: unknown = null) {
  const calls: { method: string; params: unknown }[] = [];
  const rpc = {
    async request(method: string, params?: unknown) {
      calls.push({ method, params });
      return reply;
    },
  };
  return { calls, rpc: rpc as never };
}

describe("rustRuntimeEnabled", () => {
  it("is off by default", () => {
    expect(rustRuntimeEnabled({})).toBe(false);
    expect(rustRuntimeEnabled({ CODEBOT_RUST_RUNTIME: "0" })).toBe(false);
  });
  it("reads the flag", () => {
    expect(rustRuntimeEnabled({ CODEBOT_RUST_RUNTIME: " On " })).toBe(true);
  });
});

describe("createRustRuntime", () => {
  it("needs the flag and a ready sidecar", () => {
    const { rpc } = fake();
    const client = Object.assign(rpc as object, { status: "ready" }) as never;
    expect(createRustRuntime(client, {})).toBeNull();
    expect(createRustRuntime(null, { CODEBOT_RUST_RUNTIME: "1" })).toBeNull();
    expect(
      createRustRuntime(Object.assign({}, client, { status: "starting" }) as never, { CODEBOT_RUST_RUNTIME: "1" }),
    ).toBeNull();
    expect(createRustRuntime(client, { CODEBOT_RUST_RUNTIME: "1" })).toBeInstanceOf(RustRuntime);
  });
});

describe("RustRuntime requests", () => {
  it("names the runtime:* methods", async () => {
    const { calls, rpc } = fake();
    const runtime = new RustRuntime(rpc);
    await runtime.plan.init(5);
    await runtime.plan.claim("a", null, "d", false);
    await runtime.budget.finish("a", "t", true);
    await runtime.usage.inputPrice("codex", "m");
    await runtime.text.steerNote("user");
    expect(calls.map((c) => c.method)).toEqual([
      "runtime:planContinuation.init",
      "runtime:planContinuation.claim",
      "runtime:contextBudget.finish",
      "runtime:usage.inputPrice",
      "runtime:text.steerNote",
    ]);
  });
  it("tells cancel(agent) from cancel(agent, null)", async () => {
    const { calls, rpc } = fake();
    const runtime = new RustRuntime(rpc);
    await runtime.plan.cancel("a");
    await runtime.plan.cancel("a", null);
    await runtime.plan.cancel("a", "t1");
    expect(calls.map((c) => c.params)).toEqual([
      { agentId: "a" },
      { agentId: "a", taskId: null },
      { agentId: "a", taskId: "t1" },
    ]);
  });
  it("tells an undelivered block from a delivered null", async () => {
    const { calls, rpc } = fake();
    const runtime = new RustRuntime(rpc);
    await runtime.text.sectionTeammatesUpdate(null);
    await runtime.text.sectionTeammatesUpdate(null, null);
    await runtime.text.savedLoginsUpdate(undefined, true);
    expect(calls.map((c) => c.params)).toEqual([
      { current: null },
      { current: null, delivered: null },
      { current: true },
    ]);
  });
  it("unwraps usage actions", async () => {
    const { rpc } = fake({ actions: [{ op: "reroute" }] });
    const runtime = new RustRuntime(rpc);
    const actions = await runtime.usage.collect({
      agent: { id: "a", model: "m" },
      session: { id: "s", provider: "codex", createdAt: "x" },
      method: "turn/started",
      params: {},
      turnModel: null,
      collectionStartedAt: "x",
      accountCoversModel: false,
      keyOnlyProvider: false,
    });
    expect(actions).toEqual([{ op: "reroute" }]);
  });
  it("sends the delivery, developer and catalog calls", async () => {
    const { rpc, calls } = fake("x");
    const runtime = new RustRuntime(rpc);
    await runtime.text.toolCatalogNames("codex", true, ["a"]);
    await runtime.text.liveVoicePrompt({ request: "r", heard: [] });
    expect(calls).toEqual([
      { method: "runtime:text.toolCatalogNames", params: { provider: "codex", browserAllowed: true, hidden: ["a"] } },
      { method: "runtime:text.liveVoicePrompt", params: { request: "r", heard: [] } },
    ]);
  });
  it("sends the queue and wait calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.queues.steerNoteFor("codex", "user", "hi");
    await runtime.waits.closeResult("w1", true);
    expect(calls).toEqual([
      { method: "runtime:queues.steerNoteFor", params: { provider: "codex", senderKind: "user", text: "hi" } },
      { method: "runtime:waits.closeResult", params: { waitId: "w1", closed: true } },
    ]);
  });
  it("sends the task helper calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.tasks.branchTitle("Plan", ["Plan #2"]);
    await runtime.tasks.publicHold("machine");
    expect(calls).toEqual([
      { method: "runtime:tasks.branchTitle", params: { sourceTitle: "Plan", titles: ["Plan #2"] } },
      { method: "runtime:tasks.publicHold", params: { reason: "machine" } },
    ]);
  });
  it("sends the quiet-run calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.quietRuns.settleRoutineTurn({ messages: [] }, "u1", true, "codex");
    expect(calls).toEqual([
      {
        method: "runtime:quietRuns.settleQuietRoutineTurn",
        params: { snapshot: { messages: [] }, turnId: "u1", noUpdateCalled: true, provider: "codex" },
      },
    ]);
  });
  it("sends the scheduler helper calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.scheduler.waitWakeKey("d1", null);
    expect(calls).toEqual([{ method: "runtime:scheduler.waitWakeKey", params: { runDeliveryId: "d1", taskId: null } }]);
  });
  it("sends the tool catalog calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.toolCatalog.discoverTools({ features: {}, browser: true }, "claude", { tool: "tool_search" });
    expect(calls).toEqual([
      {
        method: "runtime:toolCatalog.discoverTools",
        params: { gate: { features: {}, browser: true }, provider: "claude", params: { tool: "tool_search" } },
      },
    ]);
  });
  it("sends the scheduler status calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.scheduler.routineStatusForDelivery("completed", null);
    expect(calls).toEqual([
      { method: "runtime:scheduler.routineStatusForDelivery", params: { status: "completed", error: null } },
    ]);
  });
  it("sends the conversation order call", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.conversationOrder.sort([{ id: "a" }]);
    expect(calls).toEqual([{ method: "runtime:conversationOrder.sort", params: { messages: [{ id: "a" }] } }]);
  });
  it("sends the step detail calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.stepDetails.lineDiff("a", "b");
    expect(calls).toEqual([{ method: "runtime:stepDetails.lineDiff", params: { before: "a", after: "b" } }]);
  });
  it("sends the provider error calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.providerErrors.refusedSessionFailure("codex", "boom");
    expect(calls).toEqual([
      {
        method: "runtime:providerErrors.refusedSessionFailure",
        params: { provider: "codex", message: "boom", contextWindow: null },
      },
    ]);
  });
  it("sends the thread item calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.threadItems.traceStepFacts({ type: "webSearch" });
    expect(calls).toEqual([
      { method: "runtime:threadItems.traceStepFacts", params: { item: { type: "webSearch" }, filePaths: [] } },
    ]);
  });
  it("sends the memory review calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.memory.chatTranscript("Ada", [], 100);
    await runtime.memory.acceptedSuggestion(undefined, [], true);
    expect(calls).toEqual([
      { method: "runtime:memory.chatTranscript", params: { agentName: "Ada", messages: [], budget: 100 } },
      { method: "runtime:memory.acceptedSuggestion", params: { suggestion: null, skills: [], canCreate: true } },
    ]);
  });
  it("sends the schema calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.schemas.nullStructuredItemPaths({ a: [null] }, { type: "object" });
    expect(calls).toEqual([
      {
        method: "runtime:schemas.nullStructuredItemPaths",
        params: { args: { a: [null] }, schema: { type: "object" } },
      },
    ]);
  });
  it("sends the redaction and step label calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.redaction.registerSecretValues(["abcdefghij"]);
    await runtime.redaction.redactText("password=x");
    await runtime.stepLabels.stepLabel({ type: "x" }, "/home/u");
    expect(calls.map(({ method }) => method)).toEqual([
      "runtime:redaction.registerSecretValues",
      "runtime:redaction.redactText",
      "runtime:stepLabels.stepLabel",
    ]);
  });
  it("sends the display reference and attention calls", async () => {
    const { rpc, calls } = fake(null);
    const runtime = new RustRuntime(rpc);
    await runtime.displayReferences.displayMessageReferences({ text: "hi @[a](agent:x)", agentNames: { x: "Ada" } });
    await runtime.displayReferences.chatTagReferences("@[a](agent:x)");
    await runtime.attention.planApprovalQuestion("1. do it");
    await runtime.attention.commandText({ command: ["ls", "-la"] });
    await runtime.attention.call("promptResolution", { questions: [], answers: {} });
    expect(calls).toEqual([
      {
        method: "runtime:displayReferences.displayMessageReferences",
        params: { text: "hi @[a](agent:x)", agentNames: { x: "Ada" } },
      },
      { method: "runtime:displayReferences.chatTagReferences", params: { text: "@[a](agent:x)" } },
      { method: "runtime:attention.planApprovalQuestion", params: { planText: "1. do it" } },
      { method: "runtime:attention.commandText", params: { params: { command: ["ls", "-la"] } } },
      { method: "runtime:attention.promptResolution", params: { questions: [], answers: {} } },
    ]);
  });
});

describe("CODEBOT_RUST_RUNTIME parts", () => {
  it("keeps turns opt-in", async () => {
    const { rustRuntimeTurns } = await import("./runtime");
    expect(rustRuntimeTurns({ CODEBOT_RUST_RUNTIME: "1" })).toBe(false);
    expect(rustRuntimeTurns({})).toBe(false);
    expect(rustRuntimeTurns({ CODEBOT_RUST_RUNTIME: "1, Turns" })).toBe(true);
    expect(rustRuntimeEnabled({ CODEBOT_RUST_RUNTIME: "turns" })).toBe(true);
    expect(rustRuntimeEnabled({ CODEBOT_RUST_RUNTIME: "0,plan" })).toBe(false);
  });
  it("lets the runtime own turns only with the part and an event stream", () => {
    const { rpc } = fake();
    const client = Object.assign(rpc as object, { status: "ready", onEvent: () => () => undefined }) as never;
    expect(createRustRuntime(client, { CODEBOT_RUST_RUNTIME: "1" })?.ownsTurns).toBe(false);
    expect(createRustRuntime(client, { CODEBOT_RUST_RUNTIME: "1,turns" })?.ownsTurns).toBe(true);
    const silent = Object.assign(fake().rpc as object, { status: "ready" }) as never;
    expect(createRustRuntime(silent, { CODEBOT_RUST_RUNTIME: "1,turns" })?.ownsTurns).toBe(false);
  });
  it("opens the sidecar's app database only with the data part, and again after a restart", async () => {
    const app = { userData: "/profile", appVersion: "9.9.9" };
    const off = fake({ enabled: true, path: "/profile/codebot.db" });
    const offClient = Object.assign(off.rpc as object, { status: "ready", onEvent: () => () => undefined }) as never;
    expect(createRustRuntime(offClient, { CODEBOT_RUST_RUNTIME: "1,turns" }, app)?.uses("data")).toBe(false);
    await Promise.resolve();
    expect(off.calls).toEqual([]);

    const on = fake({ enabled: true, path: "/profile/codebot.db" });
    let status: ((value: string) => void) | undefined;
    const logged: string[] = [];
    const client = Object.assign(on.rpc as object, {
      status: "ready",
      onEvent: () => () => undefined,
      onStatus: (listener: (value: string) => void) => {
        status = listener;
      },
    }) as never;
    const logger = { info: (m: string) => logged.push(m), warn: (m: string) => logged.push(`warn: ${m}`) };
    const runtime = createRustRuntime(client, { CODEBOT_RUST_RUNTIME: "1,data" }, { ...app, logger });
    expect(runtime?.uses("data")).toBe(true);
    await new Promise((done) => setTimeout(done, 0));
    expect(on.calls).toEqual([{ method: "runtime:data.init", params: app }]);
    expect(logged).toEqual(["The Rust runtime reads its data from /profile/codebot.db."]);
    status?.("stopped");
    status?.("ready");
    await new Promise((done) => setTimeout(done, 0));
    expect(on.calls.map((call) => call.method)).toEqual(["runtime:data.init", "runtime:data.init"]);

    const refused = fake({ enabled: false, reason: "The sidecar has no app database." });
    const refusedClient = Object.assign(refused.rpc as object, { status: "ready", onEvent: () => () => undefined });
    const warned: string[] = [];
    createRustRuntime(
      refusedClient as never,
      { CODEBOT_RUST_RUNTIME: "data" },
      {
        ...app,
        logger: { info: () => undefined, warn: (m: string) => warned.push(m) },
      },
    );
    await new Promise((done) => setTimeout(done, 0));
    expect(warned).toEqual(["The Rust runtime keeps its data reads on the app. The sidecar has no app database."]);
  });
});

describe("RustRuntime host ports", () => {
  function wired() {
    const { calls, rpc } = fake();
    let emit: (event: string, payload: unknown) => void = () => undefined;
    const runtime = new RustRuntime(rpc, {
      onEvent(listener) {
        emit = listener;
        return () => undefined;
      },
    });
    const flush = () => new Promise((resolve) => setTimeout(resolve, 0));
    return { calls, runtime, emit: (event: string, payload: unknown) => emit(event, payload), flush };
  }

  it("answers a port call of its scope with runtime:host.reply", async () => {
    const { calls, runtime, emit, flush } = wired();
    const seen: unknown[] = [];
    runtime.serveHost("turns", async (call) => {
      seen.push(call);
      expect(runtime.servingHostCalls).toBe(1);
      return { ok: call.args[0] };
    });
    emit("runtime:host.call", { id: 7, scope: "turns", ctx: "n1", name: "store.get", args: ["a"] });
    await flush();
    expect(seen).toHaveLength(1);
    expect(runtime.servingHostCalls).toBe(0);
    expect(calls).toEqual([{ method: "runtime:host.reply", params: { id: 7, result: { ok: "a" } } }]);
  });

  it("answers failures and unknown scopes with an error", async () => {
    const { calls, runtime, emit, flush } = wired();
    runtime.serveHost("turns", () => {
      throw new Error("no such agent");
    });
    emit("runtime:host.call", { id: 1, scope: "turns", ctx: null, name: "store.get", args: [] });
    emit("runtime:host.call", { id: 2, scope: "boot", ctx: null, name: "x.y", args: [] });
    await flush();
    expect(calls).toEqual([
      { method: "runtime:host.reply", params: { id: 1, error: { message: "no such agent" } } },
      { method: "runtime:host.reply", params: { id: 2, error: { message: "The app has no ports for scope boot." } } },
    ]);
  });

  it("sends undefined answers as null and stops serving when asked", async () => {
    const { calls, runtime, emit, flush } = wired();
    const stop = runtime.serveHost("turns", () => undefined);
    emit("runtime:host.call", { id: 3, scope: "turns", ctx: null, name: "hooks.emit", args: [] });
    await flush();
    stop();
    emit("runtime:host.call", { id: 4, scope: "turns", ctx: null, name: "hooks.emit", args: [] });
    await flush();
    expect(calls.map((c) => c.params)).toEqual([
      { id: 3, result: null },
      { id: 4, error: { message: "The app has no ports for scope turns." } },
    ]);
  });

  it("answers a malformed port call that has an id with an error, and drops one without an id", async () => {
    const { calls, runtime, emit, flush } = wired();
    const seen: unknown[] = [];
    runtime.serveHost("turns", (call) => seen.push(call));
    emit("runtime:host.call", { id: 5, scope: "turns", ctx: null, name: "store.get" });
    emit("runtime:host.call", { id: 6, scope: "turns", name: "store.get", args: [] });
    emit("runtime:host.call", { scope: "turns", ctx: null, name: "store.get", args: [] });
    emit("runtime:host.call", null);
    await flush();
    expect(seen).toEqual([]);
    const error = { message: "The app got a port call without a scope, name or args." };
    expect(calls).toEqual([
      { method: "runtime:host.reply", params: { id: 5, error } },
      { method: "runtime:host.reply", params: { id: 6, error } },
    ]);
  });

  it("passes only known turn changes to turn listeners", () => {
    const { runtime, emit } = wired();
    const got: unknown[] = [];
    runtime.onTurnsChanged((payload) => got.push(payload));
    emit("runtime:turns.changed", { cause: "check", reply: { status: "ok", result: null } });
    emit("runtime:turns.changed", { cause: "probe", error: "gone" });
    emit("runtime:turns.changed", { cause: "other" });
    emit("runtime:turns.changed", { reply: { status: "ok", result: null } });
    emit("runtime:turns.changed", null);
    expect(got).toEqual([
      { cause: "check", reply: { status: "ok", result: null } },
      { cause: "probe", error: "gone" },
    ]);
  });

  it("passes timer replies to turn listeners", () => {
    const { runtime, emit } = wired();
    const got: unknown[] = [];
    const stop = runtime.onTurnsChanged((payload) => got.push(payload));
    emit("runtime:turns.changed", { cause: "timer", reply: { status: "ok", result: null } });
    stop();
    emit("runtime:turns.changed", { cause: "timer" });
    expect(got).toEqual([{ cause: "timer", reply: { status: "ok", result: null } }]);
  });

  it("passes drain timer replies to drain listeners only", () => {
    const { runtime, emit } = wired();
    const drained: unknown[] = [];
    const turned: unknown[] = [];
    const stopDrain = runtime.onDrainChanged((payload) => drained.push(payload));
    runtime.onTurnsChanged((payload) => turned.push(payload));
    const reply = { status: "ok", result: null, actions: [{ kind: "recoverOrphans", agentId: "a1" }] };
    emit("runtime:drain.changed", { cause: "timer", reply });
    emit("runtime:drain.changed", { reply });
    emit("runtime:drain.changed", null);
    stopDrain();
    emit("runtime:drain.changed", { cause: "timer", error: "late" });
    expect(drained).toEqual([{ cause: "timer", reply }]);
    expect(turned).toEqual([]);
  });

  it("names the engine methods", async () => {
    const { calls, runtime } = wired();
    await runtime.turns.init({ home: "/h", hasCheckFinish: true, hasStepDetail: false });
    await runtime.turns.dropTurn("t", true);
    await runtime.boot.call("recoverPersistedTurns", {});
    await runtime.threads.call("rotatesSession", { agentId: "a" });
    await runtime.drain.call("mayDrain", { agentId: "a" });
    await runtime.drain.call("fireTimer", { handle: { $timer: 1 } });
    expect(calls.map((c) => c.method)).toEqual([
      "runtime:turns.init",
      "runtime:turns.dropTurn",
      "runtime:boot.recoverPersistedTurns",
      "runtime:threads.rotatesSession",
      "runtime:drain.mayDrain",
      "runtime:drain.fireTimer",
    ]);
    expect(calls[1]?.params).toEqual({ turnId: "t", markEnded: true });
  });

  it("names the thread contract and tool router methods, and gives a tool call its own time limit", async () => {
    const requests: { method: string; params: unknown; options?: unknown }[] = [];
    const rpc = {
      async request(method: string, params?: unknown, options?: unknown) {
        requests.push(options === undefined ? { method, params } : { method, params, options });
        return null;
      },
    };
    const runtime = new RustRuntime(rpc as never);
    const config = { userDataPath: "/u", sharedRoot: "/s", platform: "darwin" as const };
    await runtime.threads.init(config);
    await runtime.threads.call("ensureThread", { agentId: "a", client: { $client: "c1" } });
    await runtime.threads.stats();
    const input = {
      id: "t1",
      call: { threadId: "th", turnId: "u", callId: "c", namespace: "codebot", tool: "list_tables" },
      agentId: "a",
      gate: { features: { routines: true }, browser: false },
      sidebar: true,
      tables: false,
    };
    await runtime.tools.list();
    await runtime.tools.call(input);
    await runtime.tools.cancel("t1");
    await runtime.tools.stats();
    expect(requests).toEqual([
      { method: "runtime:threads.init", params: config },
      { method: "runtime:threads.ensureThread", params: { agentId: "a", client: { $client: "c1" } } },
      { method: "runtime:threads.stats", params: {} },
      { method: "runtime:tools.list", params: {} },
      { method: "runtime:tools.call", params: input, options: { timeoutMs: TOOL_CALL_TIMEOUT_MS } },
      { method: "runtime:tools.cancel", params: { id: "t1" } },
      { method: "runtime:tools.stats", params: {} },
    ]);
  });
});

describe("the tools part", () => {
  it("is a part of its own, off by default", () => {
    expect(rustRuntimeParts({ CODEBOT_RUST_RUNTIME: "1,turns" }).has("tools")).toBe(false);
    expect([...rustRuntimeParts({ CODEBOT_RUST_RUNTIME: "1, Tools" })]).toEqual(["tools"]);
    expect(rustRuntimeEnabled({ CODEBOT_RUST_RUNTIME: "tools" })).toBe(true);
  });
});
