// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: snapshots, answers and deliveries are JSON from the Rust core (crate codebot-messaging, modules host and service::bridge); tests/relay_host.rs pins their shapes.
// biome-ignore-all lint/plugin: the bridge request method is generic JSON in and out, like RustBridgeClient.request.
import type { MessagingPlatform } from "@codebot/contracts/ipc";
import type { DiscordApiRequest, DiscordDelivery } from "@codebot/contracts/signal-protocol/discord-api";
import type {
  TelegramCallMethod,
  TelegramCallParams,
  TelegramCallResult,
} from "@codebot/contracts/signal-protocol/telegram-route";
import { createCodeBotLogger } from "@codebot/logging";
import { Effect } from "effect";
import {
  DiscordApiError,
  type DiscordUploadFile,
  type IngressAnswer,
  type IngressDelivery,
  type IngressHandler,
  type IngressState,
  type LinkedRoutePlatform,
  MessagingAdapterError,
  type RelayGitHubDelivery,
  type RelayWebhookDelivery,
  type SharedRelayIngress,
  TelegramCallError,
  type TelegramGateway,
} from "../../backend/messaging/messaging-types";
import { adapterCause, record } from "./messaging-proxy";

const logger = createCodeBotLogger("messaging");

type Json = Record<string, unknown>;

export type RelayRequest = <T>(method: string, params?: Json) => Promise<T>;

interface Snapshot {
  state: IngressState;
  telegram: boolean;
  slackRoutes: readonly string[] | null;
  telegramRoutes: readonly string[] | null;
  discordRoutes: readonly string[] | null;
  webhookReady: boolean;
  githubReady: boolean;
}

const CLOSED: Snapshot = {
  state: "unavailable",
  telegram: false,
  slackRoutes: null,
  telegramRoutes: null,
  discordRoutes: null,
  webhookReady: false,
  githubReady: false,
};

const STATES: readonly IngressState[] = ["online", "connecting", "signed_out", "no_host", "unavailable"];

function list(value: unknown): readonly string[] | null {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : null;
}

