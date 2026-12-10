// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust core (crate codebot-whatsapp, module host); the Rust tests pin their shapes.
// biome-ignore-all lint/plugin: the bridge request method is generic JSON in and out, like RustBridgeClient.request.
import { parseWhatsAppPhoneNumber } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import {
  type ConnectionIdentity,
  type MessageTarget,
  type MessagingAdapter,
  MessagingAdapterError,
  MessagingConnectionError,
  type MessagingDriver,
  type MessagingDriverOptions,
  type MessagingTransport,
  type TransportSink,
} from "../../backend/messaging/messaging-types";
import {
  userJid,
  whatsAppCredentials,
  whatsAppDirectChat,
  whatsAppIdentity,
  whatsAppMention,
} from "../../backend/messaging/whatsapp/whatsapp-number";
import { whatsAppNumberForms } from "../../backend/messaging/whatsapp/whatsapp-senders";
import { type RustBridgeClient, RustBridgeRpcError, type RustBridgeStatus } from "./client";
import { adapterCause, lazyBridge, UNKNOWN_HANDLE } from "./messaging-direct";
import { rustWhatsAppEnabled } from "./whatsapp";
import { RustWhatsAppRuntime } from "./whatsapp-runtime";

/** The transport events of the Rust host (`{handle, connectionId, type, ...}`, as `messaging:conn`). */
export const WHATSAPP_CONN_EVENT = "whatsapp:conn";

function record(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null ? (value as Record<string, unknown>) : {};
}

function closedError(): RustBridgeRpcError {
  return new RustBridgeRpcError(UNKNOWN_HANDLE, "This WhatsApp connection is closed.");
}

function unknownHandle(error: unknown): boolean {
  return error instanceof RustBridgeRpcError && error.code === UNKNOWN_HANDLE;
}

/**
 * One WhatsApp connection run by the Rust core: `LazyWhatsAppAdapter` and `WhatsAppTransport` as proxies. Like the
 * lazy adapter, it makes the adapter on first use, and only while the service still runs this connection
 * (`isCurrent`).
 */
class RustWhatsAppConnection {
  handle: number | null = null;
  #opening: Promise<number> | null = null;
  #created = false;
  sink: TransportSink | null = null;
  /** The identity the transport started with (`null` until it starts). */
  #identity: ConnectionIdentity | null = null;
  /** The handle whose transport was started (once per handle). */
  #startedOn: number | null = null;
  stopped = false;

  constructor(
    readonly connections: RustWhatsAppConnections,
    readonly connectionId: string,
    readonly credentials: Record<string, string>,
    readonly options: MessagingDriverOptions,
  ) {}

  get runtime(): RustWhatsAppRuntime {
    return this.connections.runtime;
  }

  /** The transport was started and not stopped. */
  get running(): boolean {
    return this.sink !== null && !this.stopped;
  }

  open(): Promise<number> {
    if (this.handle !== null) return Promise.resolve(this.handle);
    if (this.stopped) return Promise.reject(closedError());
    this.#opening ??= this.runtime
      .request("whatsapp:conn.open", { connectionId: this.connectionId, credentials: this.credentials })
      .then((value) => {
        const handle = Number(record(value).handle);
        if (this.stopped) {
          // The transport stopped while this opened.
          this.runtime.request("whatsapp:conn.close", { handle }).catch(() => undefined);
          throw closedError();
        }
        this.handle = handle;
        this.connections.bind(handle, this);
        return handle;
      })
      .finally(() => {
        this.#opening = null;
      });
    return this.#opening;
  }

  /** The handles of an earlier core process are gone (and their numbers name nothing in this one). */
  forget(): void {
    this.handle = null;
    this.#startedOn = null;
  }

  /**
   * Opens again when the core no longer knows `stale` (it started again), and starts the transport on the new
   * handle when it runs (a start that fails is reported to the service, not to the caller). Calls that failed with
   * the same handle share the new one.
   */
  async reopen(stale: number | null = null): Promise<number> {
    if (stale !== null && this.handle === stale) {
      this.connections.unbind(stale);
      this.handle = null;
    }
    const handle = await this.open();
    await this.#ensureStarted(handle).catch((error: unknown) => this.report(error));
    return handle;
  }

  /** A transport that could not open or start reads as the state the service shows. */
  report(error: unknown): void {
    const sink = this.sink;
    if (!sink || this.stopped) return;
    const cause = adapterCause(error);
    sink.state(cause instanceof MessagingConnectionError ? cause.state : "reconnecting");
  }

  async request<T>(method: string, params: Record<string, unknown>): Promise<T> {
    const handle = await this.open();
    try {
      return (await this.runtime.request(method, { handle, ...params })) as T;
    } catch (error) {
      if (!unknownHandle(error) || this.stopped) throw error;
      const again = await this.reopen(handle);
      return (await this.runtime.request(method, { handle: again, ...params })) as T;
    }
  }

