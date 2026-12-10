// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the fake threads, agents and credentials implement only what the service's start and stop use; frames are JSON from the local signal service.
// biome-ignore-all lint/plugin: the frames of the local signal service are generic JSON; the tests check their shapes.
// One socket per host (CODEBOT_RUST_MESSAGING). The real app pieces: `MessagingService`, the app's `SignalIngress`
// (its webhook and GitHub holds and handlers), and the Rust core's messaging host (the `messaging-probe` binary of
// crate codebot-messaging, the same `messaging:*` methods the core serves) through the real bridge wrapper
// (`rustMessagingLoop`). The signal service is a local `ws` server that counts the sockets, and tells a TypeScript
// client (`ws` offers permessage-deflate) from the Rust one (tungstenite does not). No real service is called.
import { mkdtempSync, rmSync } from "node:fs";
import type { IncomingMessage } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type WebSocket, WebSocketServer } from "ws";
import { type MessagingDirectPort, MessagingService } from "../../backend/messaging/messaging-service";
import type { MessagingThreads } from "../../backend/messaging/messaging-threads";
import { SignalIngress } from "../signal-ingress";
import type { DirectBridge } from "./messaging-proxy";
import { rustMessagingLoop } from "./messaging-service";
import { MessagingProbe, messagingProbeBinary } from "./test-support/messaging-probe";

type Json = Record<string, unknown>;

interface Peer {
  socket: WebSocket;
  /** The client offered permessage-deflate: the `ws` client of the TypeScript ingress. */
  typescript: boolean;
  frames: Json[];
  end: number | null;
  open: boolean;
}

/** The local signal service: every socket, in order, and the most that were open at once. */
async function localSignal() {
  const server = new WebSocketServer({ host: "127.0.0.1", port: 0 });
  await new Promise<void>((resolve) => server.once("listening", () => resolve()));
  const peers: Peer[] = [];
  let maxOpen = 0;
  server.on("connection", (socket, request: IncomingMessage) => {
    const peer: Peer = {
      socket,
      typescript: request.headers["sec-websocket-extensions"] !== undefined,
      frames: [],
      end: null,
      open: true,
    };
    peers.push(peer);
    maxOpen = Math.max(maxOpen, peers.filter((known) => known.open).length);
    socket.on("message", (data) => peer.frames.push(JSON.parse(data.toString())));
    socket.on("close", (code) => {
      peer.open = false;
      peer.end = code;
    });
  });
  const url = `ws://127.0.0.1:${(server.address() as AddressInfo).port}/v1/signal`;
  return {
    url,
    peers,
    maxOpen: () => maxOpen,
    /** The socket that opened as number `index` (from 0), once its hello came. */
    async hello(index: number): Promise<Peer> {
      await vi.waitFor(() => expect(peers[index]?.frames.length).toBeGreaterThan(0), { timeout: 10_000 });
      return peers[index] as Peer;
    },
    send(peer: Peer, frame: Json) {
      peer.socket.send(JSON.stringify(frame));
    },
    close: () =>
      new Promise<void>((resolve) => {
        for (const peer of peers) peer.socket.terminate();
        server.close(() => resolve());
      }),
  };
}

const READY = { type: "ready", version: 1, connectionId: null, resumeToken: "r", iceServers: [], capabilities: [] };

function signalIngress(signalUrl: string) {
  let tickets = 0;
  const ingress = new SignalIngress({
    hostId: () => "h1",
    signedIn: () => true,
    issueTicket: () => Effect.succeed({ ticket: `ticket-${++tickets}`, signalUrl }),
    issueSlackRoute: () => Effect.succeed({ ticket: "slack-ticket", ids: ["T1"] }),
    issueDiscordRoute: () => Effect.succeed("discord-ticket"),
    issueWebhookRoute: () => Effect.succeed("webhook-ticket"),
    issueGitHubRoute: () => Effect.succeed("github-ticket"),
  });
  const webhooks: Json[] = [];
  const github: Json[] = [];
  const offline: Array<[number, number]> = [];
  ingress.handleWebhooks((delivery) => {
    webhooks.push({
      ...delivery,
      body: Buffer.from(delivery.body).toString("utf8"),
      buffer: Buffer.isBuffer(delivery.body),
    });
    return Effect.succeed({ status: delivery.routeId === "forged" ? 401 : 202 });
  });
  ingress.handleGitHub({
    deliver: (delivery) => {
      github.push({ ...delivery, body: Buffer.from(delivery.body).toString("utf8") });
      return Effect.succeed({ status: 202 as const });
    },
    offline: (from, to) => Effect.sync(() => void offline.push([from, to])),
  });
  return { ingress, webhooks, github, offline };
}