function snapshotOf(value: unknown): Snapshot {
  const fields = record(value);
  const state = STATES.find((known) => known === fields.state) ?? "unavailable";
  return {
    state,
    telegram: fields.telegram === true,
    slackRoutes: list(fields.slackRoutes),
    telegramRoutes: list(fields.telegramRoutes),
    discordRoutes: list(fields.discordRoutes),
    webhookReady: fields.webhookReady === true,
    githubReady: fields.githubReady === true,
  };
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function base64(bytes: Uint8Array): string {
  return Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString("base64");
}

/** A relay delivery from the core (`delivery_json` of `service::bridge`): the body comes in base64. */
export function deliveryFromCore(value: unknown): IngressDelivery {
  const fields = record(value);
  const queued = fields.queued === true;
  const body = () =>
    new Uint8Array(Buffer.from(typeof fields.bodyBase64 === "string" ? fields.bodyBase64 : "", "base64"));
  switch (fields.platform) {
    case "slack":
      return {
        platform: "slack",
        kind: fields.kind === "interactivity" ? "interactivity" : "events",
        retryNum: typeof fields.retryNum === "number" ? fields.retryNum : null,
        body: body(),
        queued,
      };
    case "discord":
      return { platform: "discord", delivery: fields.delivery as DiscordDelivery, queued };
    case "telegram":
      return {
        platform: "telegram",
        botId: typeof fields.botId === "string" ? fields.botId : "",
        body: body(),
        linked: fields.linked === true,
        queued,
      };
    default:
      throw new Error(`A relay delivery of an unknown platform: ${String(fields.platform)}`);
  }
}

/** The JSON of a delivery for the core (`delivery_from_json` of `service::bridge`). */
export function deliveryForCore(delivery: IngressDelivery): Json {
  const queued = delivery.queued === true;
  switch (delivery.platform) {
    case "slack":
      return {
        platform: "slack",
        kind: delivery.kind,
        retryNum: delivery.retryNum,
        bodyBase64: base64(delivery.body),
        queued,
      };
    case "discord":
      return { platform: "discord", delivery: delivery.delivery, queued };
    case "telegram":
      return {
        platform: "telegram",
        botId: delivery.botId,
        bodyBase64: base64(delivery.body),
        linked: delivery.linked,
        queued,
      };
  }
}

function bytes(value: unknown): Uint8Array {
  return new Uint8Array(Buffer.from(typeof value === "string" ? value : "", "base64"));
}

function textOf(value: unknown): string {
  return typeof value === "string" ? value : "";
}

/** A webhook delivery from the core (`webhook_json` of `service::bridge`): the body comes in base64. */
export function webhookFromCore(value: unknown): RelayWebhookDelivery {
  const fields = record(value);
  return {
    routeId: textOf(fields.routeId),
    deliveryId: textOf(fields.deliveryId),
    timestamp: textOf(fields.timestamp),
    signature: textOf(fields.signature),
    body: bytes(fields.bodyBase64),
    ...(typeof fields.format === "string" ? { format: fields.format } : {}),
  };
}

/** A GitHub delivery from the core (`github_json` of `service::bridge`). */
export function githubFromCore(value: unknown): RelayGitHubDelivery {
  const fields = record(value);
  return { event: textOf(fields.event), deliveryId: textOf(fields.deliveryId), body: bytes(fields.bodyBase64) };
}

/** The answer of a delivery from the core (`IngressAnswer`). */
export function answerFromCore(value: unknown): IngressAnswer {
  const fields = record(value);
  const status = typeof fields.status === "number" ? fields.status : 503;
  return {
    status: status as IngressAnswer["status"],
    ...(typeof fields.contentType === "string"
      ? { contentType: fields.contentType as NonNullable<IngressAnswer["contentType"]> }
      : {}),
    ...(typeof fields.body === "string" ? { body: fields.body } : {}),
  };
}

export interface RustRelayIngress extends SharedRelayIngress {
  /** A `{type: "ingress"}` event of the core. */
  apply(event: Json): void;
  /** The loop opened with the relay: its state is read, and the holds are taken again (a new ingress has none). */
  opened(): Promise<void>;
  /** The loop's ingress is gone (the loop stopped, or the core restarts): unavailable until it opens again. */
  closed(): void;
  /** A delivery of the relay for the service (the `ingressDeliver` port of the loop). */
  deliver(workspaceId: string, delivery: IngressDelivery): Promise<IngressAnswer>;
}

/** What a hold holds: a messaging platform's route, or this host's webhook or GitHub routes. */
type HoldKind = MessagingPlatform | "webhooks" | "github";

interface Hold {
  kind: HoldKind;
  id: number | null;
  released: boolean;
}

/**
 * The relay ingress of the Rust core (`crates/messaging/src/relay`, CODEBOT_RUST_MESSAGING) as the app's
 * `MessagingIngress`. When the service loop runs the relay connections, that ingress has this host's one socket: the
 * deliveries of the relay connections, and the app's webhook and GitHub routes (`SignalIngress` attaches to it). The
 * TypeScript service still uses an ingress for its own flows (linking a Telegram chat, the reconnects after a Slack
 * or Discord install, the deliveries it routes). Its state comes with the numbered `ingress` events of the core
 * (`{change, version, snapshot}`); holds, reconnects, Telegram and Discord calls are `messaging:service.ingress*`
 * requests.
 *
 * The TypeScript ingress takes a hold at once (a new route closes the socket and opens it again, so the state leaves
 * `online`, and the webhook and GitHub routes are not ready, before `acquire` returns), and its calls go to the socket
 * that hold opens. Here a hold is a request: until the core answers it (with the state after the hold), an `online`
 * state shows as `connecting`, Telegram is not available and the webhook and GitHub routes are not ready, and the
 * calls, the Discord ones and the reconnects wait for the answers of the holds sent before them (the core runs
 * requests in parallel). A reconnect also closes the socket at once there: until the core answered it (with the
 * state after it), the webhook and GitHub routes are not ready.
 *
 * The time without GitHub events: the core's ingress tells the app's handler how long its GitHub route was down
 * (`ingressGithubOffline`), from the time its socket lost it. A core that restarts forgets that time, and so does one
 * that never had it (the app's own socket lost the route before it handed its holds over): this ingress keeps the
 * time the route went down (from the core's events, or when the core's ingress closes) while GitHub is held, and
 * hands it to the core's ingress with the GitHub holds (`lostAt`), which tells the handler once its route is ready.
 */
export function rustRelayIngress(request: RelayRequest): RustRelayIngress {
  let snapshot = CLOSED;
  /** The number of the newest snapshot taken (-1: none of this ingress yet). */
  let version = -1;
  /** Counts the ingresses of the core: an answer for an older one is dropped. */
  let generation = 0;
  let open = false;
  let handler: IngressHandler | null = null;
  const stateListeners = new Set<(state: IngressState) => void>();
  const discordListeners = new Set<(guildIds: ReadonlySet<string>) => void>();
  const linkedListeners: Record<LinkedRoutePlatform, Set<(ids: ReadonlySet<string> | null) => void>> = {
    slack: new Set(),
    telegram: new Set(),
  };
  const holds = new Set<Hold>();
  /** Holds sent to the core and not answered yet. */
  let pending = 0;
  /** Reconnects sent to the core and not answered yet. */
  let reconnecting = 0;
  /** Settles once the core answered every hold sent so far (each answer settles, a failed one too). */
  let acquired: Promise<void> = Promise.resolve();
  /** The state the listeners heard last. */
  let reported: IngressState = CLOSED.state;
  /** Since when the GitHub route is down while held (ms since the epoch); the core's ingress tells the handler. */
  let githubLostAt: number | null = null;
  const githubHeld = () => [...holds].some((hold) => hold.kind === "github");

  const ids = (value: readonly string[] | null) => (value ? new Set(value) : null);

  /** Tells the state listeners when the state they see changed. */
  const report = () => {
    const next = pending > 0 && snapshot.state === "online" ? "connecting" : snapshot.state;
    if (next === reported) return;
    reported = next;
    for (const listener of [...stateListeners]) listener(next);
  };

  /** Keeps a snapshot and tells the listeners what changed, in the order the TypeScript ingress did. */
  const take = (next: Snapshot, change: string) => {
    if (next.githubReady) githubLostAt = null;
    else if (snapshot.githubReady && githubHeld()) githubLostAt ??= Date.now();
    snapshot = next;
    if (change === "ready") {
      for (const listener of [...linkedListeners.slack]) listener(ids(next.slackRoutes));
      for (const listener of [...linkedListeners.telegram]) listener(ids(next.telegramRoutes));
    }
    if (change === "discordRoutes" && next.discordRoutes) {
      const guilds = new Set(next.discordRoutes);
      for (const listener of [...discordListeners]) listener(guilds);
    }
    report();
  };

  /** A numbered state in an answer of the core (`{version, snapshot}`), kept unless an event brought a newer one. */
  const takeCurrent = (fields: Json, at: number): boolean => {
    if (at !== generation || !open || typeof fields.version !== "number" || fields.version < version) return false;
    version = fields.version;
    take(snapshotOf(fields.snapshot), "snapshot");
    return true;
  };

  const release = (id: number) => {
    void request("messaging:service.ingressRelease", { holdId: id }).catch((error: unknown) =>
      logger.warn("The relay ingress of the Rust core did not release a hold.", { error: errorText(error) }),
    );
  };

  const takeHold = (hold: Hold) => {
    const at = generation;
    hold.id = null;
    pending += 1;
    report();
    const what =
      hold.kind === "github"
        ? { route: "github", ...(githubLostAt === null ? {} : { lostAt: githubLostAt }) }
        : hold.kind === "webhooks"
          ? { route: "webhooks" }
          : { platform: hold.kind };
    const answered = request<unknown>("messaging:service.ingressAcquire", what).then(
      (answer) => {
        if (at !== generation) return;
        pending -= 1;
        const fields = record(answer);
        if (typeof fields.holdId === "number") {
          if (hold.released) release(fields.holdId);
          else hold.id = fields.holdId;
        }
        if (!takeCurrent(fields, at)) report();
      },
      (error: unknown) => {
        if (at === generation) {
          pending -= 1;
          report();
        }
        logger.warn("The relay ingress of the Rust core did not take a hold.", { error: errorText(error) });
      },
    );
    acquired = Promise.all([acquired, answered]).then(() => undefined);
  };

  /** A request after the holds sent before it, so it reaches the socket they open. */
  const afterHolds = async <T>(method: string, params: Json = {}): Promise<T> => {
    await acquired;
    return request<T>(method, params);
  };

  const op = <T>(method: string, params: Json): Effect.Effect<T, MessagingAdapterError> =>
    Effect.tryPromise({
      try: () => afterHolds<T>(method, params),
      catch: (error) => new MessagingAdapterError({ cause: adapterCause(error) }),
    });

  const telegramUnavailable = () =>
    new MessagingAdapterError({ cause: new TelegramCallError(503, "relay_unavailable", null) });

  /** Telegram calls go to the core only while its ingress is open; else they fail as the relay's do. */
  const telegramOp = <T>(method: string, params: Json): Effect.Effect<T, MessagingAdapterError> =>
    Effect.suspend(() => (open ? op<T>(method, params) : Effect.fail(telegramUnavailable())));

  const telegram: TelegramGateway = {
    available: () => open && pending === 0 && snapshot.state === "online" && snapshot.telegram,
    call: <M extends TelegramCallMethod>(botId: string, method: M, params: TelegramCallParams[M]) =>
      telegramOp<TelegramCallResult>("messaging:service.ingressTelegram", { botId, method, params }),
    download: (fileToken, destination, maxBytes) =>
      telegramOp<unknown>("messaging:service.ingressTelegramDownload", { fileToken, destination, maxBytes }).pipe(
        Effect.asVoid,
      ),
    upload: (uploadToken, path) => telegramOp<number>("messaging:service.ingressTelegramUpload", { uploadToken, path }),
  };

  const acquire = (kind: HoldKind) => {
    const hold: Hold = { kind, id: null, released: false };
    holds.add(hold);
    if (open) takeHold(hold);
    return () => {
      if (hold.released) return;
      hold.released = true;
      holds.delete(hold);
      // As the TypeScript ingress: with the last GitHub hold, the time without GitHub is not anyone's any more.
      if (kind === "github" && !githubHeld()) githubLostAt = null;
      if (hold.id !== null) release(hold.id);
    };
  };

  /** The webhook and GitHub routes are ready only on a socket that no hold or reconnect on its way closes. */
  const settled = () => open && pending === 0 && reconnecting === 0;

  const ingress: RustRelayIngress = {
    acquire: (platform) => acquire(platform),
    acquireWebhooks: () => acquire("webhooks"),
    acquireGitHub(lostAt) {
      if (typeof lostAt === "number") githubLostAt = githubLostAt === null ? lostAt : Math.min(githubLostAt, lostAt);
      return acquire("github");
    },
    githubLostSince: () => githubLostAt ?? (snapshot.githubReady && githubHeld() ? Date.now() : null),
    webhookReady: () => settled() && snapshot.webhookReady,
    githubReady: () => settled() && snapshot.githubReady,
    state: () => reported,
    onState(listener) {
      stateListeners.add(listener);
      return () => stateListeners.delete(listener);
    },
    handle(next) {
      handler = next;
    },
    telegram,
    reconnect() {
      if (!open) return;
      const at = generation;
      reconnecting += 1;
      void afterHolds<unknown>("messaging:service.ingressReconnect")
        .then(
          (answer) => {
            if (at === generation) takeCurrent(record(answer), at);
          },
          (error: unknown) =>
            logger.warn("The relay ingress of the Rust core did not reconnect.", { error: errorText(error) }),
        )
        .finally(() => {
          if (at === generation) reconnecting -= 1;
        });
    },
    discord: <A>(apiRequest: DiscordApiRequest, decode: (value: unknown) => A, file?: DiscordUploadFile) =>
      Effect.gen(function* () {
        if (!open)
          return yield* new MessagingAdapterError({ cause: new DiscordApiError(apiRequest.op, "unavailable") });
        const value = yield* op<unknown>("messaging:service.ingressDiscord", {
          request: apiRequest,
          ...(file ? { file: { bytesBase64: base64(file.bytes), mimeType: file.mimeType } } : {}),
        });
        return yield* Effect.try({
          try: () => decode(value),
          catch: () => new MessagingAdapterError({ cause: new DiscordApiError(apiRequest.op, "invalid_answer") }),
        });
      }),
    onDiscordRoutes(listener) {
      discordListeners.add(listener);
      return () => discordListeners.delete(listener);
    },
    onLinkedRoutes(platform, listener) {
      const listeners = linkedListeners[platform];
      listeners.add(listener);
      const current = ids(platform === "slack" ? snapshot.slackRoutes : snapshot.telegramRoutes);
      if (current) listener(current);
      return () => listeners.delete(listener);
    },
    apply(event) {
      if (!open || typeof event.version !== "number" || event.version <= version) return;
      version = event.version;
      take(snapshotOf(event.snapshot), typeof event.change === "string" ? event.change : "");
    },
    async opened() {
      generation += 1;
      const at = generation;
      open = true;
      version = -1;
      pending = 0;
      reconnecting = 0;
      acquired = Promise.resolve();
      for (const hold of holds) takeHold(hold);
      try {
        takeCurrent(record(await request<unknown>("messaging:service.ingress")), at);
      } catch (error) {
        logger.warn("The state of the relay ingress of the Rust core could not be read.", { error: errorText(error) });
      }
    },
    closed() {
      generation += 1;
      open = false;
      version = -1;
      pending = 0;
      reconnecting = 0;
      acquired = Promise.resolve();
      for (const hold of holds) hold.id = null;
      take(CLOSED, "state");
    },
    deliver(workspaceId, delivery) {
      const current = handler;
      if (!current) return Promise.resolve({ status: 503 });
      return Effect.runPromise(
        current(workspaceId, delivery).pipe(Effect.catch(() => Effect.succeed<IngressAnswer>({ status: 503 }))),
      );
    },
  };
  return ingress;
}
