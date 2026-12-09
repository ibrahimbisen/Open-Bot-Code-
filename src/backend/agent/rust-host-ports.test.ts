// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test doubles stand in for app objects.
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
    // The last client a port answered is the one `client.*` reaches.
    (other as unknown as { request: () => string }).request = () => "from other";
    expect(await server.handle(call("client.request", [], "n1"))).toBe("from other");
    close();
    await expect(server.handle(call("client.request", [], "n1"))).rejects.toThrow("No client for client.request.");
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
