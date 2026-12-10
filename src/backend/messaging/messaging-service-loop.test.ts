// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the fakes implement only what the loop paths of the service use.
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import type { MessagingLoop, MessagingLoopHost, MessagingLoopLive } from "./messaging-loop";
import {
  LOOP_STATUS_FILE,
  type MessagingCredentials,
  type MessagingDirectPort,
  MessagingService,
} from "./messaging-service";
import type { MessagingConnectionRecord, MessagingLink } from "./messaging-store";
import type { MessagingActivity, MessagingOutbound, MessagingThreads } from "./messaging-threads";
import type {
  ConnectionIdentity,
  IngressHandler,
  MessagingAdapter,
  MessagingDriver,
  MessagingIngress,
  MessagingRelayAccount,
  SharedRelayIngress,
  TransportSink,
} from "./messaging-types";

// No file is made there: the service only reads it (and finds none).
const STATUS_PATH = join("/nonexistent", "codebot-messaging-status-v1.json");
const LOOP_STATUS_PATH = join(dirname(STATUS_PATH), LOOP_STATUS_FILE);

const identity: ConnectionIdentity = {
  workspaceId: "1",
  workspaceName: "Home",
  botUserId: "77",
  appId: "77",
  missingScopes: [],
};

function record(connectionId: string, platform: MessagingConnectionRecord["platform"]): MessagingConnectionRecord {
  return {
    connectionId,
    platform,
    workspaceId: `${connectionId}-ws`,
    workspaceName: "Home",
    enabled: true,
    botUserId: null,
    appId: null,
    orchestratorAgentId: null,
    lastErrorCode: null,
  };
}

function link(connectionId: string): MessagingLink {
  return {
    linkId: `link-${connectionId}`,
    connectionId,
    agentId: "a1",
    platformChannelId: "C1",
    threadKey: "T1",
    isDirect: false,
    threadId: `thread-${connectionId}`,
    title: "#C1",
    historyCursor: null,
    updatedAt: "2026-01-01T00:00:00.000Z",
  };
}

/**
 * An ingress that keeps its handler and counts its reconnects. With `account` it is the app's (`SignalIngress`): it
 * also keeps what the service told it about the loop's relay ingress (`park`, `attach`, `unpark`), in order.
 */
function fakeIngress(account?: MessagingRelayAccount) {
  const seen = {
    handler: null as IngressHandler | null,
    reconnects: 0,
    holds: [] as string[],
    modes: [] as Array<string | SharedRelayIngress>,
  };
  const ingress = {
    acquire: (platform: string) => {
      seen.holds.push(platform);
      return () => undefined;
    },
    acquireWebhooks: () => () => undefined,
    acquireGitHub: () => () => undefined,
    webhookReady: () => true,
    githubReady: () => true,
    githubLostSince: () => null,
    state: () => "online",
    onState: () => () => undefined,
    handle: (handler: IngressHandler | null) => {
      seen.handler = handler;
    },
    telegram: { available: () => true },
    reconnect: () => {
      seen.reconnects += 1;
    },
    onDiscordRoutes: () => () => undefined,
    onLinkedRoutes: () => () => undefined,
    ...(account
      ? {
          relayAccount: () => account,
          park: () => void seen.modes.push("park"),
          attach: (core: SharedRelayIngress) => void seen.modes.push(core),
          unpark: () => void seen.modes.push("unpark"),
        }
      : {}),
  } as unknown as SharedRelayIngress;
  return { ingress, seen };
}

