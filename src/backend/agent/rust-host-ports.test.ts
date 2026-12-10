// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test doubles stand in for app objects.
// biome-ignore-all lint/plugin: the test doubles are plain records of ports.
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { AgentClient } from "../agent-client";
import { ClientIds, HostPortServer } from "./rust-host-ports";

function client(provider = "codex", extra: Record<string, unknown> = {}): AgentClient {
  return { provider, request: () => undefined, on: () => undefined, ...extra } as unknown as AgentClient;
}

function call(name: string, args: unknown[] = [], ctx: string | null = null) {
  return { id: 1, scope: "turns", ctx, name, args };
}

describe("HostPortServer", () => {
  it("calls the dependency at the port path with its parent as this", async () => {
    const usage = {
      factor: 2,
      readTurnTotals(this: { factor: number }, n: number) {
        return n * this.factor;
      },
    };
    const server = new HostPortServer({ deps: { store: { database: { usage } } }, clients: new ClientIds() });
    expect(await server.handle(call("store.database.usage.readTurnTotals", [21]))).toBe(42);
  });

  it("runs Effect answers and turns their failure into the error text", async () => {
    const server = new HostPortServer({
      deps: {
        mailbox: {
          ok: () => Effect.succeed(new Map([["d1", new Set(["x"])]])),
          bad: () => Effect.fail(new Error("database is locked")),
        },
      },
      clients: new ClientIds(),
    });
    expect(await server.handle(call("mailbox.ok"))).toEqual({ d1: ["x"] });
    await expect(server.handle(call("mailbox.bad"))).rejects.toThrow("database is locked");
  });

  it("reads property ports and rejects unknown ones", async () => {
    const server = new HostPortServer({
      deps: { planContinuation: { limit: 5 }, hooks: {} },
      clients: new ClientIds(),
    });
    expect(await server.handle(call("planContinuation.limit"))).toBe(5);
    await expect(server.handle(call("hooks.emit"))).rejects.toThrow("The app has no port hooks.emit.");
    await expect(server.handle(call("nothing.here"))).rejects.toThrow("The app has no port nothing.here.");
  });

  it("passes clients by id both ways and sends client.* to the request's client", async () => {
    const clients = new ClientIds();
    const sender = client("codex");
    const other = client("claude", { readHistory: () => undefined, name: "other" });
    let seen: unknown;
    const server = new HostPortServer({
      deps: {
        providers: {
          clientFor: () => other,
          same: (c: unknown) => {
            seen = c;
            return c === sender;
          },
        },
      },
      clients,
    });
    const close = server.open("n1", sender);
    const senderId = clients.idOf(sender);
    expect(await server.handle(call("providers.same", [{ $client: senderId }], "n1"))).toBe(true);
    expect(seen).toBe(sender);
    const answer = (await server.handle(call("providers.clientFor", [], "n1"))) as { $client: string };
    expect(answer).toEqual({ $client: clients.idOf(other), provider: "claude", readsHistory: true });
    (other as unknown as { request: () => string }).request = () => "from other";
    expect(await server.handle(call("client.request", [], "n1"))).toBe("from other");
    close();
    await expect(server.handle(call("client.request", [], "n1"))).rejects.toThrow(
      "The engine request n1 has ended, so the app refuses its late port call client.request.",
    );
    await expect(server.handle(call("client.request", [], null))).rejects.toThrow("No client for client.request.");
  });

  it("gives an Error for an engine error value, and runs the adapter of a port before the call", async () => {
    const seen: unknown[][] = [];
    const hooks = {
      emitError(code: string, error: unknown) {
        seen.push([code, error]);
      },
      count(ids: ReadonlySet<string>) {
        return ids.size;
      },
    };
    const server = new HostPortServer({
      deps: { hooks },
      clients: new ClientIds(),
      adapt: { "hooks.count": ([ids]) => [new Set(ids as string[])] },
    });
    await server.handle(call("hooks.emitError", ["turn_completion_failed", { $error: "The turn broke." }]));
    await server.handle(call("hooks.emitError", ["agent_error", { $error: "x", extra: 1 }]));
    const [, reported] = seen[0] ?? [];
    expect(reported).toBeInstanceOf(Error);
    expect(reported instanceof Error ? reported.message : null).toBe("The turn broke.");
    expect(seen[1]?.[1]).toEqual({ $error: "x", extra: 1 });
    expect(await server.handle(call("hooks.count", [["a", "b", "a"]]))).toBe(2);
  });

  it("lets default parameters apply where the engine sends null for a value the TypeScript left out", async () => {
    const seen: unknown[][] = [];
    const conversation = {
      emitConversation(snapshot: string, eventType = "conversation.snapshot-updated", detail: unknown = { count: 1 }) {
        seen.push([snapshot, eventType, detail]);
      },
      nextQueued(agentId: string, taskId: string | null = null) {
        seen.push([agentId, taskId]);
      },
      markTerminal(agentId: string, status: string | null, error: string | null) {
        seen.push([agentId, status, error]);
      },
      rest: (...args: unknown[]) => {
        seen.push(args);
      },
    };
    const server = new HostPortServer({ deps: { conversation }, clients: new ClientIds() });
    await server.handle(call("conversation.emitConversation", ["s", null, null]));
    await server.handle(call("conversation.emitConversation", ["s", "turn.started", { turnId: "t1" }]));
    await server.handle(call("conversation.nextQueued", ["a", null]));
    await server.handle(call("conversation.markTerminal", ["a", null, null]));
    await server.handle(call("conversation.rest", ["a", null]));
    expect(seen).toEqual([
      ["s", "conversation.snapshot-updated", { count: 1 }],
      ["s", "turn.started", { turnId: "t1" }],
      ["a", null],
      ["a", null, null],
      ["a", null],
    ]);
  });

  it("refuses every late port call of an ended engine request, and serves calls of other requests", async () => {
    const writes: unknown[] = [];
    const server = new HostPortServer({
      deps: { mailbox: { markTerminal: (...args: unknown[]) => writes.push(args) } },
      clients: new ClientIds(),
    });
    const close = server.open("n2", null);
    await server.handle(call("mailbox.markTerminal", ["a", ["d0"]], "n2"));
    close();
    await expect(server.handle(call("mailbox.markTerminal", ["a", ["d1"]], "n2"))).rejects.toThrow(
      "The engine request n2 has ended, so the app refuses its late port call mailbox.markTerminal.",
    );
    await server.handle(call("mailbox.markTerminal", ["a", ["d2"]], null));
    await server.handle(call("mailbox.markTerminal", ["a", ["d3"]], "timer-1"));
    expect(writes).toEqual([
      ["a", ["d0"]],
      ["a", ["d2"]],
      ["a", ["d3"]],
    ]);
  });

  it("encodes answers like the recorders", async () => {
    const server = new HostPortServer({
      deps: {
        x: {
          value: () => ({
            when: new Date("2026-01-01T00:00:00.000Z"),
            error: new Error("boom"),
            skip: undefined,
            fn: () => 1,
            nan: Number.NaN,
            list: [1, undefined],
          }),
        },
      },
      clients: new ClientIds(),
    });
    expect(await server.handle(call("x.value"))).toEqual({
      when: "2026-01-01T00:00:00.000Z",
      error: { $error: "boom" },
      nan: null,
      list: [1, null],
    });
  });

  it("writes a snapshot argument into the live snapshot object", async () => {
    const live: Record<string, unknown> = { agentId: "a", threadId: "t", revision: 1, messages: [], stale: true };
    let got: unknown;
    const server = new HostPortServer({
      deps: {
        conversation: {
          emitConversation: (snapshot: unknown) => {
            got = snapshot;
          },
        },
      },
      clients: new ClientIds(),
      liveSnapshot: () => live,
    });
    await server.handle(
      call("conversation.emitConversation", [{ agentId: "a", threadId: "t", revision: 2, messages: [{ id: "m" }] }]),
    );
    expect(got).toBe(live);
    expect(live).toEqual({ agentId: "a", threadId: "t", revision: 2, messages: [{ id: "m" }] });
  });

  it("answers special ports first", async () => {
    const server = new HostPortServer({
      deps: { usage: { collect: () => "table" } },
      clients: new ClientIds(),
      special: { "usage.collect": (args) => `special ${args.length}` },
    });
    expect(await server.handle(call("usage.collect", [1, 2]))).toBe("special 2");
  });

  it("reports a gone client", async () => {
    const server = new HostPortServer({ deps: { a: { b: (x: unknown) => x } }, clients: new ClientIds() });
    await expect(server.handle(call("a.b", [{ $client: "c99" }]))).rejects.toThrow("The client c99 is gone.");
  });
});
