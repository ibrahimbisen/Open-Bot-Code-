// The app side of the Rust engines' ports (CODEBOT_RUST_RUNTIME; see crates/runtime/src/host_ports/mod.rs).
//
// A Rust engine (turn loop, boot recovery, thread rotation, drain holds) calls its dependencies by name: `dep.method`
// with JSON arguments, exactly as the TypeScript class calls the same dependency object (the recorders in
// crates/runtime/tools log the same names). This server answers such a call by calling that object:
//
// - the name is a path into the dependency table (`store.database.usage.readTurnTotals`), called with its parent as
//   `this`;
// - `{"$client": id}` arguments become the `AgentClient` with that id; a client in an answer becomes `{"$client": id,
//   provider, readsHistory}`;
// - `client.method(...)` goes to the client of the engine request (the one that sent the event), or to the last client
//   a port answered in that request;
// - a snapshot argument becomes the live cached snapshot (with the Rust copy written into it first), because the TS
//   dependencies edit the object they get;
// - an answer that is an Effect is run; a failed one becomes the error text; Maps, Sets and Errors become JSON the way
//   the recorders wrote them.
import { Cause, Effect } from "effect";
import type { AgentClient } from "../agent-client";
import type { HostCall } from "../../main/rust-bridge/runtime";

/** Stable ids for clients (TS compares clients with `===`; Rust compares their ids). */
export class ClientIds {
  readonly #ids = new WeakMap<object, string>();
  readonly #clients = new Map<string, WeakRef<AgentClient>>();
  #next = 1;

  idOf(client: AgentClient): string {
    let id = this.#ids.get(client);
    if (id === undefined) {
      id = `c${this.#next++}`;
      this.#ids.set(client, id);
      this.#clients.set(id, new WeakRef(client));
    }
    return id;
  }

  get(id: string): AgentClient | undefined {
    const client = this.#clients.get(id)?.deref();
    if (!client) this.#clients.delete(id);
    return client;
  }
}

export function isAgentClient(value: unknown): value is AgentClient {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as { provider?: unknown }).provider === "string" &&
    typeof (value as { request?: unknown }).request === "function" &&
    typeof (value as { on?: unknown }).on === "function"
  );
}

interface SnapshotLike {
  agentId: string;
  threadId: string | null;
  revision: unknown;
  messages: unknown[];
}

export function isSnapshotJson(value: unknown): value is SnapshotLike {
  return (
    typeof value === "object" &&
    value !== null &&
    !Array.isArray(value) &&
    Array.isArray((value as { messages?: unknown }).messages) &&
    typeof (value as { agentId?: unknown }).agentId === "string" &&
    "revision" in value
  );
}

/** Make `target` equal to `source` without replacing the object (other holders keep seeing it). */
export function replaceInPlace(target: Record<string, unknown>, source: Record<string, unknown>): void {
  for (const key of Object.keys(target)) if (!(key in source)) delete target[key];
  Object.assign(target, source);
}

/** Per-request context: the client that sent the event, then the last client a port answered. */
interface RequestContext {
  client: AgentClient | null;
}

export interface HostPortServerOptions {
  /** `dep` -> the dependency object (`store`, `mailbox`, `conversation`, `hooks`, ...). */
  deps: Record<string, unknown>;
  clients: ClientIds;
  /** Names answered by a function instead of the table (the `$` ports, `usage.collect`, ...). */
  special?: Record<string, (args: unknown[], context: RequestContext) => unknown>;
  /** The live snapshot for a snapshot argument; without it snapshot arguments stay plain copies. */
  liveSnapshot?: (snapshot: SnapshotLike) => Record<string, unknown> | undefined;
}

export class HostPortServer {
  readonly #deps: Record<string, unknown>;
  readonly #clients: ClientIds;
  readonly #special: Record<string, (args: unknown[], context: RequestContext) => unknown>;
  readonly #liveSnapshot: HostPortServerOptions["liveSnapshot"];
  readonly #contexts = new Map<string, RequestContext>();

  constructor(options: HostPortServerOptions) {
    this.#deps = options.deps;
    this.#clients = options.clients;
    this.#special = options.special ?? {};
    this.#liveSnapshot = options.liveSnapshot;
  }