function fakeLoop(
  options: {
    opens?: boolean;
    starts?: boolean;
    platforms?: string[];
    directPlatforms?: string[];
    ingress?: SharedRelayIngress;
  } = {},
) {
  const lives = new Map<string, MessagingLoopLive | null>();
  const restart = new Set<() => void>();
  const calls: unknown[][] = [];
  let host: MessagingLoopHost | null = null;
  const loop: MessagingLoop = {
    open: vi.fn(async (next: MessagingLoopHost, files) => {
      calls.push(["open", files]);
      host = next;
      return options.opens ?? true;
    }),
    runs: (platform, direct) =>
      (direct ? (options.directPlatforms ?? ["discord"]) : (options.platforms ?? [])).includes(platform),
    start: vi.fn(async (ids) => {
      calls.push(["start", [...ids]]);
      if (options.starts === false) throw new Error("The loop did not start.");
    }),
    startConnection: vi.fn(async (started: MessagingConnectionRecord) => {
      calls.push(["startConnection", started.connectionId]);
      lives.set(started.connectionId, { state: "connecting", retryAt: null, identity });
    }),
    stopConnection: vi.fn(async (id) => {
      calls.push(["stopConnection", id]);
      lives.set(id, null);
    }),
    connectionsStarted: vi.fn(async () => void calls.push(["connectionsStarted"])),
    reconnectAll: vi.fn(() => void calls.push(["reconnectAll"])),
    stop: vi.fn(async () => void calls.push(["stop"])),
    live: (id) => lives.get(id) ?? null,
    adapter: vi.fn(
      (id) =>
        ({
          platform: "discord",
          roles: () => Effect.succeed([{ id: "r1", name: `role of ${id}` }]),
        }) as unknown as MessagingAdapter,
    ),
    activity: vi.fn((activity: MessagingActivity) => void calls.push(["activity", activity.type])),
    approval: vi.fn((_approval, thread) => void calls.push(["approval", thread])),
    approvalResolved: vi.fn((requestId) => void calls.push(["approvalResolved", requestId])),
    places: vi.fn(async () => ({ places: [{ id: "C1", name: "general", kind: "channel" as const }] })),
    history: vi.fn(async () => ({ error: "not here" })),
    post: vi.fn(async () => ({ posted: true as const, messageId: "m1" })),
    send: vi.fn(async () => ({ posted: true as const })),
    promptContext: vi.fn(async () => ({
      workspaceName: "Home",
      place: "#C1",
      messages: [],
      cursor: null,
      skippedFiles: [],
    })),
    recentMessages: vi.fn(async () => null),
    onRestart: (listener) => {
      restart.add(listener);
      return () => restart.delete(listener);
    },
    ingress: () => options.ingress ?? null,
    deliver: vi.fn(async (connectionId, delivery) => {
      calls.push(["deliver", connectionId, delivery.platform]);
      return { status: 200 as const };
    }),
  };
  return { loop, lives, calls, restart, host: () => host };
}