/** The real service, with no connections of its own: only the ingress and, with `bridge`, the Rust loop matter. */
function service(ingress: SignalIngress, root: string, bridge?: DirectBridge) {
  const threads = {
    store: { connections: () => [], connection: () => null, linkForThread: () => null, linkByKey: () => null },
    history: { forget: () => undefined, prune: () => [] },
    onActivity: () => () => undefined,
    setContextSource: () => undefined,
    setOwnerPostSource: () => undefined,
    setHistorySource: () => undefined,
    setOutbound: () => undefined,
    teammateRequest: () => null,
  } as unknown as MessagingThreads;
  const direct = bridge
    ? ({
        probe: vi.fn(),
        save: vi.fn(async () => undefined),
        forget: vi.fn(async () => true),
        loop: rustMessagingLoop(bridge),
      } as unknown as MessagingDirectPort)
    : undefined;
  return new MessagingService({
    threads,
    agents: {
      listAgents: () => [],
      onEvent: () => () => undefined,
      approvalExecutionThreadId: () => undefined,
    } as never,
    credentials: {
      keys: () => [],
      status: () => "missing",
      get: () => null,
      set: () => Effect.void,
      clear: () => Effect.void,
      retain: () => Effect.void,
    },
    drivers: [],
    downloadsRoot: join(root, "downloads"),
    statusPath: join(root, "codebot-messaging-status-v1.json"),
    ingress,
    ...(direct ? { direct } : {}),
  });
}

const cleanups: Array<() => Promise<void> | void> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

async function setup() {
  const signal = await localSignal();
  cleanups.push(signal.close);
  const root = mkdtempSync(join(tmpdir(), "codebot-one-socket-"));
  cleanups.push(() => rmSync(root, { recursive: true, force: true }));
  const app = signalIngress(signal.url);
  cleanups.push(() => Effect.runPromise(app.ingress.dispose()));
  return { signal, root, app };
}

const quiet = () => new Promise((resolve) => setTimeout(resolve, 300));

