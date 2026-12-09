// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust core (crate codebot-messaging, module host); the Rust tests pin their shapes.
// biome-ignore-all lint/plugin: the bridge request method is generic JSON in and out, like RustBridgeClient.request.
import type { MessagingCredentialState } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import {
  type ConnectionIdentity,
  type IngressAnswer,
  type MessagingAdapter,
  MessagingAdapterError,
  MessagingConnectionError,
  type MessagingDriver,
  type MessagingDriverOptions,
  type MessagingTransport,
  type TransportSink,
} from "../../backend/messaging/messaging-types";
import {
  type RequestOptions,
  type RustBridgeClient,
  RustBridgeRpcError,
  type RustBridgeStatus,
  RustBridgeUnavailableError,
  type RustEventListener,
} from "./client";
import { readRustBridgeFlags } from "./flags";
import { rustMessagingEnabled } from "./messaging";
import {
  ADAPTER_FAILED,
  adapterCause,
  DIRECT_FAILED,
  type DirectBridge,
  type DirectPlatform,
  proxyAdapter,
  record,
  UNKNOWN_HANDLE,
} from "./messaging-proxy";
import { rustMessagingLoop } from "./messaging-service";

export type { DirectBridge, DirectPlatform };
export { ADAPTER_FAILED, adapterCause, DIRECT_FAILED, UNKNOWN_HANDLE };

/**
 * Direct mode (CODEBOT_RUST_MESSAGING=1): the user's own Slack, Discord or Telegram bot, with its tokens in the
 * operating system's secret store, run by the Rust core (`codebot_messaging::host`). No relay.
 *
 * The TypeScript `MessagingService` stays the owner of the logic. A direct connection's credentials in its token
 * file hold no secret, only `{ mode: "direct", connectionId, ... }`; `withRustDirect` gives such a connection a
 * proxy adapter and transport whose calls go to `messaging:conn.*` and whose sink gets the `messaging:conn` events.
 */
export const DIRECT_MODE = "direct";

export interface DirectTokens {
  botToken: string;
  /** Slack only: the app-level `xapp-` token for Socket Mode. */
  appToken?: string;
}

export interface DirectPlace {
  id: string;
  name: string;
  kind: string;
}

export interface DirectProbe {
  platform: DirectPlatform;
  botUserId: string;
  botName: string;
  appId: string;
  places: DirectPlace[];
  place?: DirectPlace;
  missingScopes: string[];
  webhookSet?: boolean;
}

export const DIRECT_ERROR_CODES = [
  "invalid_format",
  "missing_app_token",
  "invalid_token",
  "socket_mode_unavailable",
  "not_in_place",
  "rate_limited",
  "unreachable",
  "platform_error",
  "unsupported",
  "secret_storage_unavailable",
] as const;
export type DirectErrorCode = (typeof DIRECT_ERROR_CODES)[number];

/** A refused token or a failed secret store. `code` is for the UI; `message` is English. */
export class DirectModeError extends Error {
  override name = "DirectModeError";
  constructor(
    readonly code: DirectErrorCode,
    message: string,
  ) {
    super(message);
  }
}

export const CONN_EVENT = "messaging:conn";

export function isDirectCredentials(values: Record<string, string> | null | undefined): boolean {
  return values?.mode === DIRECT_MODE;
}

function directError(error: unknown): unknown {
  if (!(error instanceof RustBridgeRpcError) || error.code !== DIRECT_FAILED) return error;
  const code = record(error.data).code;
  return new DirectModeError(
    (DIRECT_ERROR_CODES as readonly unknown[]).includes(code) ? (code as DirectErrorCode) : "platform_error",
    error.message,
  );
}

