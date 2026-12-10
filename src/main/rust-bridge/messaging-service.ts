// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: calls and replies are JSON from the Rust core (crate codebot-messaging, modules host and service::bridge); tests/service_loop.rs pins their shapes.
// biome-ignore-all lint/plugin: the bridge request method is generic JSON in and out, like RustBridgeClient.request.
import type { MessagingPlatform } from "@codebot/contracts/ipc";
import { createCodeBotLogger } from "@codebot/logging";
import { Cause, Effect, Exit } from "effect";
import type { MessagingOrigin } from "../../backend/mailbox-store";
import type {
  MessagingLoop,
  MessagingLoopFiles,
  MessagingLoopHost,
  MessagingLoopLive,
} from "../../backend/messaging/messaging-loop";
import type { MessagingConnectionRecord, MessagingLink } from "../../backend/messaging/messaging-store";
import type {
  MessagingDiscordMention,
  MessagingSlackMention,
  MessagingTelegramMention,
} from "../../backend/messaging/messaging-threads";
import {
  type ConnectionIdentity,
  MessagingAdapterError,
  type MessagingRelayAccount,
} from "../../backend/messaging/messaging-types";
import type { RustBridgeStatus } from "./client";
import {
  answerFromCore,
  deliveryForCore,
  deliveryFromCore,
  type RustRelayIngress,
  rustRelayIngress,
} from "./messaging-ingress";
import { adapterCause, type DirectBridge, type DirectPlatform, proxyAdapter } from "./messaging-proxy";

/**
 * The loop of the messaging service in the Rust core (CODEBOT_RUST_MESSAGING): `messaging:service.*` requests, and
 * the `messaging:service` events of the core. A `call` event is a port call of the loop (`{callId, port, args}`): the
 * TypeScript side answers it from the threads, agents, credentials and store, with `messaging:service.reply`. A `live`
 * event is the new state of a connection the loop runs (`{connectionId, version, live}`; an older version is dropped).
 * With a relay account the loop also runs the relay connections on its own relay ingress: it asks the account for
 * the tickets (`relay*` ports), hands each delivery to the service (`ingressDeliver`), and its state comes as
 * `ingress` events (`messaging-ingress.ts`).
 */
export const SERVICE_EVENT = "messaging:service";

const logger = createCodeBotLogger("messaging");

type Json = Record<string, unknown>;

function json(value: unknown): Json {
  return value !== null && typeof value === "object" ? (value as Json) : {};
}

function text(args: Json, key: string): string {
  const value = args[key];
  return typeof value === "string" ? value : "";
}

function message(error: unknown): string {
  if (!(error instanceof Error)) return String(error);
  if (error.message) return error.message;
  // A tagged failure (MessagingOperationFailed) tells it in its cause.
  return "cause" in error && error.cause !== undefined ? message(error.cause) : error.name;
}

/** Runs an Effect of the app's side; its failure is the failure itself (not a fiber failure around it). */
async function run<A>(effect: Effect.Effect<A, unknown>): Promise<A> {
  const exit = await Effect.runPromiseExit(effect);
  if (Exit.isSuccess(exit)) return exit.value;
  throw Cause.squash(exit.cause);
}

function relayAccount(host: MessagingLoopHost) {
  if (!host.relay) throw new Error("The relay account is not available.");
  return host.relay;
}

type RelayHost = ReturnType<MessagingRelayAccount["host"]>;

/** What a port call needs besides the app: the core's relay ingress, and where the sign-in it read is kept. */
interface Serving {
  relay: RustRelayIngress;
  readHost: (read: RelayHost) => void;
}

