// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the fake bridge gives canned JSON and the fake threads implement only what the loop's ports use.
// biome-ignore-all lint/plugin: the fake bridge takes and gives generic JSON, like RustBridgeClient.request.
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import type { MessagingLoopHost } from "../../backend/messaging/messaging-loop";
import { MessagingOperationFailed } from "../../backend/messaging/messaging-service";
import type { MessagingConnectionRecord, MessagingLink } from "../../backend/messaging/messaging-store";
import type { MessagingThreads } from "../../backend/messaging/messaging-threads";
import type {
  IngressDelivery,
  MessagingRelayAccount,
  RelayWebhookDelivery,
} from "../../backend/messaging/messaging-types";
import { SlackApiError } from "../../backend/messaging/slack/slack-web-api";
import { RustBridgeRpcError, type RustBridgeStatus } from "./client";
import { ADAPTER_FAILED, type DirectBridge } from "./messaging-proxy";
import { rustMessagingLoop, SERVICE_EVENT } from "./messaging-service";

type Handler = (params: Record<string, unknown>) => unknown;

const FILES = { downloadsRoot: "/downloads", statusPath: "/data/loop.json", importPath: "/data/ts.json" };

function fakeBridge(handlers: Record<string, Handler> = {}) {
  const events = new Set<(name: string, payload: unknown) => void>();
  const statuses = new Set<(status: RustBridgeStatus) => void>();
  const calls: Array<[string, Record<string, unknown>]> = [];
  const replies: Array<Record<string, unknown>> = [];
  const defaults: Record<string, Handler> = {
    "messaging:service.open": () => ({ platforms: [], directPlatforms: ["slack", "discord", "telegram"] }),
  };
  const bridge: DirectBridge = {
    request: (async (method: string, params?: unknown) => {
      const input = (params ?? {}) as Record<string, unknown>;
      calls.push([method, input]);
      if (method === "messaging:service.reply") {
        replies.push(input);
        return true;
      }
      const handler = handlers[method] ?? defaults[method];
      return handler ? handler(input) : null;
    }) as DirectBridge["request"],
    onEvent: (listener) => {
      events.add(listener);
      return () => events.delete(listener);
    },
    onStatus: (listener) => {
      statuses.add(listener);
      return () => statuses.delete(listener);
    },
  };
  return {
    bridge,
    calls,
    replies,
    listeners: () => events.size + statuses.size,
    emit: (payload: unknown) => {
      for (const listener of [...events]) listener(SERVICE_EVENT, payload);
    },
    status: (status: RustBridgeStatus) => {
      for (const listener of [...statuses]) listener(status);
    },
    methods: () => calls.map(([method]) => method),
  };
}

const link: MessagingLink = {
  linkId: "l1",
  connectionId: "c1",
  agentId: "a1",
  platformChannelId: "C1",
  threadKey: "T1",
  isDirect: false,
  threadId: "thread-1",
  title: "#general",
  historyCursor: null,
  updatedAt: "2026-01-01T00:00:00.000Z",
};

const record: MessagingConnectionRecord = {
  connectionId: "c1",
  platform: "slack",
  workspaceId: "T1",
  workspaceName: "Home",
  enabled: true,
  botUserId: null,
  appId: null,
  orchestratorAgentId: null,
  lastErrorCode: null,
};

const origin = { linkId: "l1", authorId: "U1", authorName: "Ann", platformMessageId: "m1" };

