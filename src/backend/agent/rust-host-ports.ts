// biome-ignore-all lint/plugin: a port call names its dependency by a path into the app's dependency table, so the table and the JSON arguments stay plain records until the called method gets them.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the server calls app methods by name with the JSON that a Rust engine sends; each method checks its own input, as when the TypeScript loop calls it.
import { Cause, Effect } from "effect";
import type { HostCall } from "../../main/rust-bridge/runtime";
import type { AgentClient } from "../agent-client";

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

export function replaceInPlace(target: Record<string, unknown>, source: Record<string, unknown>): void {
  for (const key of Object.keys(target)) if (!(key in source)) delete target[key];
  Object.assign(target, source);
}

interface RequestContext {
  client: AgentClient | null;
}

export interface HostPortServerOptions {
  deps: Record<string, unknown>;
  clients: ClientIds;
  special?: Record<string, (args: unknown[], context: RequestContext) => unknown>;
  adapt?: Record<string, (args: unknown[]) => unknown[]>;
  liveSnapshot?: (snapshot: SnapshotLike) => Record<string, unknown> | undefined;
}

const ENDED_CONTEXT_LIMIT = 4096;

export class HostPortServer {
  readonly #deps: Record<string, unknown>;
  readonly #clients: ClientIds;
  readonly #special: Record<string, (args: unknown[], context: RequestContext) => unknown>;
  readonly #adapt: Record<string, (args: unknown[]) => unknown[]>;
  readonly #liveSnapshot: HostPortServerOptions["liveSnapshot"];
  readonly #contexts = new Map<string, RequestContext>();
  readonly #ended = new Set<string>();

  constructor(options: HostPortServerOptions) {
    this.#deps = options.deps;
    this.#clients = options.clients;
    this.#special = options.special ?? {};
    this.#adapt = options.adapt ?? {};
    this.#liveSnapshot = options.liveSnapshot;
  }

  open(ctx: string, client: AgentClient | null): () => void {
    this.#contexts.set(ctx, { client });
    return () => {
      this.#contexts.delete(ctx);
      this.#ended.add(ctx);
      if (this.#ended.size > ENDED_CONTEXT_LIMIT) {
        const [oldest] = this.#ended;
        if (oldest !== undefined) this.#ended.delete(oldest);
      }
    };
  }

  async handle(call: HostCall): Promise<unknown> {
    if (call.ctx !== null && this.#ended.has(call.ctx))
      throw new Error(`The engine request ${call.ctx} has ended, so the app refuses its late port call ${call.name}.`);
    const context = (call.ctx !== null ? this.#contexts.get(call.ctx) : undefined) ?? { client: null };
    const decoded = call.args.map((arg) => this.#decode(arg));
    const adapt = this.#adapt[call.name];
    const args = adapt ? adapt(decoded) : decoded;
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
    if (typeof member !== "function") {
      if (member === undefined && !(method in (target as object))) throw new Error(`The app has no port ${call.name}.`);
      return this.encode(member, context);
    }
    const port = member as (...a: unknown[]) => unknown;
    const answer = await settle(port.apply(target, withDefaults(port, args)));
    return this.encode(answer, context);
  }

  #decode(arg: unknown): unknown {
    if (typeof arg !== "object" || arg === null) return arg;
    if (Array.isArray(arg)) return arg.map((item) => this.#decode(item));
    const record = arg as Record<string, unknown>;
    if (typeof record.$error === "string" && Object.keys(record).length === 1) return new Error(record.$error);
    if (
      typeof record.$client === "string" &&
      Object.keys(record).length >= 1 &&
      Object.keys(record).every((k) => k === "$client" || k === "provider" || k === "readsHistory")
    ) {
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
    if (value instanceof Map)
      return Object.fromEntries([...value].map(([k, v]) => [String(k), this.encode(v, context)]));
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

export function withDefaults(port: (...a: unknown[]) => unknown, args: unknown[]): unknown[] {
  const declared = port.length;
  if (declared === 0) return args;
  return args.map((arg, index) => (index >= declared && arg === null ? undefined : arg));
}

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