/** The answer of one port call, from the app's side. */
async function answer(
  host: MessagingLoopHost,
  port: string,
  args: Json,
  { relay, readHost }: Serving,
): Promise<unknown> {
  const { threads } = host;
  const { store } = threads;
  switch (port) {
    case "receive":
      return run(threads.receive(args.input as Parameters<typeof threads.receive>[0]));
    case "stopLink":
      return run(threads.stop(text(args, "linkId"), text(args, "authorId")));
    case "mention": {
      const { platform, ...mention } = json(args.mention);
      if (platform === "discord") return run(threads.workflowMention(mention as unknown as MessagingDiscordMention));
      if (platform === "telegram")
        return run(threads.workflowTelegramMention(mention as unknown as MessagingTelegramMention));
      if (platform === "slack") return run(threads.slackWorkflowMention(mention as unknown as MessagingSlackMention));
      throw new Error(`A workflow mention of an unknown platform: ${String(platform)}`);
    }
    case "received":
      return threads.received(text(args, "key"));
    case "isPending":
      return threads.isPending(text(args, "linkId"), text(args, "platformMessageId"));
    case "runningOrigin":
      return threads.runningOrigin(text(args, "linkId"))?.origin ?? null;
    case "teammateRequest":
      return threads.teammateRequest(text(args, "agentId"), text(args, "turnId"));
    case "awaitsTeammate":
      return threads.awaitsTeammate(text(args, "linkId"));
    case "agents":
      return host.agents().map(({ id, name }) => ({ id, name }));
    case "respondToApproval": {
      const decision = args.decision === "accept" ? "accept" : "decline";
      await run(host.respondToApproval({ requestId: args.requestId as string | number, decision }));
      return null;
    }
    case "credentials":
      return host.credentials(text(args, "connectionId"));
    case "setCredentials":
      await run(host.setCredentials(text(args, "connectionId"), args.values as Record<string, string>));
      return null;
    case "unlink":
      await run(host.unlink(args.platform as MessagingPlatform, text(args, "workspaceId")));
      return null;
    case "noteUndelivered":
      threads.noteUndelivered(text(args, "linkId"), text(args, "text"));
      return null;
    case "redactPostTexts":
      return (Array.isArray(args.texts) ? args.texts : []).map((item) => host.redactPostText(String(item)));
    case "redactText":
      return host.redactText(text(args, "text"));
    case "connection":
      return store.connection(text(args, "connectionId"));
    case "updateConnection":
      store.updateConnection(
        text(args, "connectionId"),
        json(args.patch) as Parameters<typeof store.updateConnection>[1],
      );
      return null;
    case "allowedRoles":
      return store.allowedRoles(text(args, "connectionId"));
    case "linkByKey":
      return store.linkByKey(text(args, "connectionId"), text(args, "platformChannelId"), text(args, "threadKey"));
    case "linkForThread":
      return store.linkForThread(text(args, "threadId"));
    case "pings":
      return store.pings(text(args, "connectionId"), text(args, "platformChannelId"), text(args, "threadKey"));
    case "savePings":
      store.savePings(args.input as Parameters<typeof store.savePings>[0]);
      return null;
    case "relayHost": {
      const read = relayAccount(host).host();
      readHost(read);
      return read;
    }
    case "relayTicket":
      return relayAccount(host).ticket(text(args, "hostId"));
    case "relaySlackRoute":
      return relayAccount(host).slackRoute(text(args, "hostId"));
    case "relayDiscordRoute":
      return relayAccount(host).discordRoute(text(args, "hostId"));
    case "relayTelegramRoute":
      return relayAccount(host).telegramRoute(text(args, "hostId"));
    case "relayQueueKey":
      return relayAccount(host).queueKey();
    case "relayOpenQueued":
      return relayAccount(host).openQueued(text(args, "hostId"), text(args, "sealed"));
    case "relayProxy":
      return relayAccount(host).resolveProxy(text(args, "url"));
    case "ingressDeliver":
      return relay.deliver(text(args, "workspaceId"), deliveryFromCore(args.delivery));
    default:
      throw new Error(`The messaging loop asked for an unknown port: ${port}`);
  }
}

/** The direct-mode platforms have proxy adapters; WhatsApp stays in TypeScript until its Rust adapter has one. */
function proxied(platform: MessagingPlatform): platform is DirectPlatform {
  return platform !== "whatsapp";
}

interface Numbered {
  version: number;
  live: MessagingLoopLive | null;
}