describe.skipIf(!messagingProbeBinary)("one relay socket with CODEBOT_RUST_MESSAGING", () => {
  it("is the Rust core's: it carries the messaging, webhook and GitHub routes, and the TypeScript socket never opens", async () => {
    const { signal, root, app } = await setup();
    const probe = new MessagingProbe(messagingProbeBinary as string);
    cleanups.push(() => probe.stop());
    const messaging = service(app.ingress, root, probe);
    // The app takes its webhook and GitHub holds once the service is there (GitHubRelay, WebhookRelay): no socket
    // opens until the loop's relay ingress has them.
    const webhooks = app.ingress.acquireWebhooks();
    const github = app.ingress.acquireGitHub();
    await quiet();
    expect(signal.peers).toHaveLength(0);
    await Effect.runPromise(messaging.start());

    // The core's socket opens with both route tickets (a first one may end when the second hold reaches the core).
    await vi.waitFor(
      () =>
        expect(signal.peers.at(-1)?.frames[0]).toMatchObject({
          webhookRoute: "webhook-ticket",
          githubRoute: "github-ticket",
        }),
      { timeout: 10_000 },
    );
    let peer = signal.peers.at(-1) as Peer;
    const hello = peer.frames[0] as Json;
    expect(Object.keys(hello)).toEqual([
      "type",
      "version",
      "peer",
      "token",
      "webhookRoute",
      "githubRoute",
      "webhookFormats",
    ]);
    signal.send(peer, READY);
    await vi.waitFor(() => expect(app.ingress.state()).toBe("online"));
    expect(app.ingress.webhookReady()).toBe(false);
    signal.send(peer, { type: "webhook-ready", version: 1 });
    signal.send(peer, { type: "github-ready", version: 1 });
    await vi.waitFor(() => expect([app.ingress.webhookReady(), app.ingress.githubReady()]).toEqual([true, true]));

    // The deliveries reach the app's handlers, in order, as from its own socket; their statuses go back.
    const body = Buffer.from('{"event":"build"}').toString("base64");
    const signature = `sha256=${"a".repeat(64)}`;
    const webhook = (requestId: string, routeId: string, extra: Json = {}) => ({
      type: "webhook-delivery",
      version: 1,
      requestId,
      routeId,
      timestamp: "1700000000",
      deliveryId: `d-${requestId}`,
      signature,
      bodyBase64: body,
      ...extra,
    });
    signal.send(peer, webhook("w1", "route-1"));
    signal.send(peer, webhook("w2", "forged"));
    signal.send(peer, webhook("w3", "route-1", { signature: "v1,c2ln", format: "standard-webhooks" }));
    signal.send(peer, {
      type: "github-delivery",
      version: 1,
      requestId: "g1",
      event: "push",
      deliveryId: "d-g1",
      bodyBase64: body,
    });
    await vi.waitFor(() => expect(peer.frames).toHaveLength(5));
    const results = Object.fromEntries(peer.frames.slice(1).map((frame) => [frame.requestId, frame]));
    expect(results).toEqual({
      w1: { type: "webhook-delivery-result", version: 1, requestId: "w1", status: 202 },
      w2: { type: "webhook-delivery-result", version: 1, requestId: "w2", status: 401 },
      w3: { type: "webhook-delivery-result", version: 1, requestId: "w3", status: 202 },
      g1: { type: "github-delivery-result", version: 1, requestId: "g1", status: 202 },
    });
    const common = { timestamp: "1700000000", body: '{"event":"build"}', buffer: true };
    expect(app.webhooks).toEqual([
      { routeId: "route-1", deliveryId: "d-w1", signature, ...common },
      { routeId: "forged", deliveryId: "d-w2", signature, ...common },
      { routeId: "route-1", deliveryId: "d-w3", signature: "v1,c2ln", format: "standard-webhooks", ...common },
    ]);
    expect(app.github).toEqual([{ event: "push", deliveryId: "d-g1", body: '{"event":"build"}' }]);

    // The relay closes the socket: the core opens the next one, and the app hears how long GitHub was down.
    const before = Date.now();
    const count = signal.peers.length;
    peer.socket.close(1012);
    await vi.waitFor(() => expect(app.ingress.githubReady()).toBe(false));
    peer = await signal.hello(count);
    signal.send(peer, READY);
    signal.send(peer, { type: "github-ready", version: 1 });
    await vi.waitFor(() => expect(app.offline).toHaveLength(1));
    const [[from, to]] = app.offline as [[number, number]];
    expect(before <= from && from <= to && to <= Date.now()).toBe(true);

    // A reconnect of the app (new repositories, a wake): the one socket opens again.
    app.ingress.reconnect();
    await vi.waitFor(() => expect(peer.end).toBe(1000));
    peer = await signal.hello(count + 1);
    expect(peer.frames[0]).toMatchObject({ webhookRoute: "webhook-ticket", githubRoute: "github-ticket" });

    // The app quits: the loop stops, its socket ends, and the app's ingress does not open its own.
    await Effect.runPromise(messaging.stop());
    await vi.waitFor(() => expect(peer.end).toBe(1000));
    await quiet();
    expect(signal.peers).toHaveLength(count + 2);
    expect(signal.peers.every((known) => !known.typescript)).toBe(true);
    expect(signal.maxOpen()).toBe(1);
    expect(app.offline).toHaveLength(1);
    webhooks();
    github();
    await quiet();
    expect(signal.peers).toHaveLength(count + 2);
  });

  it("is the app's own when the core's loop does not open", async () => {
    const { signal, root, app } = await setup();
    const probe = new MessagingProbe(messagingProbeBinary as string);
    cleanups.push(() => probe.stop());
    // The core is there but refuses to open the loop.
    const refusing: DirectBridge = {
      request: ((method: string, params?: unknown) =>
        method === "messaging:service.open"
          ? Promise.reject(new Error("The loop does not open."))
          : probe.request(method, params)) as DirectBridge["request"],
      onEvent: (listener) => probe.onEvent(listener),
      onStatus: (listener) => probe.onStatus(listener),
    };
    const messaging = service(app.ingress, root, refusing);
    const webhooks = app.ingress.acquireWebhooks();
    await quiet();
    expect(signal.peers).toHaveLength(0);
    await Effect.runPromise(messaging.start());
    const peer = await signal.hello(0);
    expect(peer.typescript).toBe(true);
    expect(peer.frames[0]).toMatchObject({ type: "hello", webhookRoute: "webhook-ticket" });
    signal.send(peer, READY);
    signal.send(peer, { type: "webhook-ready", version: 1 });
    await vi.waitFor(() => expect(app.ingress.webhookReady()).toBe(true));
    signal.send(peer, {
      type: "webhook-delivery",
      version: 1,
      requestId: "w1",
      routeId: "route-1",
      timestamp: "1700000000",
      deliveryId: "d-1",
      signature: `sha256=${"b".repeat(64)}`,
      bodyBase64: "",
    });
    await vi.waitFor(() => expect(peer.frames).toHaveLength(2));
    expect(peer.frames[1]).toEqual({ type: "webhook-delivery-result", version: 1, requestId: "w1", status: 202 });
    await Effect.runPromise(messaging.stop());
    webhooks();
    await vi.waitFor(() => expect(peer.end).toBe(1000));
    expect(signal.peers).toHaveLength(1);
    expect(signal.maxOpen()).toBe(1);
  });
});

describe("one relay socket without CODEBOT_RUST_MESSAGING", () => {
  it("is the app's own, as before", async () => {
    const { signal, root, app } = await setup();
    const messaging = service(app.ingress, root);
    const webhooks = app.ingress.acquireWebhooks();
    const github = app.ingress.acquireGitHub();
    // The app's ingress opens its socket for its holds at once, as it always did.
    await vi.waitFor(() => expect(signal.peers.at(-1)?.frames[0]).toMatchObject({ githubRoute: "github-ticket" }), {
      timeout: 10_000,
    });
    await Effect.runPromise(messaging.start());
    const peer = signal.peers.at(-1) as Peer;
    expect(peer.typescript).toBe(true);
    signal.send(peer, READY);
    signal.send(peer, { type: "github-ready", version: 1 });
    await vi.waitFor(() => expect(app.ingress.githubReady()).toBe(true));
    await Effect.runPromise(messaging.stop());
    await quiet();
    // The service's stop leaves the app's socket alone.
    expect(peer.end).toBeNull();
    webhooks();
    github();
    await vi.waitFor(() => expect(peer.end).toBe(1000));
    expect(signal.peers.every((known) => known.typescript)).toBe(true);
    expect(signal.maxOpen()).toBe(1);
  });
});
