// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the fake core ingress implements only what SignalIngress uses, and the handlers take partial values.
// SignalIngress with the relay ingress of the Rust core (CODEBOT_RUST_MESSAGING): the account half it gives that
// ingress, and how it hands its holds to it (`park`, `attach`, `unpark`) so that this host keeps one socket. The
// signal service is a local `ws` server: no real service is called.
import type { AddressInfo } from "node:net";
import { Effect } from "effect";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type WebSocket, WebSocketServer } from "ws";
import type { IngressState, SharedRelayIngress } from "../backend/messaging/messaging-types";
import { RemoteWorkflowError } from "./remote-service-effects";
import {
  type GitHubIngressDelivery,
  type GitHubIngressHandler,
  SignalIngress,
  type SignalIngressOptions,
  type WebhookIngressDelivery,
} from "./signal-ingress";

function options(overrides: Partial<SignalIngressOptions> = {}): SignalIngressOptions {
  return {
    hostId: () => "h1",
    signedIn: () => true,
    issueTicket: (hostId) =>
      Effect.succeed({ ticket: `ticket-${hostId}`, signalUrl: "wss://signal.example/v1/signal" }),
    issueSlackRoute: () => Effect.succeed({ ticket: "slack-ticket", ids: ["T1"] }),
    issueDiscordRoute: () => Effect.succeed("discord-ticket"),
    issueWebhookRoute: () => Effect.succeed("webhook-ticket"),
    issueGitHubRoute: () => Effect.succeed("github-ticket"),
    ...overrides,
  };
}

const settle = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms));

/** The relay ingress of the core as SignalIngress sees it: what it was asked, and state it can change. */
function fakeCore() {
  let state: IngressState = "connecting";
  const stateListeners = new Set<(state: IngressState) => void>();
  const guildListeners = new Set<(guildIds: ReadonlySet<string>) => void>();
  const linkedListeners = {
    slack: new Set<(ids: ReadonlySet<string> | null) => void>(),
    telegram: new Set<(ids: ReadonlySet<string> | null) => void>(),
  };
  /** The holds taken here, in order (`github@<lostAt>` for GitHub), and the ones released. */
  const taken: string[] = [];
  const released: string[] = [];
  const hold = (name: string) => {
    taken.push(name);
    let done = false;
    return () => {
      if (done) return;
      done = true;
      released.push(name);
    };
  };
  const core: SharedRelayIngress = {
    acquire: (platform) => hold(platform),
    acquireWebhooks: () => hold("webhooks"),
    acquireGitHub: (lostAt) => hold(`github@${lostAt ?? "none"}`),
    webhookReady: vi.fn(() => true),
    githubReady: vi.fn(() => false),
    githubLostSince: vi.fn<() => number | null>(() => null),
    state: () => state,
    onState(listener) {
      stateListeners.add(listener);
      return () => stateListeners.delete(listener);
    },
    handle: vi.fn(),
    telegram: {
      available: vi.fn(() => true),
      call: vi.fn(() => Effect.succeed({ messageId: 5 })) as never,
      download: vi.fn(() => Effect.void),
      upload: vi.fn(() => Effect.succeed(77)),
    },
    reconnect: vi.fn(),
    discord: vi.fn(() => Effect.succeed({ roles: [] })) as never,
    onDiscordRoutes(listener) {
      guildListeners.add(listener);
      return () => guildListeners.delete(listener);
    },
    onLinkedRoutes(platform, listener) {
      linkedListeners[platform].add(listener);
      return () => linkedListeners[platform].delete(listener);
    },
  };
  return {
    core,
    taken,
    released,
    setState(next: IngressState) {
      state = next;
      for (const listener of [...stateListeners]) listener(next);
    },
    guilds(guildIds: string[]) {
      for (const listener of [...guildListeners]) listener(new Set(guildIds));
    },
    linked(platform: "slack" | "telegram", ids: string[] | null) {
      for (const listener of [...linkedListeners[platform]]) listener(ids ? new Set(ids) : null);
    },
    listeners: () =>
      stateListeners.size + guildListeners.size + linkedListeners.slack.size + linkedListeners.telegram.size,
  };
}

