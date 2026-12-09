// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the fake bridge returns canned JSON for typed calls.
// biome-ignore-all lint/plugin: the fake bridge takes and gives generic JSON, like RustBridgeClient.request.
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import {
  type ConnectionIdentity,
  DiscordApiError,
  MessagingConnectionError,
  type MessagingDriver,
  TelegramCallError,
  type TransportSink,
} from "../../backend/messaging/messaging-types";
import { SlackApiError } from "../../backend/messaging/slack/slack-web-api";
import { RustBridgeRpcError, type RustBridgeStatus, RustBridgeUnavailableError } from "./client";
import {
  ADAPTER_FAILED,
  adapterCause,
  DIRECT_FAILED,
  type DirectBridge,
  DirectConnections,
  DirectModeError,
  lazyBridge,
  messagingDirect,
  rustMessagingDirectForApp,
  UNKNOWN_HANDLE,
  withRustDirect,
} from "./messaging-direct";

type Handler = (params: Record<string, unknown>) => unknown;

function fakeBridge(handlers: Record<string, Handler>) {
  const events = new Set<(name: string, payload: unknown) => void>();
  const statuses = new Set<(status: RustBridgeStatus) => void>();
  const calls: Array<[string, Record<string, unknown>]> = [];
  const bridge = {
    status: "ready" as RustBridgeStatus,
    request: (async (method: string, params?: unknown) => {
      const input = (params ?? {}) as Record<string, unknown>;
      calls.push([method, input]);
      const handler = handlers[method];
      if (!handler) throw new Error(`unexpected ${method}`);
      return handler(input);
    }) as DirectBridge["request"],
    onEvent: (listener: (name: string, payload: unknown) => void) => {
      events.add(listener);
      return () => events.delete(listener);
    },
    onStatus: (listener: (status: RustBridgeStatus) => void) => {
      statuses.add(listener);
      return () => statuses.delete(listener);
    },
  };
  return {
    bridge,
    calls,
    emit: (payload: unknown) => {
      for (const listener of events) listener("messaging:conn", payload);
    },
    status: (status: RustBridgeStatus) => {
      for (const listener of statuses) listener(status);
    },
  };
}

function relayDriver(platform: MessagingDriver["platform"]): MessagingDriver {
  return {
    platform,
    requiredCredential: "botToken",
    createAdapter: vi.fn(() => ({ relay: true }) as never),
    createTransport: vi.fn(() => ({ relayTransport: true }) as never),
  };
}

function recordingSink() {
  const seen: unknown[] = [];
  const sink: TransportSink = {
    state: (state, detail) => seen.push(["state", state, detail]),
    message: (message) => seen.push(["message", message]),
    action: (action) => seen.push(["action", action]),
    renamed: (name) => seen.push(["renamed", name]),
    placeCreated: (id) => seen.push(["placeCreated", id]),
  };
  return { sink, seen };
}

const identity: ConnectionIdentity = {
  workspaceId: "1",
  workspaceName: "Home",
  botUserId: "77",
  appId: "77",
  missingScopes: [],
};

const direct = { mode: "direct", connectionId: "c1", guildId: "1", guildName: "Home", appId: "77" };
const options = { connectionId: "c1", rateLimited: vi.fn() };

