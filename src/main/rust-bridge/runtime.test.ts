// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test doubles stand in for the sidecar client.
import { describe, expect, it } from "vitest";
import { createRustRuntime, RustRuntime, rustRuntimeEnabled } from "./runtime";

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
    expect(calls).toEqual([{ method: "runtime:scheduler.routineStatusForDelivery", params: { status: "completed", error: null } }]);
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
});
