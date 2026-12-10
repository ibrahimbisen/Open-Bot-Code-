// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test doubles stand in for app objects.
// biome-ignore-all lint/plugin: the test doubles are plain records of ports.
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { AgentClient } from "../agent-client";
import { ClientIds, HostPortServer, mergeSnapshot, sameJson } from "./rust-host-ports";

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

  it("writes only the engine's changes into the live snapshot once the engine has read it", async () => {
    const live: Record<string, unknown> = {
      agentId: "a",
      threadId: "t",
      revision: 1,
      activeTurnId: "t1",
      messages: [
        { id: "u1", author: "user", text: "Hi", delivery: { id: "u1", status: "running" } },
        { id: "a1", author: "assistant", text: "Hel", status: "streaming" },
      ],
    };
    const server = new HostPortServer({
      deps: {
        conversation: { ensureSnapshot: () => live },
        mailboxSync: {
          emitQueue: () => {
            const messages = live.messages as Array<Record<string, unknown>>;
            messages.splice(1, 0, { id: "u2", author: "user", text: "More", delivery: { id: "u2", status: "queued" } });
            Object.assign(messages[0] as object, { delivery: { id: "u1", status: "completed" } });
            live.revision = 2;
          },
        },
      },
      clients: new ClientIds(),
      special: { "conversation.$putSnapshot": () => null },
      liveSnapshot: () => live,
    });
    const answer = await server.handle(call("conversation.ensureSnapshot", ["a", "t"]));
    const copy = JSON.parse(JSON.stringify(answer)) as Record<string, unknown>;
    await server.handle(call("mailboxSync.emitQueue", ["a"]));
    const messages = copy.messages as Array<Record<string, unknown>>;
    Object.assign(messages[1] as object, { text: "Hello", status: "completed" });
    messages.push({ id: "a2", author: "assistant", text: "Done", status: "completed" });
    copy.activeTurnId = null;
    await server.handle(call("conversation.$putSnapshot", ["a", "t", copy]));
    expect(live).toEqual({
      agentId: "a",
      threadId: "t",
      revision: 2,
      activeTurnId: null,
      messages: [
        { id: "u1", author: "user", text: "Hi", delivery: { id: "u1", status: "completed" } },
        { id: "u2", author: "user", text: "More", delivery: { id: "u2", status: "queued" } },
        { id: "a1", author: "assistant", text: "Hello", status: "completed" },
        { id: "a2", author: "assistant", text: "Done", status: "completed" },
      ],
    });
    (live.messages as Array<Record<string, unknown>>).push({ id: "x" });
    expect(copy.messages).toHaveLength(3);
  });

  it("gives the ports that take a snapshot copy the copy, not the live snapshot", async () => {
    const live: Record<string, unknown> = { agentId: "a", threadId: "t", revision: 1, messages: [{ id: "m" }] };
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
      snapshotCopies: ["conversation.emitConversation"],
    });
    const copy = { agentId: "a", threadId: "t", revision: 0, messages: [] };
    await server.handle(call("conversation.emitConversation", [copy]));
    expect(got).toEqual(copy);
    expect(got).not.toBe(live);
    expect(live).toEqual({ agentId: "a", threadId: "t", revision: 1, messages: [{ id: "m" }] });
  });

  it("keeps the live snapshot of a request when the app replaces its cached snapshot during the request", async () => {
    const engineSnapshot = { agentId: "a", threadId: "t", revision: 1, activeTurnId: "t1", messages: [{ id: "a1" }] };
    const first: Record<string, unknown> = structuredClone(engineSnapshot);
    let cached = first;
    const got: unknown[] = [];
    const server = new HostPortServer({
      deps: { conversation: { touch: (snapshot: unknown) => got.push(snapshot) } },
      clients: new ClientIds(),
      special: {
        "conversation.$currentSnapshot": ([agentId, threadId], context) =>
          context.live({ agentId: agentId as string, threadId: threadId as string }),
      },
      liveSnapshot: () => cached,
    });
    const close = server.open("n1", null);
    const copy: Record<string, unknown> = { ...structuredClone(engineSnapshot), activeTurnId: null };
    await server.handle(call("conversation.touch", [structuredClone(copy)], "n1"));
    const persisted: Record<string, unknown> = structuredClone(engineSnapshot);
    cached = persisted;
    copy.messages = [{ id: "a1" }, { id: "t1:memory-changes" }];
    await server.handle(call("conversation.touch", [structuredClone(copy)], "n1"));
    expect(got[0]).toBe(first);
    expect(got[1]).toBe(first);
    expect(first).toMatchObject({ activeTurnId: null, messages: [{ id: "a1" }, { id: "t1:memory-changes" }] });
    expect(persisted).toEqual(engineSnapshot);
    expect(await server.handle(call("conversation.$currentSnapshot", ["a", "t"], "n1"))).toMatchObject({
      activeTurnId: null,
      messages: [{ id: "a1" }, { id: "t1:memory-changes" }],
    });
    close();
    const next = server.open("n2", null);
    await server.handle(call("conversation.touch", [structuredClone(copy)], "n2"));
    expect(got[2]).toBe(persisted);
    next();
  });

  it("keeps one live snapshot per engine-started request until a call of another request comes", async () => {
    let cached: Record<string, unknown> = {};
    const objects: Record<string, unknown>[] = [];
    const replaceCached = () => {
      cached = { agentId: "a", threadId: "t", revision: 1, messages: [] };
      objects.push(cached);
    };
    const got: unknown[] = [];
    const deps = { conversation: { touch: (snapshot: unknown) => got.push(snapshot) } };
    const snapshot = { agentId: "a", threadId: "t", revision: 1, messages: [{ id: "m1" }] };
    const serial = new HostPortServer({
      deps,
      clients: new ClientIds(),
      liveSnapshot: () => cached,
      serialRequests: true,
    });
    replaceCached();
    await serial.handle(call("conversation.touch", [structuredClone(snapshot)], "timer-1"));
    replaceCached();
    await serial.handle(call("conversation.touch", [structuredClone(snapshot)], "timer-1"));
    await serial.handle(call("conversation.touch", [structuredClone(snapshot)], "check-1-1"));
    replaceCached();
    await serial.handle(call("conversation.touch", [structuredClone(snapshot)], "timer-1"));
    expect(got).toHaveLength(4);
    expect(got[0]).toBe(objects[0]);
    expect(got[1]).toBe(objects[0]);
    expect(got[2]).toBe(objects[1]);
    expect(got[3]).toBe(objects[2]);

    const parallel = new HostPortServer({ deps, clients: new ClientIds(), liveSnapshot: () => cached });
    await parallel.handle(call("conversation.touch", [structuredClone(snapshot)], "x1"));
    replaceCached();
    await parallel.handle(call("conversation.touch", [structuredClone(snapshot)], "x1"));
    expect(got[4]).toBe(objects[2]);
    expect(got[5]).toBe(objects[3]);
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

describe("mergeSnapshot", () => {
  const user = (id: string, status: string) => ({ id, author: "user", delivery: { id, status } });

  it("applies what the engine changed against its base, and keeps what the app changed", () => {
    const base = { agentId: "a", revision: 1, mode: "x", messages: [user("u1", "running"), { id: "a1", text: "A" }] };
    const live: Record<string, unknown> = {
      agentId: "a",
      revision: 2,
      mode: "x",
      extra: true,
      messages: [user("u0", "completed"), { id: "a1", text: "A", reactions: [] }, user("u1", "completed")],
    };
    const copy = {
      agentId: "a",
      revision: 1,
      messages: [user("u1", "running"), { id: "a1", text: "AB" }, { id: "a2" }],
    };
    mergeSnapshot(live, base, copy);
    expect(live).toEqual({
      agentId: "a",
      revision: 2,
      extra: true,
      messages: [
        user("u0", "completed"),
        user("u1", "completed"),
        { id: "a1", text: "AB", reactions: [] },
        { id: "a2" },
      ],
    });
  });

  it("removes what the engine removed, keeps the app's removal of an unchanged message, and lets an engine change win", () => {
    const base = { agentId: "a", revision: 1, messages: [{ id: "m1" }, { id: "m2" }, { id: "m3", text: "a" }] };
    const live: Record<string, unknown> = { agentId: "a", revision: 1, messages: [{ id: "m1" }, { id: "m2" }] };
    const copy = { agentId: "a", revision: 1, messages: [{ id: "m2" }, { id: "m3", text: "b" }] };
    mergeSnapshot(live, base, copy);
    expect(live.messages).toEqual([{ id: "m2" }, { id: "m3", text: "b" }]);
    const without = { agentId: "a", revision: 1, messages: [{ id: "m1" }, { id: "m2" }] };
    mergeSnapshot(live, without, { ...without, messages: [{ id: "m1" }, { id: "m2" }] });
    expect(live.messages).toEqual([{ id: "m2" }, { id: "m3", text: "b" }]);
  });

  it("takes the whole message list when the ids do not name each message once", () => {
    const base = { agentId: "a", revision: 1, messages: [{ id: "m" }, { id: "m" }] };
    const live: Record<string, unknown> = {
      agentId: "a",
      revision: 1,
      messages: [{ id: "m" }, { id: "m" }, { id: "n" }],
    };
    mergeSnapshot(live, base, { agentId: "a", revision: 1, messages: [{ id: "m" }] });
    expect(live.messages).toEqual([{ id: "m" }]);
  });

  it("compares JSON values without the key order and without undefined members", () => {
    expect(sameJson({ a: 1, b: [1, { c: null }] }, { b: [1, { c: null }], a: 1 })).toBe(true);
    expect(sameJson({ a: 1, b: undefined }, { a: 1 })).toBe(true);
    expect(sameJson({ a: 1 }, { a: 1, b: null })).toBe(false);
    expect(sameJson([1, 2], [2, 1])).toBe(false);
    expect(sameJson([], {})).toBe(false);
  });
});