describe("withRustDirect", () => {
  it("leaves relay credentials and WhatsApp to the TypeScript driver", () => {
    const fake = fakeBridge({});
    const connections = new DirectConnections(fake.bridge);
    const relay = relayDriver("discord");
    const wrapped = withRustDirect(relay, connections);
    expect(wrapped.platform).toBe("discord");
    expect(wrapped.createAdapter({ guildId: "1" }, options)).toEqual({ relay: true });
    expect(wrapped.createTransport({ guildId: "1" }, identity)).toEqual({ relayTransport: true });
    const whatsapp = relayDriver("whatsapp");
    expect(withRustDirect(whatsapp, connections)).toBe(whatsapp);
    expect(fake.calls).toEqual([]);
  });

  it("sends adapter calls of a direct connection to messaging:conn with its handle", async () => {
    const fake = fakeBridge({
      "messaging:conn.open": () => ({ handle: 5, searchesHistory: false }),
      "messaging:conn.identify": () => identity,
      "messaging:conn.call": ({ op }) => (op === "post" ? "555" : null),
    });
    const wrapped = withRustDirect(relayDriver("discord"), new DirectConnections(fake.bridge));
    const adapter = wrapped.createAdapter(direct, options);
    expect(await Effect.runPromise(adapter.identify())).toEqual(identity);
    const target = { platformChannelId: "100", replyThreadId: null };
    expect(await Effect.runPromise(adapter.post(target, { text: "hi" }))).toBe("555");
    await Effect.runPromise(adapter.recent("100", null, 20, { query: "x" }));
    expect(fake.calls).toEqual([
      ["messaging:conn.open", { connectionId: "c1", platform: "discord", credentials: direct }],
      ["messaging:conn.identify", { handle: 5 }],
      ["messaging:conn.call", { handle: 5, op: "post", args: { target, body: { text: "hi" } } }],
      [
        "messaging:conn.call",
        {
          handle: 5,
          op: "recent",
          args: { platformChannelId: "100", threadKey: null, limit: 20, filter: { query: "x" } },
        },
      ],
    ]);
    // the optional methods of the Discord adapter, and none of the others
    expect(adapter.searchesHistory).toBe(true);
    expect([adapter.roles, adapter.postEmbeds, adapter.postFileWithText, adapter.addEmoji].every(Boolean)).toBe(true);
    expect(adapter.remove).toBeUndefined();
    expect(adapter.joinPublicPlaces).toBeUndefined();
    expect(adapter.mention("42")).toBe("<@42>");
  });

  it("gives each platform the optional methods and mention of its TypeScript adapter", () => {
    const fake = fakeBridge({});
    const connections = new DirectConnections(fake.bridge);
    const slack = withRustDirect(relayDriver("slack"), connections).createAdapter(
      { mode: "direct", connectionId: "s" },
      options,
    );
    expect([slack.remove, slack.addEmoji, slack.joinPublicPlaces, slack.joinPlace].every(Boolean)).toBe(true);
    expect(slack.roles).toBeUndefined();
    expect(slack.mention("U1")).toBe("@U1");
    expect(slack.mention("u1")).toBe("u1");
    const telegram = withRustDirect(relayDriver("telegram"), connections).createAdapter(
      { mode: "direct", connectionId: "t" },
      options,
    );
    expect([telegram.remove, telegram.addEmoji].every(Boolean)).toBe(true);
    expect(telegram.postEmbeds).toBeUndefined();
    expect(telegram.mention("42")).toBe("@42");
  });

  it("starts the transport and routes the events of its handle to the sink", async () => {
    const fake = fakeBridge({
      "messaging:conn.open": () => ({ handle: 9 }),
      "messaging:conn.identify": () => identity,
      "messaging:conn.start": () => null,
      "messaging:conn.reconnect": () => null,
      "messaging:conn.close": () => null,
    });
    const rateLimited = vi.fn();
    const wrapped = withRustDirect(relayDriver("discord"), new DirectConnections(fake.bridge));
    const adapter = wrapped.createAdapter(direct, { connectionId: "c1", rateLimited });
    await Effect.runPromise(adapter.identify());
    const transport = wrapped.createTransport(direct, identity);
    const { sink, seen } = recordingSink();
    transport.start(sink);
    await vi.waitFor(() => expect(fake.calls.some(([method]) => method === "messaging:conn.start")).toBe(true));
    expect(fake.calls.find(([method]) => method === "messaging:conn.start")?.[1]).toEqual({ handle: 9, identity });
    const message = { text: "hi", platformChannelId: "100" };
    fake.emit({
      handle: 9,
      connectionId: "c1",
      type: "state",
      state: "rate_limited",
      retryAt: "2026-12-09T00:00:00.000Z",
    });
    fake.emit({ handle: 9, connectionId: "c1", type: "message", message });
    fake.emit({ handle: 9, connectionId: "c1", type: "action", action: { type: "stop", token: "t" } });
    fake.emit({ handle: 9, connectionId: "c1", type: "renamed", workspaceName: "New" });
    fake.emit({ handle: 9, connectionId: "c1", type: "placeCreated", platformChannelId: "C9" });
    fake.emit({ handle: 9, connectionId: "c1", type: "rateLimited", retryAt: "later" });
    fake.emit({ handle: 8, connectionId: "c1", type: "message", message: { text: "old handle" } });
    expect(seen).toEqual([
      ["state", "rate_limited", { retryAt: "2026-12-09T00:00:00.000Z" }],
      ["message", message],
      ["action", { type: "stop", token: "t" }],
      ["renamed", "New"],
      ["placeCreated", "C9"],
    ]);
    expect(rateLimited).toHaveBeenCalledWith("later");
    transport.reconnect();
    await vi.waitFor(() => expect(fake.calls.some(([method]) => method === "messaging:conn.reconnect")).toBe(true));
    await Effect.runPromise(transport.stop());
    expect(await Effect.runPromiseExit(adapter.places())).toMatchObject({ _tag: "Failure" });
    fake.emit({ handle: 9, connectionId: "c1", type: "message", message });
    expect(seen).toHaveLength(5);
    expect(fake.calls.map(([method]) => method)).toEqual([
      "messaging:conn.open",
      "messaging:conn.identify",
      "messaging:conn.start",
      "messaging:conn.reconnect",
      "messaging:conn.close",
    ]);
    expect(await Effect.runPromise(transport.deliver?.({} as never) ?? Effect.succeed(null))).toEqual({ status: 404 });
  });

  it("opens again and restarts when the core forgot the handle", async () => {
    let opens = 0;
    let forgot = true;
    const fake = fakeBridge({
      "messaging:conn.open": () => ({ handle: ++opens }),
      "messaging:conn.identify": () => identity,
      "messaging:conn.start": () => null,
      "messaging:conn.call": ({ handle }) => {
        if (handle === 1 && forgot) {
          forgot = false;
          throw new RustBridgeRpcError(UNKNOWN_HANDLE, "closed");
        }
        return "ok";
      },
    });
    const wrapped = withRustDirect(relayDriver("discord"), new DirectConnections(fake.bridge));
    const adapter = wrapped.createAdapter(direct, options);
    await Effect.runPromise(adapter.identify());
    wrapped.createTransport(direct, identity).start(recordingSink().sink);
    await vi.waitFor(() => expect(fake.calls.filter(([m]) => m === "messaging:conn.start")).toHaveLength(1));
    const target = { platformChannelId: "100", replyThreadId: null };
    expect(await Effect.runPromise(adapter.post(target, { text: "x" }))).toBe("ok");
    expect(fake.calls.map(([method, params]) => [method, params.handle])).toEqual([
      ["messaging:conn.open", undefined],
      ["messaging:conn.identify", 1],
      ["messaging:conn.start", 1],
      ["messaging:conn.call", 1],
      ["messaging:conn.open", undefined],
      ["messaging:conn.start", 2],
      ["messaging:conn.call", 2],
    ]);
  });

  it("reports reconnecting while the core restarts and opens the running connections again after", async () => {
    let opens = 0;
    const fake = fakeBridge({
      "messaging:conn.open": () => ({ handle: ++opens }),
      "messaging:conn.identify": () => identity,
      "messaging:conn.start": () => null,
    });
    const wrapped = withRustDirect(relayDriver("discord"), new DirectConnections(fake.bridge));
    await Effect.runPromise(wrapped.createAdapter(direct, options).identify());
    const { sink, seen } = recordingSink();
    wrapped.createTransport(direct, identity).start(sink);
    fake.status("ready");
    fake.status("restarting");
    expect(seen).toEqual([["state", "reconnecting", undefined]]);
    fake.status("ready");
    await vi.waitFor(() => expect(fake.calls.filter(([m]) => m === "messaging:conn.start")).toHaveLength(2));
    expect(fake.calls.filter(([m]) => m === "messaging:conn.start").map(([, p]) => p.handle)).toEqual([1, 2]);
  });

  it("refuses a direct transport without a connection (no adapter was made)", () => {
    const wrapped = withRustDirect(relayDriver("telegram"), new DirectConnections(fakeBridge({}).bridge));
    expect(() => wrapped.createTransport({ mode: "direct", connectionId: "nope" }, identity)).toThrow(
      MessagingConnectionError,
    );
  });
});