function fakeHost() {
  const store = {
    connection: vi.fn(() => record),
    updateConnection: vi.fn(),
    allowedRoles: vi.fn(() => [{ connectionId: "c1", roleId: "r1", roleName: "dev" }]),
    linkByKey: vi.fn(() => link),
    linkForThread: vi.fn(() => null),
    pings: vi.fn(() => []),
    savePings: vi.fn(),
  };
  const threads = {
    store,
    receive: vi.fn(() => Effect.succeed({ linkId: "l1", queued: false })),
    stop: vi.fn(() => Effect.succeed(true)),
    workflowMention: vi.fn(() => Effect.succeed("started")),
    workflowTelegramMention: vi.fn(() => Effect.succeed("skipped")),
    slackWorkflowMention: vi.fn(() => Effect.succeed("none")),
    received: vi.fn(() => true),
    isPending: vi.fn(() => false),
    runningOrigin: vi.fn(() => ({ turnId: "t1", origin })),
    teammateRequest: vi.fn(() => null),
    awaitsTeammate: vi.fn(() => true),
    noteUndelivered: vi.fn(),
  };
  const host: MessagingLoopHost = {
    threads: threads as unknown as MessagingThreads,
    agents: () => [{ id: "a1", name: "Orchestrator", provider: "codex" } as { id: string; name: string }],
    respondToApproval: vi.fn(() => Effect.void),
    credentials: vi.fn(() => ({ mode: "direct", connectionId: "c1" })),
    setCredentials: vi.fn(() => Effect.void),
    unlink: vi.fn(() => Effect.fail(new Error("The relay is down."))),
    redactPostText: (text) => text.replace("secret", "[hidden]"),
    redactText: (text) => text.replace("secret", "[redacted]"),
  };
  return { host, threads, store };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

async function opened(handlers: Record<string, Handler> = {}) {
  const fake = fakeBridge(handlers);
  const { host, threads, store } = fakeHost();
  const loop = rustMessagingLoop(fake.bridge);
  expect(await loop.open(host, FILES)).toBe(true);
  return { fake, loop, host, threads, store };
}

describe("rustMessagingLoop", () => {
  it("opens the loop with the files and runs the platforms the core has drivers for", async () => {
    const { fake, loop } = await opened();
    // No relay account: the relay connections stay in TypeScript.
    expect(fake.calls[0]).toEqual(["messaging:service.open", { ...FILES, relay: false }]);
    expect(loop.ingress()).toBeNull();
    expect(loop.runs("slack", true)).toBe(true);
    expect(loop.runs("slack", false)).toBe(false);
    expect(loop.runs("whatsapp", true)).toBe(false);
    await loop.stop();
    expect(loop.runs("slack", true)).toBe(false);
    expect(fake.listeners()).toBe(0);
  });

  it("leaves every connection to TypeScript when the loop does not open", async () => {
    const fake = fakeBridge({
      "messaging:service.open": () => {
        throw new Error("The Rust core is not running.");
      },
    });
    const loop = rustMessagingLoop(fake.bridge);
    expect(await loop.open(fakeHost().host, FILES)).toBe(false);
    expect(loop.runs("slack", true)).toBe(false);
    // A call that still comes is refused, not answered from a service that does not run the loop.
    fake.emit({ type: "call", callId: 1, port: "agents", args: {} });
    await settle();
    expect(fake.replies).toEqual([{ callId: 1, error: "The messaging service is not open." }]);
  });

  it("answers the loop's port calls from the threads, agents, credentials and store", async () => {
    const { fake, threads, store, host, loop } = await opened();
    const calls: Array<[string, Record<string, unknown>]> = [
      ["receive", { input: { connectionId: "c1", text: "hi" } }],
      ["stopLink", { linkId: "l1", authorId: "U1" }],
      ["mention", { mention: { platform: "discord", connectionId: "c1", text: "go" } }],
      ["mention", { mention: { platform: "telegram", connectionId: "c1" } }],
      ["mention", { mention: { platform: "slack", connectionId: "c1" } }],
      ["received", { key: "messaging:c1:m1" }],
      ["isPending", { linkId: "l1", platformMessageId: "m1" }],
      ["runningOrigin", { linkId: "l1" }],
      ["teammateRequest", { agentId: "a1", turnId: "t1" }],
      ["awaitsTeammate", { linkId: "l1" }],
      ["agents", {}],
      ["respondToApproval", { requestId: 7, decision: "accept" }],
      ["credentials", { connectionId: "c1" }],
      ["setCredentials", { connectionId: "c1", values: { mode: "direct", connectionId: "c1", appId: "A1" } }],
      ["unlink", { platform: "slack", workspaceId: "T1" }],
      ["noteUndelivered", { linkId: "l1", text: "lost" }],
      ["redactPostTexts", { texts: ["a secret", "plain"] }],
      ["redactText", { text: "the secret" }],
      ["connection", { connectionId: "c1" }],
      ["updateConnection", { connectionId: "c1", patch: { botUserId: "B1", lastErrorCode: null } }],
      ["allowedRoles", { connectionId: "c1" }],
      ["linkByKey", { connectionId: "c1", platformChannelId: "C1", threadKey: "T1" }],
      ["linkForThread", { threadId: "thread-1" }],
      ["pings", { connectionId: "c1", platformChannelId: "C1", threadKey: "T1" }],
      ["savePings", { input: { connectionId: "c1", userIds: ["U2"] } }],
      ["nothing", {}],
    ];
    calls.forEach(([port, args], index) => {
      fake.emit({ type: "call", callId: index + 1, port, args });
    });
    await vi.waitFor(() => expect(fake.replies).toHaveLength(calls.length));
    const byId = new Map(fake.replies.map((reply) => [reply.callId, reply]));
    const answer = (port: string, nth = 0) => {
      const index = calls.findIndex(
        ([name], at) => name === port && calls.slice(0, at).filter(([n]) => n === port).length === nth,
      );
      return byId.get(index + 1);
    };
    expect(answer("receive")).toEqual({ callId: 1, value: { linkId: "l1", queued: false } });
    expect(threads.receive).toHaveBeenCalledWith({ connectionId: "c1", text: "hi" });
    expect(answer("stopLink")?.value).toBe(true);
    expect(threads.stop).toHaveBeenCalledWith("l1", "U1");
    expect(answer("mention", 0)?.value).toBe("started");
    expect(threads.workflowMention).toHaveBeenCalledWith({ connectionId: "c1", text: "go" });
    expect(answer("mention", 1)?.value).toBe("skipped");
    expect(answer("mention", 2)?.value).toBe("none");
    expect(answer("received")?.value).toBe(true);
    expect(answer("isPending")?.value).toBe(false);
    // The loop reads the origin of the running turn.
    expect(answer("runningOrigin")?.value).toEqual(origin);
    expect(answer("teammateRequest")?.value).toBeNull();
    expect(answer("awaitsTeammate")?.value).toBe(true);
    expect(answer("agents")?.value).toEqual([{ id: "a1", name: "Orchestrator" }]);
    expect(answer("respondToApproval")?.value).toBeNull();
    expect(host.respondToApproval).toHaveBeenCalledWith({ requestId: 7, decision: "accept" });
    expect(answer("credentials")?.value).toEqual({ mode: "direct", connectionId: "c1" });
    expect(host.setCredentials).toHaveBeenCalledWith("c1", { mode: "direct", connectionId: "c1", appId: "A1" });
    expect(answer("unlink")).toEqual({ callId: 15, error: "The relay is down." });
    expect(threads.noteUndelivered).toHaveBeenCalledWith("l1", "lost");
    expect(answer("redactPostTexts")?.value).toEqual(["a [hidden]", "plain"]);
    expect(answer("redactText")?.value).toBe("the [redacted]");
    expect(answer("connection")?.value).toEqual(record);
    expect(store.updateConnection).toHaveBeenCalledWith("c1", { botUserId: "B1", lastErrorCode: null });
    expect(answer("allowedRoles")?.value).toEqual([{ connectionId: "c1", roleId: "r1", roleName: "dev" }]);
    expect(answer("linkByKey")?.value).toEqual(link);
    expect(store.linkByKey).toHaveBeenCalledWith("c1", "C1", "T1");
    expect(answer("linkForThread")?.value).toBeNull();
    expect(answer("pings")?.value).toEqual([]);
    expect(store.savePings).toHaveBeenCalledWith({ connectionId: "c1", userIds: ["U2"] });
    expect(answer("nothing")?.error).toBe("The messaging loop asked for an unknown port: nothing");
    await loop.stop();
  });

  it("keeps the newest state of each connection, from events and answers alike", async () => {
    const live = (state: string) => ({ state, retryAt: null, identity: null });
    const { fake, loop } = await opened({
      "messaging:service.startConnection": () => ({ connectionId: "c1", version: 5, live: live("connecting") }),
      "messaging:service.stopConnection": () => ({ connectionId: "c1", version: 9, live: null }),
    });
    // The identify's event comes before the start's answer: the answer is older and stays out.
    fake.emit({ type: "live", connectionId: "c1", version: 6, live: live("connected") });
    await loop.startConnection(record);
    expect(loop.live("c1")?.state).toBe("connected");
    fake.emit({ type: "live", connectionId: "c1", version: 4, live: live("reconnecting") });
    expect(loop.live("c1")?.state).toBe("connected");
    fake.emit({ type: "live", connectionId: "c1", version: 7, live: live("rate_limited") });
    expect(loop.live("c1")?.state).toBe("rate_limited");
    await loop.stopConnection("c1");
    expect(loop.live("c1")).toBeNull();
    fake.emit({ type: "live", connectionId: "c1", version: 8, live: live("connected") });
    expect(loop.live("c1")).toBeNull();
    expect(loop.live("c2")).toBeNull();
    await loop.stop();
  });

  it("sends the agents' work to the loop one call after another", async () => {
    let release: () => void = () => undefined;
    const first = new Promise<null>((resolve) => {
      release = () => resolve(null);
    });
    const { fake, loop } = await opened({
      "messaging:service.activity": () => first,
      "messaging:service.approvalResolved": () => {
        throw new Error("The messaging service is not open.");
      },
    });
    loop.activity({ type: "cancelled", link, origin });
    loop.approval({ requestId: 7 }, "thread-1");
    loop.approvalResolved(7);
    loop.reconnectAll();
    await settle();
    expect(fake.methods().slice(1)).toEqual(["messaging:service.activity"]);
    release();
    await vi.waitFor(() =>
      expect(fake.methods().slice(1)).toEqual([
        "messaging:service.activity",
        "messaging:service.approval",
        "messaging:service.approvalResolved",
        "messaging:service.reconnectAll",
      ]),
    );
    expect(fake.calls[2]?.[1]).toEqual({ approval: { requestId: 7 }, executionThreadId: "thread-1" });
    await loop.stop();
  });

  it("calls the loop's adapter and gives back the platform's errors", async () => {
    const { fake, loop } = await opened({
      "messaging:service.adapter": (params) => {
        if (params.op === "places") return { places: [{ id: "C1", name: "general", kind: "channel" }] };
        throw new RustBridgeRpcError(ADAPTER_FAILED, "not_in_channel", {
          kind: "slack",
          method: "chat.postMessage",
          code: "not_in_channel",
        });
      },
    });
    const adapter = loop.adapter("c1", "slack");
    expect(adapter.platform).toBe("slack");
    expect(await Effect.runPromise(adapter.places())).toEqual({
      places: [{ id: "C1", name: "general", kind: "channel" }],
    });
    expect(fake.calls.at(-1)).toEqual(["messaging:service.adapter", { connectionId: "c1", op: "places", args: {} }]);
    const failed = await Effect.runPromise(
      Effect.flip(adapter.post({ platformChannelId: "C1", replyThreadId: null }, { text: "hi" })),
    );
    expect(failed.cause).toBeInstanceOf(SlackApiError);
    expect((failed.cause as SlackApiError).code).toBe("not_in_channel");
    // The identity is the loop's, once it has one.
    const unknown = await Effect.runPromise(Effect.flip(adapter.identify()));
    expect(String(unknown.cause)).toContain("not connected");
    const identity = { workspaceId: "T1", workspaceName: "Home", botUserId: "B1", appId: "A1", missingScopes: [] };
    fake.emit({ type: "live", connectionId: "c1", version: 3, live: { state: "connected", retryAt: null, identity } });
    expect(await Effect.runPromise(adapter.identify())).toEqual(identity);
    expect(() => loop.adapter("c1", "whatsapp")).toThrow();
    await loop.stop();
  });

  it("shows its connections as reconnecting while the core restarts, then opens the loop again", async () => {
    const { fake, loop } = await opened();
    const restarted = vi.fn();
    loop.onRestart(restarted);
    fake.emit({
      type: "live",
      connectionId: "c1",
      version: 40,
      live: { state: "rate_limited", retryAt: "2026-01-01T00:01:00.000Z", identity: null },
    });
    fake.status("restarting");
    expect(loop.live("c1")).toEqual({ state: "reconnecting", retryAt: null, identity: null });
    fake.status("ready");
    await vi.waitFor(() => expect(restarted).toHaveBeenCalledTimes(1));
    expect(fake.methods().filter((method) => method === "messaging:service.open")).toHaveLength(2);
    // The new core numbers its changes from the start again.
    expect(loop.live("c1")).toBeNull();
    fake.emit({
      type: "live",
      connectionId: "c1",
      version: 1,
      live: { state: "connecting", retryAt: null, identity: null },
    });
    expect(loop.live("c1")?.state).toBe("connecting");
    // A ready after a ready is no restart.
    fake.status("ready");
    await settle();
    expect(restarted).toHaveBeenCalledTimes(1);
    await loop.stop();
  });

  it("passes the outbound and context calls through", async () => {
    const { fake, loop } = await opened({
      "messaging:service.post": () => ({ posted: true, messageId: "m9" }),
      "messaging:service.recentMessages": () => null,
    });
    expect(await loop.post("c1", { platformChannelId: "C1", replyThreadId: null }, "Hi", [], [])).toEqual({
      posted: true,
      messageId: "m9",
    });
    expect(fake.calls.at(-1)).toEqual([
      "messaging:service.post",
      {
        connectionId: "c1",
        target: { platformChannelId: "C1", replyThreadId: null },
        markdown: "Hi",
        files: [],
        embeds: [],
      },
    ]);
    expect(await loop.recentMessages(link, "conversation", 5, {})).toBeNull();
    expect(fake.calls.at(-1)).toEqual([
      "messaging:service.recentMessages",
      { link, scope: "conversation", limit: 5, filter: {} },
    ]);
    await loop.send("telegram", "c1", { action: "post", chatId: "1", text: "x" } as never);
    expect(fake.calls.at(-1)?.[0]).toBe("messaging:service.send");
    await loop.stop();
  });
});

function fakeAccount() {
  const account: MessagingRelayAccount = {
    host: vi.fn(() => ({ hostId: "h1", signedIn: true })),
    ticket: vi.fn(async (hostId: string) => ({
      ticket: `ticket-${hostId}`,
      signalUrl: "wss://signal.example/v1/signal",
    })),
    slackRoute: vi.fn(async () => ({ ticket: "slack-ticket", ids: ["T1"] })),
    discordRoute: vi.fn(async () => "discord-ticket"),
    telegramRoute: vi.fn(async () => null),
    queueKey: vi.fn(async () => "public-key"),
    openQueued: vi.fn(async (_hostId: string, sealed: string) =>
      sealed === "good" ? { type: "slack-delivery", version: 1 } : null,
    ),
    resolveProxy: vi.fn(async () => "PROXY proxy.example:8080; DIRECT"),
    webhookRoute: vi.fn(async () => "webhook-ticket"),
    githubRoute: vi.fn(async () => "github-ticket"),
    deliverWebhook: vi.fn(async (delivery: RelayWebhookDelivery) => ({
      status: delivery.routeId === "forged" ? 401 : 202,
    })),
    deliverGitHub: vi.fn(async () => ({ status: 202 })),
    githubOffline: vi.fn(async () => undefined),
  };
  return account;
}

const ONLINE = {
  state: "online",
  telegram: true,
  slackRoutes: ["T1"],
  telegramRoutes: null,
  discordRoutes: ["G1"],
  webhookReady: true,
  githubReady: false,
};

async function openedWithRelay(handlers: Record<string, Handler> = {}) {
  const fake = fakeBridge({
    "messaging:service.open": () => ({
      platforms: ["slack", "discord", "telegram"],
      directPlatforms: ["slack", "discord", "telegram"],
      relay: true,
    }),
    "messaging:service.ingress": () => ({ version: 2, snapshot: ONLINE }),
    ...handlers,
  });
  const account = fakeAccount();
  const host: MessagingLoopHost = { ...fakeHost().host, relay: account };
  const loop = rustMessagingLoop(fake.bridge);
  expect(await loop.open(host, FILES)).toBe(true);
  return { fake, loop, account };
}

describe("rustMessagingLoop with the relay ingress", () => {
  it("opens the loop with the relay and shows the core's relay ingress", async () => {
    const { fake, loop } = await openedWithRelay();
    expect(fake.calls[0]).toEqual(["messaging:service.open", { ...FILES, relay: true }]);
    expect(loop.runs("slack", false)).toBe(true);
    expect(loop.runs("telegram", false)).toBe(true);
    const ingress = loop.ingress();
    expect(ingress).not.toBeNull();
    expect(ingress?.state()).toBe("online");
    expect(ingress?.telegram.available()).toBe(true);
    const slack = vi.fn();
    ingress?.onLinkedRoutes("slack", slack);
    expect(slack).toHaveBeenCalledWith(new Set(["T1"]));
    // The core's events change it; an older one than the state it read stays out.
    fake.emit({ type: "ingress", change: "state", version: 1, snapshot: { ...ONLINE, state: "connecting" } });
    expect(ingress?.state()).toBe("online");
    fake.emit({ type: "ingress", change: "state", version: 3, snapshot: { ...ONLINE, state: "unavailable" } });
    expect(ingress?.state()).toBe("unavailable");
    await loop.stop();
    expect(loop.ingress()).toBeNull();
    expect(ingress?.state()).toBe("unavailable");
  });

  it("answers the relay account's ports from the app's account", async () => {
    const { fake, account, loop } = await openedWithRelay();
    const calls: Array<[string, Record<string, unknown>]> = [
      ["relayHost", {}],
      ["relayTicket", { hostId: "h1" }],
      ["relaySlackRoute", { hostId: "h1" }],
      ["relayDiscordRoute", { hostId: "h1" }],
      ["relayTelegramRoute", { hostId: "h1" }],
      ["relayQueueKey", {}],
      ["relayOpenQueued", { hostId: "h1", sealed: "good" }],
      ["relayOpenQueued", { hostId: "h1", sealed: "bad" }],
      ["relayProxy", { url: "https://signal.example/v1/signal" }],
      ["relayWebhookRoute", { hostId: "h1" }],
      ["relayGithubRoute", { hostId: "h1" }],
    ];
    calls.forEach(([port, args], index) => {
      fake.emit({ type: "call", callId: index + 1, port, args });
    });
    await vi.waitFor(() => expect(fake.replies).toHaveLength(calls.length));
    const values = new Map(fake.replies.map((reply) => [reply.callId, reply.value]));
    expect([...Array(calls.length).keys()].map((index) => values.get(index + 1))).toEqual([
      { hostId: "h1", signedIn: true },
      { ticket: "ticket-h1", signalUrl: "wss://signal.example/v1/signal" },
      { ticket: "slack-ticket", ids: ["T1"] },
      "discord-ticket",
      null,
      "public-key",
      { type: "slack-delivery", version: 1 },
      null,
      "PROXY proxy.example:8080; DIRECT",
      "webhook-ticket",
      "github-ticket",
    ]);
    expect(account.webhookRoute).toHaveBeenCalledWith("h1");
    expect(account.githubRoute).toHaveBeenCalledWith("h1");
    expect(account.openQueued).toHaveBeenCalledWith("h1", "good");
    expect(account.resolveProxy).toHaveBeenCalledWith("https://signal.example/v1/signal");
    await loop.stop();
  });

  it("hands the relay's webhook and GitHub deliveries to the app's handlers and sends their status back", async () => {
    const { fake, account, loop } = await openedWithRelay();
    const body = Buffer.from('{"event":"build"}');
    const signature = `sha256=${"a".repeat(64)}`;
    const webhook = (routeId: string, extra: Record<string, unknown> = {}) => ({
      routeId,
      deliveryId: "d-1",
      timestamp: "1700000000",
      signature,
      bodyBase64: body.toString("base64"),
      ...extra,
    });
    fake.emit({ type: "call", callId: 1, port: "ingressWebhook", args: { delivery: webhook("route-1") } });
    fake.emit({ type: "call", callId: 2, port: "ingressWebhook", args: { delivery: webhook("forged") } });
    fake.emit({
      type: "call",
      callId: 3,
      port: "ingressWebhook",
      args: { delivery: webhook("route-1", { signature: "v1,c2ln", format: "standard-webhooks" }) },
    });
    fake.emit({
      type: "call",
      callId: 4,
      port: "ingressGithub",
      args: { delivery: { event: "push", deliveryId: "d-g1", bodyBase64: body.toString("base64") } },
    });
    fake.emit({ type: "call", callId: 5, port: "ingressGithubOffline", args: { from: 1000, to: 2000 } });
    await vi.waitFor(() => expect(fake.replies).toHaveLength(5));
    const answers = new Map(fake.replies.map((reply) => [reply.callId, reply.value]));
    expect([1, 2, 3, 4, 5].map((callId) => answers.get(callId))).toEqual([
      { status: 202 },
      { status: 401 },
      { status: 202 },
      { status: 202 },
      null,
    ]);
    const bytes = new Uint8Array(body);
    expect(vi.mocked(account.deliverWebhook).mock.calls.map(([delivery]) => delivery)).toEqual([
      { routeId: "route-1", deliveryId: "d-1", timestamp: "1700000000", signature, body: bytes },
      { routeId: "forged", deliveryId: "d-1", timestamp: "1700000000", signature, body: bytes },
      {
        routeId: "route-1",
        deliveryId: "d-1",
        timestamp: "1700000000",
        signature: "v1,c2ln",
        body: bytes,
        format: "standard-webhooks",
      },
    ]);
    // No format key at all for a generic webhook, as the TypeScript ingress builds it.
    expect("format" in (vi.mocked(account.deliverWebhook).mock.calls[0]?.[0] ?? {})).toBe(false);
    expect(account.deliverGitHub).toHaveBeenCalledWith({ event: "push", deliveryId: "d-g1", body: bytes });
    expect(account.githubOffline).toHaveBeenCalledWith(1000, 2000);
    // A failing handler side: the core hears an error, which it answers the relay with 503.
    vi.mocked(account.deliverGitHub).mockRejectedValueOnce(new Error("The event service is gone."));
    fake.emit({
      type: "call",
      callId: 6,
      port: "ingressGithub",
      args: { delivery: { event: "push", deliveryId: "d-g2", bodyBase64: "" } },
    });
    await vi.waitFor(() => expect(fake.replies).toHaveLength(6));
    expect(fake.replies[5]).toEqual({ callId: 6, error: "The event service is gone." });
    await loop.stop();
  });

  it("refuses the relay ports without a relay account", async () => {
    const { fake, loop } = await opened();
    fake.emit({ type: "call", callId: 1, port: "relayTicket", args: { hostId: "h1" } });
    await vi.waitFor(() => expect(fake.replies).toHaveLength(1));
    expect(fake.replies[0]).toEqual({ callId: 1, error: "The relay account is not available." });
    await loop.stop();
  });

  it("hands the relay's deliveries to the service and sends its answer back", async () => {
    const { fake, loop } = await openedWithRelay();
    const ingress = loop.ingress();
    const slack = {
      platform: "slack",
      kind: "events",
      retryNum: null,
      bodyBase64: Buffer.from("{}").toString("base64"),
      queued: false,
    };
    // No handler yet: the relay hears 503.
    fake.emit({ type: "call", callId: 1, port: "ingressDeliver", args: { workspaceId: "T1", delivery: slack } });
    await vi.waitFor(() => expect(fake.replies).toHaveLength(1));
    expect(fake.replies[0]).toEqual({ callId: 1, value: { status: 503 } });
    const seen: Array<[string, IngressDelivery]> = [];
    ingress?.handle((workspaceId, delivery) => {
      seen.push([workspaceId, delivery]);
      if (delivery.platform === "discord")
        return Effect.fail(new MessagingOperationFailed({ cause: new Error("The store is gone.") }));
      return Effect.succeed({ status: 200, contentType: "application/json", body: "{}" });
    });
    const update = Buffer.from('{"update_id":1}');
    fake.emit({ type: "call", callId: 2, port: "ingressDeliver", args: { workspaceId: "T1", delivery: slack } });
    fake.emit({
      type: "call",
      callId: 3,
      port: "ingressDeliver",
      args: {
        workspaceId: "-100",
        delivery: {
          platform: "telegram",
          botId: "12",
          bodyBase64: update.toString("base64"),
          linked: true,
          queued: true,
        },
      },
    });
    fake.emit({
      type: "call",
      callId: 4,
      port: "ingressDeliver",
      args: { workspaceId: "G1", delivery: { platform: "discord", delivery: { kind: "removed" }, queued: false } },
    });
    await vi.waitFor(() => expect(fake.replies).toHaveLength(4));
    const answers = new Map(fake.replies.map((reply) => [reply.callId, reply.value]));
    expect(answers.get(2)).toEqual({ status: 200, contentType: "application/json", body: "{}" });
    expect(answers.get(3)).toEqual({ status: 200, contentType: "application/json", body: "{}" });
    // A failed delivery is 503, as the TypeScript ingress answers.
    expect(answers.get(4)).toEqual({ status: 503 });
    expect(seen).toEqual([
      [
        "T1",
        { platform: "slack", kind: "events", retryNum: null, body: new Uint8Array(Buffer.from("{}")), queued: false },
      ],
      ["-100", { platform: "telegram", botId: "12", body: new Uint8Array(update), linked: true, queued: true }],
      ["G1", { platform: "discord", delivery: { kind: "removed" }, queued: false }],
    ]);
    await loop.stop();
  });

  it("sends the deliveries of its connections to the core", async () => {
    const { fake, loop } = await openedWithRelay({
      "messaging:service.deliver": () => ({ status: 200, contentType: "application/json", body: '{"ok":true}' }),
    });
    const answer = await loop.deliver("c1", {
      platform: "slack",
      kind: "interactivity",
      retryNum: 1,
      body: new Uint8Array(Buffer.from("payload=1")),
      queued: true,
    });
    expect(answer).toEqual({ status: 200, contentType: "application/json", body: '{"ok":true}' });
    expect(fake.calls.at(-1)).toEqual([
      "messaging:service.deliver",
      {
        connectionId: "c1",
        delivery: {
          platform: "slack",
          kind: "interactivity",
          retryNum: 1,
          bodyBase64: Buffer.from("payload=1").toString("base64"),
          queued: true,
        },
      },
    ]);
    await loop.stop();
  });

  it("takes the app's holds again when the core restarts", async () => {
    let next = 0;
    const { fake, loop } = await openedWithRelay({
      "messaging:service.ingressAcquire": () => ({ holdId: ++next }),
    });
    const ingress = loop.ingress();
    const states = vi.fn();
    ingress?.onState(states);
    const release = ingress?.acquire("telegram");
    await vi.waitFor(() =>
      expect(fake.calls).toContainEqual(["messaging:service.ingressAcquire", { platform: "telegram" }]),
    );
    fake.status("restarting");
    expect(ingress?.state()).toBe("unavailable");
    expect(states).toHaveBeenLastCalledWith("unavailable");
    fake.status("ready");
    await vi.waitFor(() =>
      expect(fake.methods().filter((method) => method === "messaging:service.ingressAcquire")).toHaveLength(2),
    );
    await vi.waitFor(() => expect(ingress?.state()).toBe("online"));
    release?.();
    expect(fake.calls.at(-1)).toEqual(["messaging:service.ingressRelease", { holdId: 2 }]);
    release?.();
    expect(fake.methods().filter((method) => method === "messaging:service.ingressRelease")).toHaveLength(1);
    await loop.stop();
  });
});