/** The direct-mode token calls. Errors are `DirectModeError` when the Rust side refused the tokens. */
export function messagingDirect(client: Pick<RustBridgeClient, "request">) {
  const call = async <T>(method: string, params: Record<string, unknown>): Promise<T> => {
    try {
      return (await client.request(method, params)) as T;
    } catch (error) {
      throw directError(error);
    }
  };
  return {
    check: (platform: DirectPlatform, tokens: DirectTokens) =>
      call<null>("messaging:direct.check", { platform, ...tokens }).then(() => undefined),
    probe: (platform: DirectPlatform, tokens: DirectTokens, place?: string) =>
      call<DirectProbe>("messaging:direct.probe", { platform, ...tokens, ...(place ? { place } : {}) }),
    save: (connectionId: string, platform: DirectPlatform, tokens: DirectTokens) =>
      call<null>("messaging:direct.save", { connectionId, platform, ...tokens }).then(() => undefined),
    forget: (connectionId: string) => call<boolean>("messaging:direct.forget", { connectionId }),
    state: (connectionIds: string[]) =>
      call<Record<string, MessagingCredentialState>>("messaging:direct.state", { connectionIds }),
  };
}

export type MessagingDirectPort = ReturnType<typeof messagingDirect>;

interface ConnEvent {
  handle: number;
  connectionId: string;
  type: "state" | "message" | "action" | "renamed" | "placeCreated" | "rateLimited";
  [key: string]: unknown;
}

/** One live direct connection: its Rust handle, and what is needed to open it again after a sidecar restart. */
class RustConnection {
  handle: number | null = null;
  #opening: Promise<number> | null = null;
  sink: TransportSink | null = null;
  identity: ConnectionIdentity | null = null;
  stopped = false;

  constructor(
    readonly bridge: DirectBridge,
    readonly connections: DirectConnections,
    readonly connectionId: string,
    readonly platform: DirectPlatform,
    readonly credentials: Record<string, string>,
    readonly rateLimited: (retryAt: string) => void,
  ) {}

  open(): Promise<number> {
    if (this.handle !== null) return Promise.resolve(this.handle);
    // A stopped connection stays closed: the service makes a new adapter for its next start.
    if (this.stopped)
      return Promise.reject(new RustBridgeRpcError(UNKNOWN_HANDLE, "This messaging connection is closed."));
    this.#opening ??= this.bridge
      .request("messaging:conn.open", {
        connectionId: this.connectionId,
        platform: this.platform,
        credentials: this.credentials,
      })
      .then((value) => {
        const handle = Number(record(value).handle);
        this.handle = handle;
        this.connections.bind(handle, this);
        return handle;
      })
      .finally(() => {
        this.#opening = null;
      });
    return this.#opening;
  }

  /** The sidecar forgot the handle (it restarted): open again, and start again when the transport was running. */
  async reopen(): Promise<number> {
    if (this.handle !== null) this.connections.unbind(this.handle);
    this.handle = null;
    const handle = await this.open();
    if (this.sink && this.identity && !this.stopped)
      await this.bridge.request("messaging:conn.start", { handle, identity: this.identity });
    return handle;
  }

  async request<T>(method: string, params: Record<string, unknown>): Promise<T> {
    const handle = await this.open();
    try {
      return (await this.bridge.request(method, { handle, ...params })) as T;
    } catch (error) {
      if (!(error instanceof RustBridgeRpcError) || error.code !== UNKNOWN_HANDLE || this.stopped) throw error;
      const again = await this.reopen();
      return (await this.bridge.request(method, { handle: again, ...params })) as T;
    }
  }

  effect<T>(method: string, params: Record<string, unknown>): Effect.Effect<T, MessagingAdapterError> {
    return Effect.tryPromise({
      try: () => this.request<T>(method, params),
      catch: (error) => new MessagingAdapterError({ cause: adapterCause(error) }),
    });
  }

  op<T>(op: string, args: Record<string, unknown> = {}): Effect.Effect<T, MessagingAdapterError> {
    return this.effect<T>("messaging:conn.call", { op, args });
  }

  event(event: ConnEvent): void {
    if (event.type === "rateLimited") {
      if (typeof event.retryAt === "string") this.rateLimited(event.retryAt);
      return;
    }
    const sink = this.sink;
    if (!sink || this.stopped) return;
    switch (event.type) {
      case "state":
        sink.state(
          event.state as Parameters<TransportSink["state"]>[0],
          typeof event.retryAt === "string" ? { retryAt: event.retryAt } : undefined,
        );
        return;
      case "message":
        sink.message(event.message as Parameters<TransportSink["message"]>[0]);
        return;
      case "action":
        sink.action(event.action as Parameters<TransportSink["action"]>[0]);
        return;
      case "renamed":
        if (typeof event.workspaceName === "string") sink.renamed?.(event.workspaceName);
        return;
      case "placeCreated":
        if (typeof event.platformChannelId === "string") sink.placeCreated?.(event.platformChannelId);
        return;
      default:
        return;
    }
  }