/** A local signal service: counts the sockets that open, keeps their frames and how they end. */
async function localSignal() {
  const server = new WebSocketServer({ host: "127.0.0.1", port: 0 });
  await new Promise<void>((resolve) => server.once("listening", () => resolve()));
  const sockets: Array<{ socket: WebSocket; frames: unknown[]; end: number | null }> = [];
  server.on("connection", (socket) => {
    const entry = { socket, frames: [] as unknown[], end: null as number | null };
    sockets.push(entry);
    socket.on("message", (data) => entry.frames.push(JSON.parse(data.toString())));
    socket.on("close", (code) => {
      entry.end = code;
    });
  });
  const url = `ws://127.0.0.1:${(server.address() as AddressInfo).port}/v1/signal`;
  return {
    url,
    sockets,
    close: () =>
      new Promise<void>((resolve) => {
        for (const { socket } of sockets) socket.terminate();
        server.close(() => resolve());
      }),
  };
}

const disposers: Array<() => Promise<void>> = [];
afterEach(async () => {
  for (const dispose of disposers.splice(0).reverse()) await dispose();
});

function ingressWith(overrides: Partial<SignalIngressOptions> = {}) {
  const ingress = new SignalIngress(options(overrides));
  disposers.push(() => Effect.runPromise(ingress.dispose()));
  return ingress;
}

describe("SignalIngress.relayAccount", () => {
  it("answers with the app's account", async () => {
    const account = ingressWith().relayAccount();
    expect(account.host()).toEqual({ hostId: "h1", signedIn: true });
    expect(await account.ticket("h1")).toEqual({ ticket: "ticket-h1", signalUrl: "wss://signal.example/v1/signal" });
    expect(await account.slackRoute("h1")).toEqual({ ticket: "slack-ticket", ids: ["T1"] });
    expect(await account.discordRoute("h1")).toBe("discord-ticket");
    expect(await account.webhookRoute("h1")).toBe("webhook-ticket");
    expect(await account.githubRoute("h1")).toBe("github-ticket");
    // No Telegram route, no queue key and no proxy settings in the options.
    expect(await account.telegramRoute("h1")).toBeNull();
    expect(await account.queueKey()).toBeNull();
    expect(await account.openQueued("h1", "sealed")).toBeNull();
    expect(await account.resolveProxy("https://signal.example/v1/signal")).toBe("DIRECT");
  });

  it("answers null for a Telegram route the account cannot issue now, and fails for the webhook and GitHub ones", async () => {
    const account = ingressWith({
      issueTelegramRoute: () => Effect.die(new Error("not now")),
      issueWebhookRoute: () => Effect.fail(new RemoteWorkflowError({ cause: new Error("no webhooks") })),
      issueGitHubRoute: () => Effect.fail(new RemoteWorkflowError({ cause: new Error("no GitHub") })),
      resolveProxy: () => Effect.succeed("PROXY proxy.example:8080"),
    }).relayAccount();
    expect(await account.telegramRoute("h1")).toBeNull();
    expect(await account.resolveProxy("https://signal.example/v1/signal")).toBe("PROXY proxy.example:8080");
    // The Rust ingress decides, as this one did, whether a missing ticket fails the open or waits for a retry.
    await expect(account.webhookRoute("h1")).rejects.toBeDefined();
    await expect(account.githubRoute("h1")).rejects.toBeDefined();
  });

  it("hands the relay's webhook and GitHub deliveries to the handlers as its own socket did", async () => {
    const ingress = ingressWith();
    const account = ingress.relayAccount();
    const body = new Uint8Array(Buffer.from('{"a":1}'));
    const signature = `sha256=${"a".repeat(64)}`;
    const generic = { routeId: "route-1", deliveryId: "d-1", timestamp: "1700000000", signature, body };
    // No handler: 503, as the socket answered.
    expect(await account.deliverWebhook(generic)).toEqual({ status: 503 });
    expect(await account.deliverGitHub({ event: "push", deliveryId: "d-2", body })).toEqual({ status: 503 });
    await account.githubOffline(1000, 2000);

    const webhooks: WebhookIngressDelivery[] = [];
    ingress.handleWebhooks((delivery) => {
      webhooks.push({ ...delivery });
      return delivery.routeId === "broken" ? Effect.fail(new Error("gone")) : Effect.succeed({ status: 202 });
    });
    expect(await account.deliverWebhook(generic)).toEqual({ status: 202 });
    expect(await account.deliverWebhook({ ...generic, signature: "v1,c2ln", format: "standard-webhooks" })).toEqual({
      status: 202,
    });
    expect(await account.deliverWebhook({ ...generic, routeId: "broken" })).toEqual({ status: 503 });
    expect(webhooks).toHaveLength(3);
    // The handler gets a Buffer, and a format only for Standard Webhooks, as from the socket.
    const [first, standard] = webhooks;
    expect(Buffer.isBuffer(first?.body)).toBe(true);
    expect(first).toEqual({ ...generic, body: Buffer.from(body) });
    expect(first && "format" in first).toBe(false);
    expect(standard?.format).toBe("standard-webhooks");

    const offline = vi.fn(() => Effect.void);
    const delivered: GitHubIngressDelivery[] = [];
    const github: GitHubIngressHandler = {
      deliver: (delivery) => {
        delivered.push({ ...delivery });
        return delivery.event === "issues" ? Effect.fail(new Error("gone")) : Effect.succeed({ status: 202 as const });
      },
      offline,
    };
    ingress.handleGitHub(github);
    expect(await account.deliverGitHub({ event: "push", deliveryId: "d-2", body })).toEqual({ status: 202 });
    expect(await account.deliverGitHub({ event: "issues", deliveryId: "d-3", body })).toEqual({ status: 503 });
    expect(delivered[0]).toEqual({ event: "push", deliveryId: "d-2", body: Buffer.from(body) });
    expect(Buffer.isBuffer(delivered[0]?.body)).toBe(true);
    await account.githubOffline(1000, 2000);
    expect(offline).toHaveBeenCalledWith(1000, 2000);
    expect(offline).toHaveBeenCalledTimes(1);
  });
});