describe("adapterCause", () => {
  it("rebuilds the TypeScript error classes from the Rust error data", () => {
    const rpc = (code: number, data: unknown, message = "m") =>
      adapterCause(new RustBridgeRpcError(code, message, data));
    const telegram = rpc(ADAPTER_FAILED, { kind: "telegram", errorCode: 429, description: "Too Many", retryAfter: 3 });
    expect(telegram).toBeInstanceOf(TelegramCallError);
    expect((telegram as TelegramCallError).code).toBe("telegram_429");
    expect((telegram as TelegramCallError).retryAfter).toBe(3);
    const discord = rpc(ADAPTER_FAILED, {
      kind: "discord",
      op: "createMessage",
      code: "unknown_guild",
      retryAfterMs: null,
    });
    expect(discord).toBeInstanceOf(DiscordApiError);
    expect((discord as DiscordApiError).code).toBe("unknown_guild");
    const slack = rpc(ADAPTER_FAILED, { kind: "slack", method: "chat.postMessage", code: "channel_not_found" });
    expect(slack).toBeInstanceOf(SlackApiError);
    expect((slack as SlackApiError).message).toBe("Slack chat.postMessage failed: channel_not_found");
    const refused = rpc(ADAPTER_FAILED, { kind: "connection", state: "invalid_token" });
    expect(refused).toBeInstanceOf(MessagingConnectionError);
    expect((refused as MessagingConnectionError).state).toBe("invalid_token");
    expect((rpc(ADAPTER_FAILED, { kind: "other", message: "file_too_large" }) as Error).message).toBe("file_too_large");
    const vault = rpc(DIRECT_FAILED, { code: "secret_storage_unavailable" });
    expect((vault as MessagingConnectionError).state).toBe("secret_storage_unavailable");
    const offline = new RustBridgeUnavailableError("down");
    expect(adapterCause(offline)).toBe(offline);
  });
});