  adapter(): MessagingAdapter {
    return proxyAdapter(
      this.platform,
      <T>(name: string, args?: Record<string, unknown>) => this.op<T>(name, args),
      () =>
        this.effect<ConnectionIdentity>("messaging:conn.identify", {}).pipe(
          Effect.tap((identity) =>
            Effect.sync(() => {
              this.identity = identity;
            }),
          ),
        ),
    );
  }

  transport(identity: ConnectionIdentity): MessagingTransport {
    return {
      start: (sink) => {
        this.sink = sink;
        this.identity = identity;
        void this.request("messaging:conn.start", { identity }).catch((error: unknown) => {
          const cause = adapterCause(error);
          sink.state(cause instanceof MessagingConnectionError ? cause.state : "reconnecting");
        });
      },
      reconnect: () => {
        void this.request("messaging:conn.reconnect", {}).catch(() => undefined);
      },
      stop: () =>
        Effect.promise(async () => {
          this.stopped = true;
          this.sink = null;
          const handle = this.handle;
          this.handle = null;
          if (handle === null) return;
          this.connections.unbind(handle);
          await this.bridge.request("messaging:conn.close", { handle }).catch(() => undefined);
        }),
      deliver: (): Effect.Effect<IngressAnswer> => Effect.succeed({ status: 404 }),
    };
  }
}

/** The live direct connections of one bridge, and the one event listener that feeds them. */
export class DirectConnections {
  readonly #byHandle = new Map<number, RustConnection>();
  readonly #byConnection = new Map<string, RustConnection>();
  readonly #unsubscribe: Array<() => void>;
  #lastStatus: RustBridgeStatus | null = null;

  constructor(readonly bridge: DirectBridge) {
    this.#unsubscribe = [
      bridge.onEvent((name, payload) => {
        if (name !== CONN_EVENT) return;
        const event = record(payload) as ConnEvent;
        const connection = this.#byHandle.get(Number(event.handle));
        if (connection?.handle === Number(event.handle)) connection.event(event);
      }),
      bridge.onStatus((status) => this.#status(status)),
    ];
  }

  bind(handle: number, connection: RustConnection): void {
    this.#byHandle.set(handle, connection);
  }

  unbind(handle: number): void {
    this.#byHandle.delete(handle);
  }

  connection(
    connectionId: string,
    platform: DirectPlatform,
    credentials: Record<string, string>,
    rateLimited: (retryAt: string) => void,
  ): RustConnection {
    const previous = this.#byConnection.get(connectionId);
    if (previous && previous.handle !== null) this.unbind(previous.handle);
    const created = new RustConnection(this.bridge, this, connectionId, platform, credentials, rateLimited);
    this.#byConnection.set(connectionId, created);
    return created;
  }

  existing(connectionId: string): RustConnection | undefined {
    return this.#byConnection.get(connectionId);
  }