export function rustMessagingLoop(bridge: DirectBridge): MessagingLoop {
  let host: MessagingLoopHost | null = null;
  let files: MessagingLoopFiles | null = null;
  let normal = new Set<MessagingPlatform>();
  let direct = new Set<MessagingPlatform>();
  const lives = new Map<string, Numbered>();
  const restartListeners = new Set<() => void>();
  let unsubscribe: Array<() => void> = [];
  const relay = rustRelayIngress((method, params) => bridge.request(method, params ?? {}));
  /** The loop opened with the relay: its ingress is the relay connections' ingress. */
  let relayOn = false;
  /** The sign-in the core's relay ingress read when it last opened its socket. */
  let relayRead: RelayHost | null = null;
  let dropReconnects: (() => void) | null = null;
  const serving: Serving = {
    relay,
    readHost: (read) => {
      relayRead = read;
    },
  };
  let lastStatus: RustBridgeStatus | null = null;
  // The core runs its requests at the same time: the notes of the agents' work go one after another, so the loop
  // sees them in their order (a turn's start before its end, an approval before its answer).
  let notes: Promise<void> = Promise.resolve();

  const request = <T>(method: string, params: Json = {}) => bridge.request<T>(method, params);
  const note = (method: string, params: Json) => {
    notes = notes
      .then(() => request(method, params))
      .then(
        () => undefined,
        (error: unknown) =>
          logger.warn("The Rust messaging loop did not take a call.", { method, error: message(error) }),
      );
  };

  const serve = (payload: Json) => {
    const callId = payload.callId;
    const port = text(payload, "port");
    const current = host;
    const answered = current
      ? answer(current, port, json(payload.args), serving)
      : Promise.reject(new Error("The messaging service is not open."));
    void answered
      .then(
        (value) => ({ callId, value: value ?? null }),
        (error: unknown) => ({ callId, error: message(error) }),
      )
      .then((reply) => request("messaging:service.reply", reply))
      .catch((error: unknown) =>
        logger.warn("A messaging loop answer did not reach the Rust core.", { port, error: message(error) }),
      );
  };

  /** Keeps a numbered state of a connection unless a newer one came first (events and answers cross). */
  const apply = (update: unknown) => {
    const fields = json(update);
    const connectionId = text(fields, "connectionId");
    if (!connectionId || typeof fields.version !== "number") return;
    const known = lives.get(connectionId);
    if (known && known.version >= fields.version) return;
    lives.set(connectionId, { version: fields.version, live: (fields.live ?? null) as MessagingLoopLive | null });
  };

  const statusChanged = (status: RustBridgeStatus) => {
    const previous = lastStatus;
    lastStatus = status;
    if (status === "restarting" || status === "failed") {
      // The core's loop is gone with it: its connections wait for it, like the direct ones.
      for (const [connectionId, known] of lives)
        if (known.live)
          lives.set(connectionId, { ...known, live: { ...known.live, state: "reconnecting", retryAt: null } });
      relay.closed();
      return;
    }
    if (status !== "ready" || previous === null || previous === "ready" || !host || !files) return;
    // The core started again (its versions start again too): open the loop, and the service starts its connections.
    lives.clear();
    void openLoop(files).then((opened) => {
      if (opened) for (const listener of [...restartListeners]) listener();
    });
  };

  const listen = () => {
    if (unsubscribe.length) return;
    unsubscribe = [
      bridge.onEvent((name, payload) => {
        if (name !== SERVICE_EVENT) return;
        const event = json(payload);
        if (event.type === "call") serve(event);
        else if (event.type === "live") apply(event);
        else if (event.type === "ingress") relay.apply(event);
      }),
      bridge.onStatus(statusChanged),
    ];
  };

  /**
   * The app's ingress opened again (at start, and when the host's sign-in changes). The core's relay ingress opens
   * again too when it waits (signed out, no host, unavailable) or read another sign-in than the app has now; a socket
   * that is up or opening for the same sign-in stays (the app's ingress also opens again when its webhook and GitHub
   * routes change, which the core's socket does not carry).
   */
  const appReconnected = () => {
    const account = host?.relay;
    if (!relayOn || !account) return;
    const now = account.host();
    const same = relayRead !== null && relayRead.hostId === now.hostId && relayRead.signedIn === now.signedIn;
    const state = relay.state();
    if (same && (state === "online" || state === "connecting")) return;
    relay.reconnect();
  };

  const openLoop = async (opening: MessagingLoopFiles): Promise<boolean> => {
    try {
      const opened = json(await request("messaging:service.open", { ...opening, relay: Boolean(host?.relay) }));
      const list = (value: unknown) =>
        new Set(
          (Array.isArray(value) ? value : []).filter((item): item is MessagingPlatform => typeof item === "string"),
        );
      normal = list(opened.platforms);
      direct = list(opened.directPlatforms);
      lastStatus = "ready";
      relayOn = opened.relay === true;
      relayRead = null;
      dropReconnects?.();
      dropReconnects = relayOn ? (host?.relay?.onReconnect?.(appReconnected) ?? null) : null;
      if (relayOn) await relay.opened();
      else relay.closed();
      return true;
    } catch (error) {
      logger.warn("The Rust messaging loop did not open. The connections run in TypeScript.", {
        error: message(error),
      });
      return false;
    }
  };

  const loop: MessagingLoop = {
    async open(next, opening) {
      host = next;
      files = opening;
      listen();
      const opened = await openLoop(opening);
      if (!opened) host = null;
      return opened;
    },
    runs: (platform, isDirect) => host !== null && proxied(platform) && (isDirect ? direct : normal).has(platform),
    async start(connectionIds) {
      await request("messaging:service.start", { connectionIds: [...connectionIds] });
    },
    async startConnection(record: MessagingConnectionRecord) {
      apply(await request("messaging:service.startConnection", { record }));
    },
    async stopConnection(connectionId) {
      apply(await request("messaging:service.stopConnection", { connectionId }));
    },
    async connectionsStarted() {
      await request("messaging:service.connectionsStarted");
    },
    reconnectAll: () => note("messaging:service.reconnectAll", {}),
    async stop() {
      try {
        // The loop's work may still ask the app while it ends: the answers go on until the stop is done.
        await request("messaging:service.stop");
      } finally {
        host = null;
        files = null;
        lives.clear();
        relayOn = false;
        relayRead = null;
        dropReconnects?.();
        dropReconnects = null;
        relay.closed();
        for (const drop of unsubscribe.splice(0)) drop();
      }
    },
    live: (connectionId) => lives.get(connectionId)?.live ?? null,
    adapter(connectionId, platform) {
      if (!proxied(platform)) throw new Error("The Rust messaging loop has no WhatsApp adapter.");
      return proxyAdapter(
        platform,
        <T>(op: string, args: Record<string, unknown> = {}) =>
          Effect.tryPromise({
            try: () => request<T>("messaging:service.adapter", { connectionId, op, args }),
            catch: (error) => new MessagingAdapterError({ cause: adapterCause(error) }),
          }),
        () => {
          const identity = lives.get(connectionId)?.live?.identity ?? null;
          return identity
            ? Effect.succeed<ConnectionIdentity>(identity)
            : Effect.fail(new MessagingAdapterError({ cause: new Error("This connection is not connected now.") }));
        },
      );
    },
    activity: (activity) => note("messaging:service.activity", { activity }),
    approval: (approval, executionThreadId) => note("messaging:service.approval", { approval, executionThreadId }),
    approvalResolved: (requestId) => note("messaging:service.approvalResolved", { requestId }),
    places: (connectionId) => request("messaging:service.places", { connectionId }),
    history: (connectionId, placeId, limit, filter) =>
      request("messaging:service.history", { connectionId, placeId, limit, filter }),
    post: (connectionId, target, markdown, files_, embeds) =>
      request("messaging:service.post", { connectionId, target, markdown, files: files_, embeds }),
    send: (platform, connectionId, send) => request("messaging:service.send", { platform, connectionId, send }),
    promptContext: (link: MessagingLink, origin: MessagingOrigin) =>
      request("messaging:service.promptContext", { link, origin }),
    recentMessages: (link, scope, limit, filter) =>
      request("messaging:service.recentMessages", { link, scope, limit, filter }),
    onRestart(listener) {
      restartListeners.add(listener);
      return () => restartListeners.delete(listener);
    },
    ingress: () => (relayOn ? relay : null),
    deliver: async (connectionId, delivery) =>
      answerFromCore(await request("messaging:service.deliver", { connectionId, delivery: deliveryForCore(delivery) })),
  };
  return loop;
}