function setup(
  loopOptions: Parameters<typeof fakeLoop>[0] = {},
  statusPath = STATUS_PATH,
  ingress?: MessagingIngress,
  withLoop = true,
) {
  const records = new Map<string, MessagingConnectionRecord>([
    ["direct-1", record("direct-1", "discord")],
    ["relay-1", record("relay-1", "discord")],
  ]);
  const links = [link("direct-1"), link("relay-1")];
  const store = {
    connections: () => [...records.values()],
    connection: (id: string) => records.get(id) ?? null,
    connectionForWorkspace: (platform: string, workspaceId: string) =>
      [...records.values()].find((found) => found.platform === platform && found.workspaceId === workspaceId) ?? null,
    updateConnection: (id: string, patch: Partial<MessagingConnectionRecord>) => {
      const found = records.get(id);
      if (found) records.set(id, { ...found, ...patch });
    },
    allowedRoles: () => [],
    linkForThread: (threadId: string) => links.find((candidate) => candidate.threadId === threadId) ?? null,
    linkByKey: () => null,
    pings: () => [],
  };
  const values = new Map<string, Record<string, string>>([
    ["direct-1", { mode: "direct", connectionId: "direct-1", guildId: "1" }],
    ["relay-1", { guildId: "2" }],
  ]);
  const credentials: MessagingCredentials = {
    keys: () => [...values.keys()],
    status: (id) => (values.has(id) ? "saved" : "missing"),
    get: (id) => values.get(id) ?? null,
    set: (id, value) => Effect.sync(() => void values.set(id, value)),
    clear: (id) => Effect.sync(() => void values.delete(id)),
    retain: () => Effect.void,
  };
  const sinks: TransportSink[] = [];
  const adapters: string[] = [];
  const driver: MessagingDriver = {
    platform: "discord",
    requiredCredential: "guildId",
    createAdapter: (_values, driverOptions) => {
      adapters.push(driverOptions.connectionId);
      return {
        platform: "discord",
        identify: () => Effect.succeed(identity),
        places: () => Effect.succeed({ places: [] }),
      } as unknown as MessagingAdapter;
    },
    createTransport: () => ({
      start: (sink) => void sinks.push(sink),
      reconnect: () => undefined,
      stop: () => Effect.void,
    }),
  };
  let activityListener: (activity: MessagingActivity) => void = () => undefined;
  let agentListener: (event: unknown) => void = () => undefined;
  let outbound: MessagingOutbound | null = null;
  let context: ((value: MessagingLink, origin: never) => Effect.Effect<unknown, unknown>) | null = null;
  const threads = {
    store,
    history: { forget: vi.fn(), prune: () => [] },
    onActivity: (listener: (activity: MessagingActivity) => void) => {
      activityListener = listener;
      return () => undefined;
    },
    setContextSource: (source: typeof context) => {
      context = source;
    },
    setOwnerPostSource: () => undefined,
    setHistorySource: () => undefined,
    setOutbound: (value: MessagingOutbound | null) => {
      outbound = value;
    },
    teammateRequest: () => null,
  } as unknown as MessagingThreads;
  const fake = fakeLoop(loopOptions);
  const port: MessagingDirectPort = {
    probe: vi.fn(),
    save: vi.fn(async () => undefined),
    forget: vi.fn(async () => true),
    loop: fake.loop,
  } as unknown as MessagingDirectPort;
  const service = new MessagingService({
    threads,
    agents: {
      listAgents: () => [{ id: "a1", name: "Orchestrator" }],
      onEvent: (listener: (event: unknown) => void) => {
        agentListener = listener;
        return () => undefined;
      },
      approvalExecutionThreadId: () => undefined,
    } as never,
    credentials,
    drivers: [driver],
    downloadsRoot: "/downloads",
    statusPath,
    ...(withLoop ? { direct: port } : {}),
    ...(ingress ? { ingress } : {}),
  });
  return {
    service,
    fake,
    adapters,
    sinks,
    activity: (activity: MessagingActivity) => activityListener(activity),
    agentEvent: (event: unknown) => agentListener(event),
    outbound: () => outbound as unknown as MessagingOutbound,
    context: () => context,
  };
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 5));

