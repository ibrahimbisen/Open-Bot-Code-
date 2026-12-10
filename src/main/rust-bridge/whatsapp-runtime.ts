// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the proxies stand in for the Baileys classes (WhatsAppSession, WhatsAppAuthStore, WhatsAppChatState) that the service types its handles with; replies are JSON from the Rust core (crate codebot-whatsapp, module host), whose tests pin their shapes.
// biome-ignore-all lint/plugin: the bridge request method is generic JSON in and out, like RustBridgeClient.request.
import { randomBytes } from "node:crypto";
import { createCodeBotLogger } from "@codebot/logging";
import type { WhatsAppAuthStore } from "@codebot/whatsapp/auth-store";
import { Effect } from "effect";
import { MessagingAdapterError } from "../../backend/messaging/messaging-types";
import type { WhatsAppChatState } from "../../backend/messaging/whatsapp/whatsapp-chats";
import {
  type WhatsAppConnectionHandle,
  type WhatsAppLibrary,
  WhatsAppRuntime,
} from "../../backend/messaging/whatsapp/whatsapp-runtime";
import type { WhatsAppSession, WhatsAppSessionState } from "../../backend/messaging/whatsapp/whatsapp-session";
import { RustBridgeRpcError, type RustBridgeStatus } from "./client";
import type { DirectBridge } from "./messaging-direct";

const logger = createCodeBotLogger("whatsapp");

/** Events of the Rust host: the state of every open store, and the policy asks. */
export const WHATSAPP_HOST_EVENT = "whatsapp:host";
/** JSON-RPC code of a failed store or session call (`data.code` says why). */
export const WHATSAPP_FAILED = -32020;

const SESSION_STATES: ReadonlySet<string> = new Set<WhatsAppSessionState>([
  "connecting",
  "open",
  "reconnecting",
  "failing",
  "logged_out",
  "replaced",
  "unreachable",
  "stopped",
]);

interface StoreMe {
  id: string;
  name?: string | null;
  lid?: string | null;
}

function record(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null ? (value as Record<string, unknown>) : {};
}

/** The error a TypeScript session gives for the same failure (`not_connected` as `Error("not_connected")`). */
export function whatsAppSessionCause(error: unknown): unknown {
  if (!(error instanceof RustBridgeRpcError) || error.code !== WHATSAPP_FAILED) return error;
  const code = record(error.data).code;
  return code === "not_connected" ? new Error("not_connected") : new Error(error.message);
}

/** The core has no folder (no `whatsapp:init` in this process). */
function notReady(error: unknown): boolean {
  return (
    error instanceof RustBridgeRpcError && error.code === WHATSAPP_FAILED && record(error.data).code === "not_ready"
  );
}

/**
 * The one part of the Baileys library that `WhatsAppConnect` reads with the Rust connector: a new store key. Nothing
 * else is loaded; the TypeScript driver, which would use the rest, is not used then.
 */
const RUST_LIBRARY = { newStoreKey: () => new Uint8Array(randomBytes(32)) } as unknown as WhatsAppLibrary;

/** The truthy `socket()` of an open proxy session (callers only test it). */
const OPEN_SOCKET = Object.freeze({ rust: true });

/**
 * One store and session of the Rust runtime, as the `WhatsAppConnectionHandle` the TypeScript service reads: the
 * state, link and identity come from `whatsapp:host` events, calls go to `whatsapp:session.*`.
 */
export class RustStoreHandle {
  state: WhatsAppSessionState = "stopped";
  linked = false;
  me: StoreMe | null = null;
  /** The core process the store is open in (`RustWhatsAppRuntime.process` of its answer); `null` while it opens. */
  process: number | null = null;
  readonly handle: WhatsAppConnectionHandle;
  readonly #states = new Set<(state: WhatsAppSessionState) => void>();
  readonly #qrs = new Set<(qr: string) => void>();
  #opened: Promise<void> = Promise.resolve();

