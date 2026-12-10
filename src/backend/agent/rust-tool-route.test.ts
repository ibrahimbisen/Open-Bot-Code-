// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test doubles stand in for app objects.
// biome-ignore-all lint/plugin: the test doubles are plain records of ports.
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { RustRuntime, type ToolCallReply } from "../../main/rust-bridge/runtime";
import type { AgentTables } from "../agent-data/agent-tables";
import type { DynamicToolCallParams } from "../protocol";
import { RustToolError, type RustToolPorts, RustToolRoute } from "./rust-tool-route";
import type { AgentSidebar } from "./sidebar-tools";

type HostReply = { id: number; result?: unknown; error?: { message: string } };

function harness(
  answer: (
    params: Record<string, unknown>,
    host: (name: string, args: unknown[]) => Promise<HostReply>,
  ) => Promise<unknown>,
) {
  const requests: { method: string; params: Record<string, unknown> }[] = [];
  const waiting = new Map<number, (reply: HostReply) => void>();
  let emit: (event: string, payload: unknown) => void = () => undefined;
  let nextHostCall = 1;
  const rpc = {
    async request(method: string, params: Record<string, unknown> = {}) {
      requests.push({ method, params });
      if (method === "runtime:host.reply") {
        waiting.get(params.id as number)?.(params as unknown as HostReply);
        return null;
      }
      if (method === "runtime:tools.list") return { tools: ["list_tables", "create_section", "velm_list_boards"] };
      if (method === "runtime:tools.call") {
        const host = (name: string, args: unknown[]) =>
          new Promise<HostReply>((resolve) => {
            const id = nextHostCall++;
            waiting.set(id, resolve);
            emit("runtime:host.call", { id, scope: "tools", ctx: params.id, name, args });
          });
        return answer(params, host);
      }
      return null;
    },
  };
  const runtime = new RustRuntime(
    rpc as never,
    {
      onEvent(listener) {
        emit = listener;
        return () => undefined;
      },
    },
    { parts: ["tools"] },
  );
  return { runtime, requests };
}

const params: DynamicToolCallParams = {
  threadId: "t1",
  turnId: "u1",
  callId: "c1",
  namespace: "codebot",
  tool: "list_tables",
  arguments: {},
};

function ports(extra: Partial<RustToolPorts> = {}): RustToolPorts {
  return {
    agentForThread: (threadId) => (threadId === "t1" ? "a1" : null),
    redactMcp: (text) => text.replace("secret", "[redacted]"),
    redactMcpForAgent: (text) => text,
    sidebar: null,
    tables: null,
    agentIds: () => ["a1", "a2"],
    channelIds: () => new Set(["c1"]),
    fromRemoteMember: () => false,
    visibleToMembers: (agentId) => agentId === "a2",
    externalOrChannel: () => false,
    ...extra,
  };
}

const answered: ToolCallReply = {
  outcome: "answer",
  answer: { success: false, contentItems: [{ type: "inputText", text: '{"error":"no"}' }] },
  remembered: [
    {
      threadId: "t1",
      tool: "list_tables",
      answer: { success: false, contentItems: [{ type: "inputText", text: '{"error":"no"}' }] },
    },
  ],
  hostCalls: 0,
};