  /** `#create` of the lazy adapter: the first use fails while the service no longer runs this connection. */
  #create(): Effect.Effect<void, MessagingAdapterError> {
    return Effect.suspend(() => {
      if (!this.#created) {
        if (this.options.isCurrent?.() === false)
          return Effect.fail(new MessagingAdapterError({ cause: new Error("not_connected") }));
        this.#created = true;
      }
      return Effect.void;
    });
  }

  effect<T>(method: string, params: Record<string, unknown>): Effect.Effect<T, MessagingAdapterError> {
    return this.#create().pipe(
      Effect.flatMap(() =>
        Effect.tryPromise({
          try: () => this.request<T>(method, params),
          catch: (error) => new MessagingAdapterError({ cause: adapterCause(error) }),
        }),
      ),
    );
  }

  op<T>(op: string, args: Record<string, unknown> = {}): Effect.Effect<T, MessagingAdapterError> {
    return this.effect<T>("whatsapp:conn.call", { op, args });
  }

  /** `placeId` of `WhatsAppAdapter`: a contact's number as its chat, with the TypeScript rules. */
  placeId(placeId: string): string {
    if (!this.#created) return placeId;
    const [user = "", domain] = placeId.split("@");
    if (domain !== undefined && domain !== "s.whatsapp.net") return placeId;
    const number = parseWhatsAppPhoneNumber(user.split(":")[0]);
    const store = this.runtime.get(whatsAppCredentials(this.credentials).storeId);
    const identity = store ? whatsAppIdentity(store) : null;
    if (!number || !identity) return placeId;
    const rules = this.runtime.policy.rules(identity.number);
    const saved = whatsAppNumberForms(number).find((form) => form === identity.number || rules.contacts.has(form));
    return saved ? userJid(saved) : placeId;
  }

  event(event: Record<string, unknown>): void {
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
      default:
        return;
    }
  }

  adapter(): MessagingAdapter {
    const op = <T>(name: string, args?: Record<string, unknown>) => this.op<T>(name, args);
    return {
      platform: "whatsapp",
      searchesHistory: true,
      identify: () => this.effect<ConnectionIdentity>("whatsapp:conn.identify", {}),
      post: (target, body) => op("post", { target, body }),
      edit: (target, messageId, body) => op("edit", { target, messageId, body }),
      remove: (target, messageId) => op("remove", { target, messageId }),
      postPrivate: (target, userId, text) => op("postPrivate", { target, userId, text }),
      react: (target, messageId, reaction, on) => op("react", { target, messageId, reaction, on }),
      postAnswer: (target, markdown, replaceMessageId) => op("postAnswer", { target, markdown, replaceMessageId }),
      rememberPost: (target: MessageTarget, postId: string, text: string) => {
        if (!this.#created || this.stopped) return;
        this.request("whatsapp:conn.call", { op: "rememberPost", args: { target, postId, text } }).catch(
          () => undefined,
        );
      },
      upload: (target, files) => op("upload", { target, files }),
      postFileWithText: (target, markdown, file) => op("postFileWithText", { target, markdown, file }),
      history: (platformChannelId, threadKey, afterId, beforeId) =>
        op("history", { platformChannelId, threadKey, afterId, beforeId }),
      recent: (platformChannelId, threadKey, limit, filter) =>
        op("recent", { platformChannelId, threadKey, limit, ...(filter ? { filter } : {}) }),
      download: (file, destination, maxBytes) => op("download", { file, destination, maxBytes }),
      authorName: (userId) => op("authorName", { userId }),
      placeName: (platformChannelId) => op("placeName", { platformChannelId }),
      places: () => op("places"),
      placeId: (placeId: string) => this.placeId(placeId),
      directChat: (target: MessageTarget) => whatsAppDirectChat(target.platformChannelId),
      mention: whatsAppMention,
    };
  }

  /** `whatsapp:conn.start` on the handle, once, while the transport runs. */
  async #ensureStarted(handle: number): Promise<void> {
    const identity = this.#identity;
    if (!this.running || !identity || this.#startedOn === handle) return;
    this.#startedOn = handle;
    const history = this.runtime.policy.history(identity.workspaceId);
    try {
      await this.runtime.request("whatsapp:conn.start", {
        handle,
        identity,
        historyConnectionId: history?.connectionId ?? null,
      });
    } catch (error) {
      if (this.#startedOn === handle) this.#startedOn = null;
      throw error;
    }
  }

  /** Opens and starts the transport. */
  async #run(): Promise<void> {
    let handle: number | null = null;
    try {
      handle = await this.open();
      await this.#ensureStarted(handle);
    } catch (error) {
      if (handle !== null && unknownHandle(error) && this.running) {
        await this.reopen(handle).catch((again: unknown) => this.report(again));
        return;
      }
      this.report(error);
    }
  }

  transport(identity: ConnectionIdentity): MessagingTransport {
    return {
      start: (sink) => {
        this.sink = sink;
        this.#identity = identity;
        void this.#run();
      },
      reconnect: () => {
        this.request("whatsapp:conn.reconnect", {}).catch(() => undefined);
      },
      stop: () =>
        Effect.promise(async () => {
          this.stopped = true;
          this.sink = null;
          this.#identity = null;
          const handle = this.handle;
          this.handle = null;
          if (handle === null) return;
          this.connections.unbind(handle);
          await this.runtime.request("whatsapp:conn.close", { handle }).catch(() => undefined);
        }),
    };
  }
}