  constructor(
    readonly runtime: RustWhatsAppRuntime,
    readonly storeId: string,
  ) {
    const call = <T>(method: string, params: Record<string, unknown> = {}) =>
      Effect.tryPromise({
        try: () => this.call<T>(method, params),
        catch: (cause) => new MessagingAdapterError({ cause: whatsAppSessionCause(cause) }),
      });
    const session = {
      socket: () => (this.state === "open" ? OPEN_SOCKET : null),
      onState: (listener: (state: WhatsAppSessionState) => void) => {
        this.#states.add(listener);
        return () => this.#states.delete(listener);
      },
      onQr: (listener: (qr: string) => void) => {
        this.#qrs.add(listener);
        return () => this.#qrs.delete(listener);
      },
      start: (options: { codeLink?: boolean } = {}) => {
        this.call("whatsapp:session.start", { codeLink: options.codeLink === true }).catch((error: unknown) =>
          logger.warn("The WhatsApp session did not start.", { cause: describe(error) }),
        );
      },
      finishPairing: () => runtime.promote(storeId),
      // The TypeScript stop and logout never fail.
      stop: () =>
        call<null>("whatsapp:session.stop").pipe(
          Effect.asVoid,
          Effect.orElseSucceed(() => undefined),
        ),
      logout: () =>
        call<null>("whatsapp:session.logout").pipe(
          Effect.asVoid,
          Effect.orElseSucceed(() => undefined),
        ),
      requestPairingCode: (phoneNumber: string) => call<string>("whatsapp:session.pairingCode", { phoneNumber }),
      registered: (numbers: readonly string[]) =>
        call<string[] | null>("whatsapp:session.registered", { numbers: [...numbers] }),
      groups: () => call<Array<{ id: string; subject: string }>>("whatsapp:session.groups"),
      // `WhatsAppConnect` sends text only (the welcome and the pairing answer).
      send: (jid: string, content: { text?: string }) =>
        call<string>("whatsapp:session.send", { jid, text: content.text ?? "" }).pipe(
          Effect.map((id) => ({ key: { remoteJid: jid, id, fromMe: true } })),
        ),
    };
    const store = new RustStoreView(this);
    // The Rust session remembers group names itself (`whatsapp:session.groups`).
    const chats = { rememberGroup: () => undefined, detach: () => undefined };
    this.handle = {
      storeId,
      store: store as unknown as WhatsAppAuthStore,
      session: session as unknown as WhatsAppSession,
      chats: chats as unknown as WhatsAppChatState,
    };
  }