describe("RustToolRoute", () => {
  it("owns the listed tools once ready, and none while the runtime is gone", async () => {
    const { runtime } = harness(async () => answered);
    const route = new RustToolRoute({ rust: runtime, ports: ports() });
    expect(route.owns("list_tables")).toBe(false);
    expect(await route.ready).toBe(true);
    expect(route.owns("list_tables")).toBe(true);
    expect(route.owns("send_message")).toBe(false);
    runtime.connectionLost();
    expect(route.owns("list_tables")).toBe(false);
    await runtime.restarted();
    expect(await route.ready).toBe(true);
    expect(route.owns("list_tables")).toBe(true);
    route.close();
    expect(route.owns("list_tables")).toBe(false);
  });

  it("sends the call with the agent, the switches and what the app has, and passes the answer on", async () => {
    const { runtime, requests } = harness(async () => answered);
    const tables = {} as AgentTables;
    const route = new RustToolRoute({ rust: runtime, ports: ports({ tables }) });
    await route.ready;
    const outcome = await route.call(params);
    expect(outcome).toEqual({ kind: "answer", answer: answered.answer, remembered: answered.remembered });
    const sent = requests.find((request) => request.method === "runtime:tools.call")?.params;
    expect(sent).toMatchObject({ id: "tool-1", call: params, agentId: "a1", sidebar: false, tables: true });
    expect(sent?.gate).toMatchObject({ features: { routines: expect.any(Boolean) }, browser: expect.any(Boolean) });
  });

  it("gives the app path back, a cancel without an answer, and an error for an escaping failure or a lost call", async () => {
    const replies: unknown[] = [
      { outcome: "notHandled", remembered: [], hostCalls: 0 },
      { outcome: "cancelled", remembered: [], hostCalls: 0 },
      { outcome: "error", message: "Error: The sending CodeBot agent is unknown.", remembered: [], hostCalls: 0 },
    ];
    const { runtime } = harness(async () => {
      const reply = replies.shift();
      if (!reply) throw new Error("runtime:tools.call took longer than 300000 ms.");
      return reply;
    });
    const route = new RustToolRoute({ rust: runtime, ports: ports() });
    await route.ready;
    expect(await route.call(params)).toEqual({ kind: "typescript" });
    expect(await route.call(params)).toEqual({ kind: "cancelled" });
    expect(await route.call(params)).toEqual({
      kind: "error",
      message: "Error: The sending CodeBot agent is unknown.",
    });
    expect(await route.call(params)).toEqual({
      kind: "error",
      message: "Error: The Rust tool router did not answer: runtime:tools.call took longer than 300000 ms.",
    });
    const error = new RustToolError("Error: The sending CodeBot agent is unknown.");
    expect(String(error)).toBe("Error: The sending CodeBot agent is unknown.");
  });

  it("asks the Rust side to stop when the provider stops waiting", async () => {
    let release: (value: unknown) => void = () => undefined;
    const { runtime, requests } = harness(
      () =>
        new Promise((resolve) => {
          release = resolve;
        }),
    );
    const route = new RustToolRoute({ rust: runtime, ports: ports() });
    await route.ready;
    const abort = new AbortController();
    const pending = route.call(params, abort.signal);
    abort.abort();
    release({ outcome: "cancelled", remembered: [], hostCalls: 0 });
    expect(await pending).toEqual({ kind: "cancelled" });
    expect(requests.filter((request) => request.method === "runtime:tools.cancel")).toEqual([
      { method: "runtime:tools.cancel", params: { id: "tool-1" } },
    ]);
  });

  it("answers the tool ports of its calls", async () => {
    const mutated: unknown[] = [];
    const sidebar = {
      getSnapshot: () => ({ sections: [{ id: "s1", name: "Team" }] }),
      mutate: (action: unknown, ids: ReadonlySet<string>) => {
        mutated.push([action, [...ids]]);
        return Effect.fail({ cause: new Error("A section with this name exists.") });
      },
    } as unknown as AgentSidebar;
    const tables = {
      list: () => Effect.succeed({ ok: true, value: [{ name: "people" }] }),
      query: (sql: string, values: unknown[]) => Effect.succeed({ ok: false, message: `${sql} ${values.length}` }),
      execute: () => Effect.fail(new Error("disk full")),
      remove: () => Effect.die(new TypeError("bad table")),
    } as unknown as AgentTables;
    let replies: HostReply[] = [];
    const { runtime } = harness(async (_, host) => {
      replies = [
        await host("conversation.agentForThread", ["t9"]),
        await host("hooks.redactMcp", ["a secret"]),
        await host("velm.visibleToMembers", ["a2"]),
        await host("ids.agents", []),
        await host("ids.channels", []),
        await host("sidebar.getSnapshot", []),
        await host("sidebar.mutate", [{ type: "create", name: "Team" }, ["a1", "c1"]]),
        await host("tables.list", []),
        await host("tables.query", ["SELECT ?", [1]]),
        await host("tables.execute", ["a1", "INSERT", []]),
        await host("tables.remove", ["a1", "people"]),
        await host("store.list", []),
      ];
      return { outcome: "notHandled", remembered: [], hostCalls: replies.length };
    });
    const route = new RustToolRoute({ rust: runtime, ports: ports({ sidebar, tables }) });
    await route.ready;
    await route.call(params);
    expect(replies.map(({ id: _, ...rest }) => rest)).toEqual([
      { result: null },
      { result: "a [redacted]" },
      { result: true },
      { result: ["a1", "a2"] },
      { result: ["c1"] },
      { result: { sections: [{ id: "s1", name: "Team" }] } },
      { error: { message: "A section with this name exists." } },
      { result: { ok: true, value: [{ name: "people" }] } },
      { result: { ok: false, message: "SELECT ? 1" } },
      { error: { message: "Error: disk full" } },
      { error: { message: "TypeError: bad table" } },
      { error: { message: "The app has no port store.list." } },
    ]);
    expect(mutated).toEqual([[{ type: "create", name: "Team" }, ["a1", "c1"]]]);
  });

  it("refuses a port call that comes after its call ended", async () => {
    let late: (name: string, args: unknown[]) => Promise<HostReply> = async () => ({ id: 0 });
    const { runtime } = harness(async (_, host) => {
      late = host;
      return { outcome: "notHandled", remembered: [], hostCalls: 0 };
    });
    const route = new RustToolRoute({ rust: runtime, ports: ports() });
    await route.ready;
    await route.call(params);
    const reply = await late("hooks.redactMcp", ["x"]);
    expect(reply.error?.message).toContain("has ended");
  });
});