describe("MessagingService with the Rust loop", () => {
  it("opens the loop and hands it the connections it has drivers for", async () => {
    const { service, fake, adapters } = setup();
    await Effect.runPromise(service.start());
    expect(fake.calls[0]).toEqual([
      "open",
      {
        downloadsRoot: "/downloads",
        statusPath: LOOP_STATUS_PATH,
        importPath: STATUS_PATH,
      },
    ]);
    expect(fake.calls).toContainEqual(["start", ["direct-1"]]);
    expect(fake.calls).toContainEqual(["startConnection", "direct-1"]);
    expect(fake.calls.at(-1)).toEqual(["connectionsStarted"]);
    // The relay connection has no Rust driver: it runs here.
    expect(adapters).toEqual(["relay-1"]);
    await Effect.runPromise(service.stop());
    expect(fake.calls).toContainEqual(["stopConnection", "direct-1"]);
    expect(fake.calls.at(-1)).toEqual(["stop"]);
  });

  it("shows the loop's state of its connections", async () => {
    const { service, fake } = setup();
    await Effect.runPromise(service.start());
    fake.lives.set("direct-1", { state: "rate_limited", retryAt: "2026-01-01T00:01:00.000Z", identity });
    const overview = service.discordOverview();
    const direct = overview.connections.find((connection) => connection.workspaceId === "direct-1-ws");
    expect(direct?.state).toBe("rate_limited");
    expect(direct?.retryAt).toBe("2026-01-01T00:01:00.000Z");
    expect(service.hasLiveConnection()).toBe(true);
    service.resume();
    expect(fake.calls.at(-1)).toEqual(["reconnectAll"]);
    await Effect.runPromise(service.stop());
  });

  it("routes activities, approvals and outbound calls of loop connections to the loop", async () => {
    const harness = setup();
    await Effect.runPromise(harness.service.start());
    const origin = { linkId: "link-direct-1", authorId: "U1", authorName: "Ann", platformMessageId: "p1" };
    harness.activity({
      type: "started",
      link: link("direct-1"),
      turnId: "t1",
      origin,
      followUp: false,
      teammateRequest: false,
    });
    expect(harness.fake.calls).toContainEqual(["activity", "started"]);
    harness.agentEvent({
      type: "approval",
      approval: { requestId: 7, agentId: "a1", threadId: "thread-direct-1", turnId: "t1", kind: "command" },
    });
    expect(harness.fake.calls).toContainEqual(["approval", "thread-direct-1"]);
    harness.agentEvent({ type: "agent-input-resolved", kind: "approval", requestId: 7 });
    expect(harness.fake.calls).toContainEqual(["approvalResolved", 7]);
    const outbound = harness.outbound();
    const posted = await Effect.runPromise(
      outbound.post("direct-1", { platformChannelId: "C1", replyThreadId: null }, "Hi", []),
    );
    expect(posted).toEqual({ posted: true, messageId: "m1" });
    expect(harness.fake.loop.post).toHaveBeenCalledWith(
      "direct-1",
      { platformChannelId: "C1", replyThreadId: null },
      "Hi",
      [],
      [],
    );
    expect(await Effect.runPromise(outbound.places("direct-1"))).toEqual({
      places: [{ id: "C1", name: "general", kind: "channel" }],
    });
    expect(await Effect.runPromise(outbound.history("direct-1", "C1", 5, {}))).toEqual({ error: "not here" });
    expect(
      await Effect.runPromise(outbound.discord("direct-1", { action: "post", channelId: "C1", text: "x" })),
    ).toEqual({ posted: true });
    const source = harness.context();
    expect(await Effect.runPromise(source?.(link("direct-1"), origin as never) as Effect.Effect<unknown>)).toEqual({
      workspaceName: "Home",
      place: "#C1",
      messages: [],
      cursor: null,
      skippedFiles: [],
    });
    // The relay connection stays here: its outbound call does not reach the loop.
    expect(harness.fake.loop.places).toHaveBeenCalledTimes(1);
    await Effect.runPromise(outbound.places("relay-1"));
    expect(harness.fake.loop.places).toHaveBeenCalledTimes(1);
    await Effect.runPromise(harness.service.stop());
  });

  it("turns a failed loop call into the outbound failure", async () => {
    const harness = setup();
    await Effect.runPromise(harness.service.start());
    vi.mocked(harness.fake.loop.post).mockRejectedValueOnce(new Error("The Rust core is not running."));
    const posted = await Effect.runPromise(
      harness.outbound().post("direct-1", { platformChannelId: "C1", replyThreadId: null }, "Hi", []),
    );
    expect(posted).toEqual({ error: "The Rust core is not running.", failure: "unknown" });
    await Effect.runPromise(harness.service.stop());
  });

  it("drops a loop connection that the loop did not start", async () => {
    const harness = setup();
    vi.mocked(harness.fake.loop.startConnection).mockImplementation(async () => undefined);
    await Effect.runPromise(harness.service.start());
    expect(harness.service.hasLiveConnection()).toBe(true);
    const direct = harness.service.discordOverview().connections.find((c) => c.workspaceId === "direct-1-ws");
    // No live connection in either place: the stored state.
    expect(direct?.state).toBe("connecting");
    expect(harness.fake.loop.live("direct-1")).toBeNull();
    await Effect.runPromise(harness.service.stop());
    expect(harness.fake.calls).not.toContainEqual(["stopConnection", "direct-1"]);
  });

  it("starts the loop's connections again after the core restarted", async () => {
    const harness = setup();
    await Effect.runPromise(harness.service.start());
    const before = harness.fake.calls.filter((call) => call[0] === "startConnection").length;
    for (const listener of harness.fake.restart) listener();
    await flush();
    expect(harness.fake.calls.filter((call) => call[0] === "startConnection").length).toBe(before + 1);
    expect(harness.fake.calls.at(-1)).toEqual(["connectionsStarted"]);
    await Effect.runPromise(harness.service.stop());
  });

  it("runs everything here when the loop does not open", async () => {
    const harness = setup({ opens: false });
    await Effect.runPromise(harness.service.start());
    expect(harness.fake.calls).toEqual([
      [
        "open",
        {
          downloadsRoot: "/downloads",
          statusPath: LOOP_STATUS_PATH,
          importPath: STATUS_PATH,
        },
      ],
    ]);
    expect(harness.adapters.sort()).toEqual(["direct-1", "relay-1"]);
    harness.activity({
      type: "started",
      link: link("direct-1"),
      turnId: "t1",
      origin: null,
      followUp: false,
      teammateRequest: false,
    });
    expect(harness.fake.loop.activity).not.toHaveBeenCalled();
    await Effect.runPromise(harness.service.stop());
    expect(harness.fake.loop.stop).not.toHaveBeenCalled();
  });

  it("runs the relay connections on the loop's relay ingress, this host's one socket", async () => {
    const account = { host: () => ({ hostId: "h1", signedIn: true }) } as unknown as MessagingRelayAccount;
    const app = fakeIngress(account);
    const relay = fakeIngress();
    const harness = setup({ platforms: ["discord"], ingress: relay.ingress }, STATUS_PATH, app.ingress);
    // From the start, the app's ingress opens no socket of its own.
    expect(app.seen.modes).toEqual(["park"]);
    await Effect.runPromise(harness.service.start());
    // Once the loop opened, the app's ingress hands its holds (the webhook and GitHub ones too) to the loop's.
    expect(app.seen.modes).toEqual(["park", relay.ingress]);
    expect(harness.fake.calls.map((call) => call[0]).slice(0, 2)).toEqual(["open", "start"]);
    // The loop got the app's relay account, so it runs the relay connection too.
    expect(harness.fake.host()?.relay).toBe(account);
    expect(harness.fake.calls).toContainEqual(["startConnection", "relay-1"]);
    expect(harness.adapters).toEqual([]);
    // The deliveries come from the loop's ingress; the service routes them to the loop's connection.
    expect(app.seen.handler).toBeNull();
    const handler = relay.seen.handler;
    expect(handler).not.toBeNull();
    const delivery = { platform: "discord" as const, delivery: { kind: "removed" as const }, queued: false };
    expect(await Effect.runPromise(handler?.("relay-1-ws", delivery) ?? Effect.die("no handler"))).toEqual({
      status: 200,
    });
    expect(harness.fake.calls).toContainEqual(["deliver", "relay-1", "discord"]);
    expect(harness.fake.loop.deliver).toHaveBeenCalledWith("relay-1", delivery);
    // Unknown workspace: 404, as before.
    expect(await Effect.runPromise(handler?.("other-ws", delivery) ?? Effect.die("no handler"))).toEqual({
      status: 404,
    });
    // New routes, or the computer woke up: one socket, one reconnect (the app's ingress hands it to the loop's).
    harness.service.resume();
    expect(app.seen.reconnects).toBe(1);
    expect(relay.seen.reconnects).toBe(0);
    await Effect.runPromise(harness.service.stop());
    expect(relay.seen.handler).toBeNull();
    // The loop stopped: the app's ingress waits again, without a socket of its own.
    expect(app.seen.modes).toEqual(["park", relay.ingress, "park"]);
    expect(harness.fake.calls.at(-1)).toEqual(["stop"]);
  });

  it("gives the app's ingress its own socket back when the loop's relay ingress is not there", async () => {
    const account = { host: () => ({ hostId: "h1", signedIn: true }) } as unknown as MessagingRelayAccount;
    const relay = fakeIngress();
    // The loop does not open.
    const closed = fakeIngress(account);
    const notOpened = setup({ opens: false, ingress: relay.ingress }, STATUS_PATH, closed.ingress);
    await Effect.runPromise(notOpened.service.start());
    expect(closed.seen.modes).toEqual(["park", "unpark"]);
    expect(notOpened.adapters.sort()).toEqual(["direct-1", "relay-1"]);
    await Effect.runPromise(notOpened.service.stop());
    expect(closed.seen.modes).toEqual(["park", "unpark"]);
    // It opens without the relay.
    const without = fakeIngress(account);
    const noRelay = setup({}, STATUS_PATH, without.ingress);
    await Effect.runPromise(noRelay.service.start());
    expect(without.seen.modes).toEqual(["park", "unpark"]);
    await Effect.runPromise(noRelay.service.stop());
    expect(without.seen.modes).toEqual(["park", "unpark"]);
    // It opens with the relay, and does not start: the app's ingress lets go of the loop's before it closes.
    const failed = fakeIngress(account);
    const notStarted = setup({ starts: false, ingress: relay.ingress }, STATUS_PATH, failed.ingress);
    await Effect.runPromise(notStarted.service.start());
    expect(failed.seen.modes).toEqual(["park", relay.ingress, "unpark"]);
    expect(notStarted.fake.calls.map((call) => call[0])).toEqual(["open", "start", "stop"]);
    expect(notStarted.adapters.sort()).toEqual(["direct-1", "relay-1"]);
    await Effect.runPromise(notStarted.service.stop());
    expect(failed.seen.modes).toEqual(["park", relay.ingress, "unpark"]);
  });

  it("leaves the app's ingress alone without the Rust loop", async () => {
    const account = { host: () => ({ hostId: "h1", signedIn: true }) } as unknown as MessagingRelayAccount;
    const app = fakeIngress(account);
    const harness = setup({}, STATUS_PATH, app.ingress, false);
    await Effect.runPromise(harness.service.start());
    expect(harness.adapters.sort()).toEqual(["direct-1", "relay-1"]);
    harness.service.resume();
    expect(app.seen.reconnects).toBe(1);
    await Effect.runPromise(harness.service.stop());
    expect(app.seen.modes).toEqual([]);
    expect(harness.fake.loop.open).not.toHaveBeenCalled();
  });

  it("keeps the relay connections here when the loop has no relay ingress", async () => {
    const app = fakeIngress({} as MessagingRelayAccount);
    const harness = setup({}, STATUS_PATH, app.ingress);
    await Effect.runPromise(harness.service.start());
    expect(harness.adapters).toEqual(["relay-1"]);
    expect(app.seen.handler).not.toBeNull();
    harness.service.resume();
    expect(app.seen.reconnects).toBe(1);
    await Effect.runPromise(harness.service.stop());
    expect(app.seen.handler).toBeNull();
  });

  it("gives the loop the app's threads, agents, credentials and redaction", async () => {
    const harness = setup();
    await Effect.runPromise(harness.service.start());
    const host = harness.fake.host();
    expect(host?.agents()).toEqual([{ id: "a1", name: "Orchestrator" }]);
    expect(host?.credentials("relay-1")).toEqual({ guildId: "2" });
    await Effect.runPromise(host?.setCredentials("relay-1", { guildId: "3" }) ?? Effect.void);
    expect(host?.credentials("relay-1")).toEqual({ guildId: "3" });
    expect(host?.redactPostText("token xoxb-123456789012-abcdefghijkl")).not.toContain("xoxb-123456789012");
    await Effect.runPromise(harness.service.stop());
  });
  it("hands the status posts of the loop's connections over to the loop, and takes them back without it", async () => {
    const dir = mkdtempSync(join(tmpdir(), "messaging-loop-"));
    try {
      const statusPath = join(dir, "codebot-messaging-status-v1.json");
      const loopPath = join(dir, LOOP_STATUS_FILE);
      const post = (connectionId: string) => ({
        connectionId,
        target: { platformChannelId: "C1", replyThreadId: null },
        messageId: "p1",
        stopToken: null,
      });
      const keys = (path: string) => Object.keys((JSON.parse(readFileSync(path, "utf8")) as { posts: object }).posts);
      writeFileSync(
        statusPath,
        JSON.stringify({ version: 1, posts: { "a:1": post("direct-1"), "b:1": post("relay-1") }, stops: {} }),
      );
      // The loop runs direct-1: it took the post from the file (in Rust), and the file keeps only relay-1's.
      const withLoop = setup({}, statusPath);
      await Effect.runPromise(withLoop.service.start());
      expect(keys(statusPath)).toEqual(["b:1"]);
      await Effect.runPromise(withLoop.service.stop());
      // The flag is off now: this service takes direct-1's post back from the loop's file.
      writeFileSync(loopPath, JSON.stringify({ version: 1, posts: { "a:1": post("direct-1") }, stops: {} }));
      const without = setup({ opens: false }, statusPath);
      await Effect.runPromise(without.service.start());
      expect(keys(statusPath).sort()).toEqual(["a:1", "b:1"]);
      expect(existsSync(loopPath)).toBe(false);
      await Effect.runPromise(without.service.stop());
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