describe("messagingDirect", () => {
  it("names the methods and turns a refusal into DirectModeError", async () => {
    const fake = fakeBridge({
      "messaging:direct.probe": () => ({ botUserId: "77", places: [] }),
      "messaging:direct.save": () => {
        throw new RustBridgeRpcError(DIRECT_FAILED, "Slack needs the app-level token", { code: "missing_app_token" });
      },
      "messaging:direct.forget": () => true,
      "messaging:direct.state": () => ({ c1: "saved" }),
      "messaging:direct.check": () => null,
    });
    const port = messagingDirect(fake.bridge);
    await port.check("telegram", { botToken: "1:x" });
    expect(await port.probe("discord", { botToken: "t" }, "1")).toEqual({ botUserId: "77", places: [] });
    const refused = await port.save("c1", "slack", { botToken: "xoxb-1" }).catch((error: unknown) => error);
    expect(refused).toBeInstanceOf(DirectModeError);
    expect((refused as DirectModeError).code).toBe("missing_app_token");
    expect(await port.forget("c1")).toBe(true);
    expect(await port.state(["c1"])).toEqual({ c1: "saved" });
    expect(fake.calls).toEqual([
      ["messaging:direct.check", { platform: "telegram", botToken: "1:x" }],
      ["messaging:direct.probe", { platform: "discord", botToken: "t", place: "1" }],
      ["messaging:direct.save", { connectionId: "c1", platform: "slack", botToken: "xoxb-1" }],
      ["messaging:direct.forget", { connectionId: "c1" }],
      ["messaging:direct.state", { connectionIds: ["c1"] }],
    ]);
  });
});

describe("rustMessagingDirectForApp", () => {
  it("is off unless both the messaging flag and the core flag are set", () => {
    const get = () => undefined;
    expect(rustMessagingDirectForApp(get, {})).toBeNull();
    expect(rustMessagingDirectForApp(get, { CODEBOT_RUST_MESSAGING: "1" })).toBeNull();
    expect(rustMessagingDirectForApp(get, { CODEBOT_RUST_CORE: "1" })).toBeNull();
    const on = rustMessagingDirectForApp(get, { CODEBOT_RUST_MESSAGING: "1", CODEBOT_RUST_CORE: "1" });
    expect(on).not.toBeNull();
    // The service loop of the core comes with the direct port; it runs nothing until the service opens it.
    expect(on?.port.loop.runs("slack", true)).toBe(false);
    on?.dispose();
  });

  it("waits for the core that starts after the messaging service", async () => {
    const fake = fakeBridge({ "messaging:direct.forget": () => true });
    let client: typeof fake.bridge | undefined;
    const lazy = lazyBridge(() => client as never);
    const pending = lazy.request("messaging:direct.forget", { connectionId: "c" });
    setTimeout(() => {
      fake.bridge.status = "starting";
      client = fake.bridge;
      setTimeout(() => {
        fake.bridge.status = "ready";
      }, 50);
    }, 50);
    expect(await pending).toBe(true);
    const events: unknown[] = [];
    lazy.onEvent((_name, payload) => events.push(payload));
    fake.emit({ handle: 1 });
    expect(events).toEqual([{ handle: 1 }]);
  });
});