  /** Open the context of one engine request; returns its close function. */
  open(ctx: string, client: AgentClient | null): () => void {
    this.#contexts.set(ctx, { client });
    return () => this.#contexts.delete(ctx);
  }

  async handle(call: HostCall): Promise<unknown> {
    const context = (call.ctx !== null ? this.#contexts.get(call.ctx) : undefined) ?? { client: null };
    const args = call.args.map((arg) => this.#decode(arg));
    const special = this.#special[call.name];
    if (special) return this.encode(await settle(special(args, context)), context);
    const path = call.name.split(".");
    const method = path.pop();
    if (!method || path.length === 0) throw new Error(`Bad port name ${call.name}.`);
    let target: unknown;
    if (path[0] === "client" && path.length === 1) {
      target = context.client;
      if (!target) throw new Error(`No client for ${call.name}.`);
    } else {
      target = this.#deps;
      for (const key of path) {
        target = (target as Record<string, unknown> | undefined)?.[key];
        if (target === undefined || target === null) throw new Error(`The app has no port ${call.name}.`);
      }
    }
    const member = (target as Record<string, unknown>)[method];
    // A property port (`planContinuation.limit`) is read, not called.
    if (typeof member !== "function") {
      if (member === undefined && !(method in (target as object))) throw new Error(`The app has no port ${call.name}.`);
      return this.encode(member, context);
    }
    const answer = await settle((member as (...a: unknown[]) => unknown).apply(target, args));
    return this.encode(answer, context);
  }

  #decode(arg: unknown): unknown {
    if (typeof arg !== "object" || arg === null) return arg;
    if (Array.isArray(arg)) return arg.map((item) => this.#decode(item));
    const record = arg as Record<string, unknown>;
    if (typeof record.$client === "string" && Object.keys(record).length >= 1 && Object.keys(record).every((k) => k === "$client" || k === "provider" || k === "readsHistory")) {
      const client = this.#clients.get(record.$client);
      if (!client) throw new Error(`The client ${record.$client} is gone.`);
      return client;
    }
    if (isSnapshotJson(arg) && this.#liveSnapshot) {
      const live = this.#liveSnapshot(arg);
      if (live) {
        replaceInPlace(live, arg as unknown as Record<string, unknown>);
        return live;
      }
    }
    return arg;
  }

  /** JSON of an answer, the way the recorders logged answers. */
  encode(value: unknown, context?: RequestContext): unknown {
    if (value === undefined || value === null) return null;
    if (typeof value === "function") return null;
    if (typeof value !== "object") return Number.isNaN(value) ? null : value;
    if (isAgentClient(value)) {
      if (context) context.client = value;
      return {
        $client: this.#clients.idOf(value),
        provider: value.provider,
        readsHistory: typeof value.readHistory === "function",
      };
    }
    if (value instanceof Map) return Object.fromEntries([...value].map(([k, v]) => [String(k), this.encode(v, context)]));
    if (value instanceof Set) return [...value].map((v) => this.encode(v, context));
    if (value instanceof Error) return { $error: value.message };
    if (value instanceof Date) return value.toISOString();
    if (Array.isArray(value)) return value.map((v) => this.encode(v, context));
    const out: Record<string, unknown> = {};
    for (const [key, item] of Object.entries(value)) {
      if (item === undefined || typeof item === "function") continue;
      out[key] = this.encode(item, context);
    }
    return out;
  }
}

/** Run an Effect answer; a failure becomes an Error with its message. */
async function settle(value: unknown): Promise<unknown> {
  if (Effect.isEffect(value)) {
    const exit = await Effect.runPromiseExit(value as Effect.Effect<unknown, unknown>);
    if (exit._tag === "Success") return exit.value;
    throw new Error(failureText(exit.cause));
  }
  if (value instanceof Promise) return await value;
  return value;
}

function failureText(cause: Cause.Cause<unknown>): string {
  const error = Cause.squash(cause);
  if (error instanceof Error) return error.message;
  if (error && typeof error === "object" && typeof (error as { message?: unknown }).message === "string")
    return (error as { message: string }).message;
  return String(error);
}