  /** `whatsapp:store.open`; the calls of this store wait for it. A failed open reads as `unreachable`. */
  open(key: string, pairing: boolean): void {
    const opened = this.runtime.request("whatsapp:store.open", { storeId: this.storeId, key, pairing }).then((view) => {
      this.process = this.runtime.process;
      this.apply(record(view));
    });
    this.#opened = opened.catch((error: unknown) => {
      logger.warn("The WhatsApp store did not open.", { cause: describe(error) });
      this.apply({ state: "unreachable" });
      throw error;
    });
    this.#opened.catch(() => undefined);
  }

  async call<T>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    await this.#opened;
    return (await this.runtime.request(method, { storeId: this.storeId, ...params })) as T;
  }

  /** A `whatsapp:host` store event: the link and identity first, then the QR code and the state. */
  apply(event: Record<string, unknown>): void {
    if (typeof event.linked === "boolean") this.linked = event.linked;
    if ("me" in event) {
      const me = record(event.me);
      this.me = typeof me.id === "string" ? (me as unknown as StoreMe) : null;
    }
    if (typeof event.qr === "string") for (const listener of [...this.#qrs]) listener(event.qr);
    const state = event.state;
    if (typeof state === "string" && SESSION_STATES.has(state) && state !== this.state) {
      this.state = state as WhatsAppSessionState;
      for (const listener of [...this.#states]) listener(this.state);
    }
  }
}

/** `handle.store` of a proxy handle: what `WhatsAppConnect` reads of the device store. */
class RustStoreView {
  constructor(readonly owner: RustStoreHandle) {}

  get linked(): boolean {
    return this.owner.linked;
  }

  get creds(): { me: StoreMe | undefined } {
    return { me: this.owner.me ?? undefined };
  }

  close(): void {}
}

function describe(error: unknown): string {
  return error instanceof Error ? error.name : "unknown";
}

export interface RustWhatsAppRuntimeOptions {
  /** The folder of the stores: the same as the TypeScript runtime's (`<userData>/whatsapp`). */
  root: string;
  bridge: DirectBridge;
}

/**
 * The WhatsApp runtime with its stores and sessions in the Rust core (`whatsapp:*`). The file operations of the
 * `files` folder stay the inherited TypeScript ones (same folder). The policy that `WhatsAppConnect` sets answers
 * the Rust asks for sender rules and pairing requests.
 */
export class RustWhatsAppRuntime extends WhatsAppRuntime {
  readonly #bridge: DirectBridge;
  readonly #root: string;
  readonly #handles = new Map<string, RustStoreHandle>();
  readonly #unsubscribe: Array<() => void>;
  #init: Promise<void> | null = null;
  #process = 0;

  constructor(options: RustWhatsAppRuntimeOptions) {
    super({
      root: options.root,
      importLibrary: () => Promise.reject(new Error("The Baileys library is not used with CODEBOT_RUST_WHATSAPP.")),
    });
    this.#bridge = options.bridge;
    this.#root = options.root;
    this.#unsubscribe = [
      this.#bridge.onEvent((name, payload) => {
        if (name === WHATSAPP_HOST_EVENT) this.#event(record(payload));
      }),
      this.#bridge.onStatus((status) => this.#status(status)),
    ];
  }

  get bridge(): DirectBridge {
    return this.#bridge;
  }

  /**
   * The core process that answers now: counts the `ready`s of the bridge, each of which is a new process (the
   * listeners hear it before any call reaches that process, and an answer or event comes from the process that is
   * running when it arrives).
   */
  get process(): number {
    return this.#process;
  }

  override get library(): WhatsAppLibrary {
    return RUST_LIBRARY;
  }

  override load(): Effect.Effect<WhatsAppLibrary, MessagingAdapterError> {
    return Effect.succeed(RUST_LIBRARY);
  }

  /** A call to the Rust host, after `whatsapp:init` (once per core process). */
  async request<T = unknown>(method: string, params: Record<string, unknown>): Promise<T> {
    const init = this.#initialized();
    await init;
    try {
      return (await this.#bridge.request(method, params)) as T;
    } catch (error) {
      // The call reached a core process that started after the `whatsapp:init` (a restart while it waited): give
      // that one the folder, then call once more (a call that finds no folder did nothing).
      if (!notReady(error)) throw error;
      if (this.#init === init) this.#init = null;
      await this.#initialized();
      return (await this.#bridge.request(method, params)) as T;
    }
  }

  /** `whatsapp:init`, once per core process. */
  #initialized(): Promise<void> {
    if (this.#init) return this.#init;
    const started = this.#bridge.request("whatsapp:init", { root: this.#root }).then(() => undefined);
    started.catch(() => {
      if (this.#init === started) this.#init = null;
    });
    this.#init = started;
    return started;
  }

  override open(storeId: string, key: Uint8Array, pairing = false): WhatsAppConnectionHandle {
    const current = this.#handles.get(storeId);
    if (current) return current.handle;
    const created = new RustStoreHandle(this, storeId);
    this.#handles.set(storeId, created);
    created.open(Buffer.from(key).toString("base64"), pairing);
    return created.handle;
  }

  override get(storeId: string): WhatsAppConnectionHandle | null {
    return this.#handles.get(storeId)?.handle ?? null;
  }

  override promote(storeId: string): void {
    this.#fire("whatsapp:store.promote", { storeId });
  }

  override close(storeId: string): void {
    this.#handles.delete(storeId);
    this.#fire("whatsapp:store.close", { storeId });
  }

  override closeAll(): void {
    this.#handles.clear();
    this.#fire("whatsapp:store.closeAll", {});
  }

  override delete(storeId: string): void {
    this.#handles.delete(storeId);
    this.#fire("whatsapp:store.delete", { storeId });
  }

  dispose(): void {
    for (const unsubscribe of this.#unsubscribe.splice(0)) unsubscribe();
  }

  #fire(method: string, params: Record<string, unknown>): void {
    this.request(method, params).catch((error: unknown) =>
      logger.warn("A WhatsApp store call failed.", { method, cause: describe(error) }),
    );
  }

  #event(event: Record<string, unknown>): void {
    if (event.type === "ask") {
      this.#answer(event);
      return;
    }
    const storeId = typeof event.storeId === "string" ? event.storeId : null;
    if (!storeId) return;
    if (event.type === "closed") {
      this.#handles.delete(storeId);
      return;
    }
    let handle = this.#handles.get(storeId);
    // A store the Rust adapter opened (a connection's): the service finds it with `get`.
    if (!handle && event.type === "opened") {
      handle = new RustStoreHandle(this, storeId);
      this.#handles.set(storeId, handle);
    }
    if (!handle) return;
    handle.process = this.#process;
    handle.apply(event);
  }

  /** Answers a Rust ask with the policy that `WhatsAppConnect` set. */
  #answer(event: Record<string, unknown>): void {
    const text = (key: string) => (typeof event[key] === "string" ? (event[key] as string) : "");
    let value: unknown = null;
    try {
      if (event.question === "rules") {
        const rules = this.policy.rules(text("workspaceId"));
        value = {
          ownNumber: rules.ownNumber,
          contacts: [...rules.contacts],
          groups: [...rules.groups],
          readOnly: [...rules.readOnly],
        };
      } else if (event.question === "pairing") {
        value = this.policy.pairing(text("workspaceId"), text("senderId"), text("name"));
      }
    } catch (error) {
      logger.warn("A WhatsApp policy question failed.", { cause: describe(error) });
      value = null;
    }
    this.#bridge
      .request("whatsapp:reply", { askId: event.askId, value })
      .catch((error: unknown) => logger.warn("A WhatsApp policy answer was lost.", { cause: describe(error) }));
  }

  #status(status: RustBridgeStatus): void {
    if (status !== "ready") {
      this.#init = null;
      return;
    }
    // A new core process: the stores open in an earlier one are closed. Their handles read as unreachable (a running
    // link fails; the connections open their stores again through their adapters). A store whose open waited for
    // this process is not touched.
    this.#process += 1;
    for (const [storeId, handle] of [...this.#handles]) {
      if (handle.process === null || handle.process >= this.#process) continue;
      this.#handles.delete(storeId);
      handle.apply({ state: "unreachable" });
    }
  }
}