/** The WhatsApp connections of one runtime, and the one listener of their transport events. */
export class RustWhatsAppConnections {
  readonly #byHandle = new Map<number, RustWhatsAppConnection>();
  readonly #byStore = new Map<string, RustWhatsAppConnection>();
  readonly #unsubscribe: Array<() => void>;

  constructor(readonly runtime: RustWhatsAppRuntime) {
    this.#unsubscribe = [
      runtime.bridge.onEvent((name, payload) => {
        if (name !== WHATSAPP_CONN_EVENT) return;
        const event = record(payload);
        const connection = this.#byHandle.get(Number(event.handle));
        if (connection?.handle === Number(event.handle)) connection.event(event);
      }),
      runtime.bridge.onStatus((status) => this.#status(status)),
    ];
  }

  bind(handle: number, connection: RustWhatsAppConnection): void {
    this.#byHandle.set(handle, connection);
  }

  unbind(handle: number): void {
    this.#byHandle.delete(handle);
  }

  /** A new connection for the service's `createAdapter` (it replaces the one of the same store). */
  connection(
    connectionId: string,
    credentials: Record<string, string>,
    options: MessagingDriverOptions,
  ): RustWhatsAppConnection {
    const storeId = whatsAppCredentials(credentials).storeId;
    const previous = this.#byStore.get(storeId);
    if (previous && previous.handle !== null) this.unbind(previous.handle);
    const created = new RustWhatsAppConnection(this, connectionId, credentials, options);
    this.#byStore.set(storeId, created);
    return created;
  }

  /** The connection whose adapter `createAdapter` made last for these credentials. */
  existing(credentials: Record<string, string>): RustWhatsAppConnection | undefined {
    return this.#byStore.get(whatsAppCredentials(credentials).storeId);
  }

  #status(status: RustBridgeStatus): void {
    if (status === "restarting" || status === "failed")
      for (const connection of this.#byStore.values()) if (connection.running) connection.sink?.state("reconnecting");
    if (status !== "ready") return;
    // A new core process (the first one too): the handles of an earlier one are gone. The running connections open
    // and start again; a start that waited for this process shares the new handle.
    this.#byHandle.clear();
    for (const connection of this.#byStore.values()) {
      connection.forget();
      if (connection.running) connection.reopen().catch((error: unknown) => connection.report(error));
    }
  }

  dispose(): void {
    for (const unsubscribe of this.#unsubscribe.splice(0)) unsubscribe();
    this.#byHandle.clear();
    this.#byStore.clear();
  }
}

/** `whatsAppDriver` with the adapter and transport in the Rust core. */
export function rustWhatsAppDriver(connections: RustWhatsAppConnections): MessagingDriver {
  return {
    platform: "whatsapp",
    requiredCredential: "whatsappStoreKey",
    createAdapter(credentials, options) {
      return connections.connection(options.connectionId, credentials, options).adapter();
    },
    createTransport(credentials, identity) {
      const connection = connections.existing(credentials);
      if (!connection) throw new MessagingConnectionError("error");
      return connection.transport(identity);
    },
  };
}

export interface RustWhatsApp {
  /** The runtime for the messaging service (`whatsapp` option) and `WhatsAppConnect`. */
  runtime: RustWhatsAppRuntime;
  /** The WhatsApp driver of the messaging service. */
  driver: MessagingDriver;
  dispose(): void;
}

/**
 * The Rust WhatsApp connector for the app: on when CODEBOT_RUST_WHATSAPP and CODEBOT_RUST_CORE are set. Otherwise
 * `null`, and the app keeps the TypeScript runtime and driver.
 */
export function rustWhatsAppForApp(
  getBridge: () => RustBridgeClient | undefined,
  root: string,
  env: Readonly<Record<string, string | undefined>> = process.env,
): RustWhatsApp | null {
  if (!rustWhatsAppEnabled(env)) return null;
  const runtime = new RustWhatsAppRuntime({ root, bridge: lazyBridge(getBridge) });
  const connections = new RustWhatsAppConnections(runtime);
  return {
    runtime,
    driver: rustWhatsAppDriver(connections),
    dispose: () => {
      connections.dispose();
      runtime.dispose();
    },
  };
}