  #status(status: RustBridgeStatus): void {
    const previous = this.#lastStatus;
    this.#lastStatus = status;
    if (status === "restarting" || status === "failed") {
      for (const connection of this.#byConnection.values())
        if (connection.sink && !connection.stopped) connection.sink.state("reconnecting");
      return;
    }
    if (status !== "ready" || previous === null || previous === "ready") return;
    // The sidecar started again: its handles are gone. Open the running connections again.
    for (const connection of this.#byConnection.values())
      if (connection.sink && !connection.stopped)
        void connection.reopen().catch(() => connection.sink?.state("reconnecting"));
  }

  dispose(): void {
    for (const unsubscribe of this.#unsubscribe.splice(0)) unsubscribe();
    this.#byHandle.clear();
    this.#byConnection.clear();
  }
}

/**
 * The driver of one platform with direct mode added: credentials with `mode: "direct"` get the Rust proxy, all
 * others the given (relay) driver. The direct credentials must hold `connectionId`.
 */
export function withRustDirect(driver: MessagingDriver, connections: DirectConnections): MessagingDriver {
  if (driver.platform === "whatsapp") return driver;
  const platform = driver.platform;
  return {
    platform,
    requiredCredential: driver.requiredCredential,
    createAdapter(credentials: Record<string, string>, options: MessagingDriverOptions): MessagingAdapter {
      if (!isDirectCredentials(credentials)) return driver.createAdapter(credentials, options);
      return connections
        .connection(credentials.connectionId ?? options.connectionId, platform, credentials, options.rateLimited)
        .adapter();
    },
    createTransport(credentials: Record<string, string>, identity: ConnectionIdentity): MessagingTransport {
      if (!isDirectCredentials(credentials)) return driver.createTransport(credentials, identity);
      const connection = credentials.connectionId ? connections.existing(credentials.connectionId) : undefined;
      if (!connection) throw new MessagingConnectionError("error");
      return connection.transport(identity);
    },
  };
}

export interface RustMessagingDirect {
  /** The platform driver with direct mode added (used when the Rust loop does not run). */
  wrap(driver: MessagingDriver): MessagingDriver;
  /** The `direct` option of the messaging service, with the Rust service loop (`loop`). */
  port: MessagingDirectPort & { loop: ReturnType<typeof rustMessagingLoop> };
  dispose(): void;
}

const READY_WAIT_MS = 20_000;
const READY_POLL_MS = 200;

/**
 * The core connection as it will be: the messaging service is built before the core starts, so calls wait (up to
 * 20 s) for it to be ready, and listeners attach when it appears. A call that still finds no core fails like an
 * offline platform; the messaging service then retries the connection by itself.
 */
export function lazyBridge(get: () => RustBridgeClient | undefined): DirectBridge {
  const events = new Set<RustEventListener>();
  const statuses = new Set<(status: RustBridgeStatus) => void>();
  let attached: RustBridgeClient | undefined;
  const attach = (): RustBridgeClient | undefined => {
    const client = get();
    if (client && client !== attached) {
      attached = client;
      client.onEvent((name, payload) => {
        for (const listener of [...events]) listener(name, payload);
      });
      client.onStatus((status) => {
        for (const listener of [...statuses]) listener(status);
      });
    }
    return client;
  };
  const ready = async (): Promise<RustBridgeClient> => {
    const deadline = Date.now() + READY_WAIT_MS;
    for (;;) {
      const client = attach();
      if (client?.status === "ready") return client;
      if (client?.status === "failed" || Date.now() >= deadline)
        throw new RustBridgeUnavailableError("The Rust core is not running.");
      await new Promise((resolve) => setTimeout(resolve, READY_POLL_MS).unref?.());
    }
  };
  return {
    request: async <Result = unknown>(method: string, params?: unknown, options?: RequestOptions) =>
      (await ready()).request<Result>(method, params, options),
    onEvent: (listener) => {
      events.add(listener);
      attach();
      return () => events.delete(listener);
    },
    onStatus: (listener) => {
      statuses.add(listener);
      attach();
      return () => statuses.delete(listener);
    },
  };
}

/**
 * Direct mode for the app: on when CODEBOT_RUST_MESSAGING and CODEBOT_RUST_CORE are set. Otherwise `null`, and the
 * messaging service has no direct mode (the relay connections are unchanged either way).
 */
export function rustMessagingDirectForApp(
  getBridge: () => RustBridgeClient | undefined,
  env: NodeJS.ProcessEnv = process.env,
): RustMessagingDirect | null {
  if (!rustMessagingEnabled(env) || !readRustBridgeFlags(env).enabled) return null;
  const bridge = lazyBridge(getBridge);
  const connections = new DirectConnections(bridge);
  return {
    wrap: (driver) => withRustDirect(driver, connections),
    // The service loop runs the connections the core has drivers for (direct ones today); the rest stay in TS.
    port: { ...messagingDirect(bridge), loop: rustMessagingLoop(bridge) },
    dispose: () => connections.dispose(),
  };
}