describe("SignalIngress with the relay ingress of the Rust core", () => {
  it("opens no socket while parked, and hands every hold to the core's ingress once attached", async () => {
    const issueTicket = vi.fn(() => Effect.fail(new RemoteWorkflowError({ cause: new Error("not used") })));
    const ingress = ingressWith({ issueTicket });
    ingress.park();
    const states: IngressState[] = [];
    ingress.onState((state) => states.push(state));
    const slack = ingress.acquire("slack");
    const webhooks = ingress.acquireWebhooks();
    const github = ingress.acquireGitHub();
    ingress.reconnect();
    await settle(20);
    expect(issueTicket).not.toHaveBeenCalled();
    expect(ingress.state()).toBe("unavailable");
    expect(ingress.webhookReady()).toBe(false);

    const fake = fakeCore();
    ingress.attach(fake.core);
    expect(fake.taken).toEqual(["slack", "webhooks", "github@none"]);
    expect(ingress.state()).toBe("connecting");
    fake.setState("online");
    expect(states).toEqual(["connecting", "online"]);
    // Routes, guilds and readiness come from the core's ingress.
    const slackRoutes = vi.fn();
    ingress.onLinkedRoutes("slack", slackRoutes);
    fake.linked("slack", ["T1"]);
    expect(slackRoutes).toHaveBeenLastCalledWith(new Set(["T1"]));
    const lateSlack = vi.fn();
    ingress.onLinkedRoutes("slack", lateSlack);
    expect(lateSlack).toHaveBeenCalledWith(new Set(["T1"]));
    const guilds = vi.fn();
    ingress.onDiscordRoutes(guilds);
    fake.guilds(["G1"]);
    expect(guilds).toHaveBeenLastCalledWith(new Set(["G1"]));
    expect(ingress.webhookReady()).toBe(true);
    expect(ingress.githubReady()).toBe(false);
    // Calls and reconnects go there.
    ingress.reconnect();
    expect(fake.core.reconnect).toHaveBeenCalledTimes(1);
    expect(ingress.telegram.available()).toBe(true);
    const sent = await Effect.runPromise(
      ingress.telegram.call("12", "sendMessage", { chat_id: 1, text: "hi" } as never),
    );
    expect(sent).toEqual({ messageId: 5 });
    expect(await Effect.runPromise(ingress.telegram.upload("up", "/files/a.txt"))).toBe(77);
    await Effect.runPromise(ingress.telegram.download("tok", "/downloads/a.bin", 10));
    expect(fake.core.telegram.download).toHaveBeenCalledWith("tok", "/downloads/a.bin", 10);
    const roles = { op: "listRoles", guildId: "G1" } as never;
    expect(await Effect.runPromise(ingress.discord(roles, (value) => value))).toEqual({ roles: [] });
    // Holds taken now go there at once; releases too, once each.
    const telegram = ingress.acquire("telegram");
    expect(fake.taken.at(-1)).toBe("telegram");
    slack();
    slack();
    telegram();
    expect(fake.released).toEqual(["slack", "telegram"]);
    await settle(20);
    expect(issueTicket).not.toHaveBeenCalled();

    // Parked again (the loop stopped): the core's holds are released and its state is not followed.
    ingress.park();
    expect(fake.released).toEqual(["slack", "telegram", "webhooks", "github@none"]);
    expect(fake.listeners()).toBe(0);
    expect(ingress.state()).toBe("unavailable");
    expect(ingress.webhookReady()).toBe(false);
    fake.setState("online");
    expect(ingress.state()).toBe("unavailable");
    // A new core ingress takes the holds that are left.
    const next = fakeCore();
    ingress.attach(next.core);
    expect(next.taken).toEqual(["webhooks", "github@none"]);
    webhooks();
    github();
    expect(next.released).toEqual(["webhooks", "github@none"]);
    await settle(20);
    expect(issueTicket).not.toHaveBeenCalled();
  });

  it("hands the time without GitHub to the next socket", () => {
    const ingress = ingressWith({
      issueTicket: () => Effect.fail(new RemoteWorkflowError({ cause: new Error("not used") })),
    });
    ingress.park();
    const github = ingress.acquireGitHub();
    const first = fakeCore();
    ingress.attach(first.core);
    // The core's route was lost since 1000 when the app lets go of it: the next core ingress hears it.
    vi.mocked(first.core.githubLostSince).mockReturnValue(1000);
    ingress.park();
    const second = fakeCore();
    ingress.attach(second.core);
    expect(second.taken).toEqual(["github@1000"]);
    // It is that ingress's now: a hold taken later does not bring it again.
    const again = ingress.acquireGitHub();
    expect(second.taken).toEqual(["github@1000", "github@none"]);
    again();
    // Without GitHub holds, the time is no one's.
    github();
    vi.mocked(second.core.githubLostSince).mockReturnValue(2000);
    ingress.park();
    const third = fakeCore();
    ingress.attach(third.core);
    const later = ingress.acquireGitHub();
    expect(third.taken).toEqual(["github@none"]);
    later();
  });

  it("closes its own socket when parked, and opens it again when the core's ingress is not there", async () => {
    const signal = await localSignal();
    disposers.push(signal.close);
    const ingress = ingressWith({ issueTicket: () => Effect.succeed({ ticket: "ticket", signalUrl: signal.url }) });
    const webhooks = ingress.acquireWebhooks();
    await vi.waitFor(() => expect(signal.sockets[0]?.frames).toHaveLength(1));
    expect(signal.sockets[0]?.frames[0]).toMatchObject({ type: "hello", webhookRoute: "webhook-ticket" });

    ingress.park();
    await vi.waitFor(() => expect(signal.sockets[0]?.end).toBe(1000));
    expect(ingress.state()).toBe("unavailable");
    const fake = fakeCore();
    ingress.attach(fake.core);
    expect(fake.taken).toEqual(["webhooks"]);
    await settle(100);
    expect(signal.sockets).toHaveLength(1);

    // The loop did not start: the app's ingress opens its own socket again, with its holds.
    ingress.unpark();
    expect(fake.released).toEqual(["webhooks"]);
    await vi.waitFor(() => expect(signal.sockets[1]?.frames).toHaveLength(1));
    expect(signal.sockets[1]?.frames[0]).toMatchObject({ type: "hello", webhookRoute: "webhook-ticket" });
    webhooks();
    await vi.waitFor(() => expect(signal.sockets[1]?.end).toBe(1000));
    // Unparked without holds: no socket.
    ingress.park();
    ingress.unpark();
    await settle(100);
    expect(signal.sockets).toHaveLength(2);
  });

  it("lets go of the core's ingress when disposed", async () => {
    const ingress = new SignalIngress(options());
    ingress.park();
    ingress.acquire("discord");
    ingress.acquireGitHub();
    const fake = fakeCore();
    ingress.attach(fake.core);
    expect(fake.taken).toEqual(["discord", "github@none"]);
    await Effect.runPromise(ingress.dispose());
    expect(fake.released).toEqual(["discord", "github@none"]);
    expect(fake.listeners()).toBe(0);
    // Disposed: nothing attaches or opens any more.
    const next = fakeCore();
    ingress.attach(next.core);
    ingress.unpark();
    expect(next.taken).toEqual([]);
  });
});
