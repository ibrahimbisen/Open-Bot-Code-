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

export interface SnapshotRef {
  agentId: string;
  threadId: string | null;
}

interface SnapshotLike extends SnapshotRef {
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

export function sameJson(left: unknown, right: unknown): boolean {
  if (left === right) return true;
  if (typeof left !== "object" || typeof right !== "object" || left === null || right === null) return false;
  if (Array.isArray(left) || Array.isArray(right)) {
    if (!Array.isArray(left) || !Array.isArray(right) || left.length !== right.length) return false;
    return left.every((item, index) => sameJson(item, right[index]));
  }
  const leftRecord = left as Record<string, unknown>;
  const rightRecord = right as Record<string, unknown>;
  const leftKeys = Object.keys(leftRecord).filter((key) => leftRecord[key] !== undefined);
  const rightKeys = Object.keys(rightRecord).filter((key) => rightRecord[key] !== undefined);
  if (leftKeys.length !== rightKeys.length) return false;
  return leftKeys.every((key) => key in rightRecord && sameJson(leftRecord[key], rightRecord[key]));
}

function applyChanges(
  target: Record<string, unknown>,
  base: Record<string, unknown>,
  copy: Record<string, unknown>,
  skip?: string,
): void {
  for (const key of new Set([...Object.keys(base), ...Object.keys(copy)])) {
    if (key === skip || sameJson(base[key], copy[key])) continue;
    if (key in copy && copy[key] !== undefined) target[key] = structuredClone(copy[key]);
    else delete target[key];
  }
}

function messagesById(messages: unknown): Map<string, Record<string, unknown>> | null {
  if (!Array.isArray(messages)) return null;
  const byId = new Map<string, Record<string, unknown>>();
  for (const message of messages) {
    const id = (message as { id?: unknown } | null)?.id;
    if (typeof id !== "string" || byId.has(id)) return null;
    byId.set(id, message as Record<string, unknown>);
  }
  return byId;
}

export function mergeSnapshot(
  live: Record<string, unknown>,
  base: Record<string, unknown>,
  copy: Record<string, unknown>,
): void {
  const baseMessages = messagesById(base.messages);
  const copyMessages = messagesById(copy.messages);
  const liveMessages = messagesById(live.messages);
  if (!baseMessages || !copyMessages || !liveMessages || !Array.isArray(live.messages)) {
    applyChanges(live, base, copy);
    return;
  }
  applyChanges(live, base, copy, "messages");
  const merged: unknown[] = [];
  for (const [id, message] of copyMessages) {
    const before = baseMessages.get(id);
    const current = liveMessages.get(id);
    if (before === undefined || current === undefined) {
      if (before === undefined || !sameJson(before, message))
        merged.push(current === undefined ? structuredClone(message) : mergeInto(current, before ?? {}, message));
      continue;
    }
    merged.push(sameJson(before, message) ? current : mergeInto(current, before, message));
  }
  const placed = new Set(merged);
  const after = new Map<unknown, unknown[]>();
  let previous: unknown = null;
  for (const message of live.messages) {
    const id = (message as { id: string }).id;
    if (placed.has(message)) previous = message;
    else if (!baseMessages.has(id) && !copyMessages.has(id)) {
      const list = after.get(previous) ?? [];
      list.push(message);
      after.set(previous, list);
    }
  }
  const ordered = [...(after.get(null) ?? [])];
  for (const message of merged) ordered.push(message, ...(after.get(message) ?? []));
  live.messages.splice(0, live.messages.length, ...ordered);
}

function mergeInto(
  current: Record<string, unknown>,
  before: Record<string, unknown>,
  after: Record<string, unknown>,
): Record<string, unknown> {
  applyChanges(current, before, after);
  return current;
}

const SNAPSHOT_BASE_LIMIT = 512;

function snapshotKey(snapshot: SnapshotRef): string {
  return `${snapshot.agentId}\u0000${typeof snapshot.threadId === "string" ? snapshot.threadId : ""}`;
}

export interface RequestContext {
  client: AgentClient | null;
  readonly live: (snapshot: SnapshotRef) => Record<string, unknown> | undefined;
}

export interface HostPortServerOptions {
  deps: Record<string, unknown>;
  clients: ClientIds;
  special?: Record<string, (args: unknown[], context: RequestContext) => unknown>;
  adapt?: Record<string, (args: unknown[]) => unknown[]>;
  liveSnapshot?: (snapshot: SnapshotRef) => Record<string, unknown> | undefined;
  snapshotCopies?: readonly string[];
  serialRequests?: boolean;
}

const ENDED_CONTEXT_LIMIT = 4096;

export class HostPortServer {
  readonly #deps: Record<string, unknown>;
  readonly #clients: ClientIds;
  readonly #special: Record<string, (args: unknown[], context: RequestContext) => unknown>;
  readonly #adapt: Record<string, (args: unknown[]) => unknown[]>;
  readonly #liveSnapshot: HostPortServerOptions["liveSnapshot"];
  readonly #snapshotCopies: ReadonlySet<string>;
  readonly #snapshotBases = new Map<string, Record<string, unknown>>();
  readonly #contexts = new Map<string, RequestContext>();
  readonly #ended = new Set<string>();
  readonly #serial: boolean;
  #implicit: string | null = null;

  constructor(options: HostPortServerOptions) {
    this.#deps = options.deps;
    this.#clients = options.clients;
    this.#special = options.special ?? {};
    this.#adapt = options.adapt ?? {};
    this.#liveSnapshot = options.liveSnapshot;
    this.#snapshotCopies = new Set(options.snapshotCopies ?? []);
    this.#serial = options.serialRequests === true;
  }

  open(ctx: string, client: AgentClient | null): () => void {
    this.#contexts.set(ctx, this.#context(client));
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
    const context = this.#requestContext(call.ctx);
    const copies = this.#snapshotCopies.has(call.name);
    const decoded = call.args.map((arg) => this.#decode(arg, context, copies));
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

  #requestContext(ctx: string | null): RequestContext {
    if (this.#serial && this.#implicit !== null && this.#implicit !== ctx) {
      this.#contexts.delete(this.#implicit);
      this.#implicit = null;
    }
    const known = ctx === null ? undefined : this.#contexts.get(ctx);
    if (known) return known;
    const context = this.#context(null);
    if (this.#serial && ctx !== null) {
      this.#contexts.set(ctx, context);
      this.#implicit = ctx;
    }
    return context;
  }

  #context(client: AgentClient | null): RequestContext {
    const pinned = new Map<string, Record<string, unknown>>();
    const resolve = this.#liveSnapshot;
    return {
      client,
      live: (snapshot) => {
        const kept = pinned.get(snapshotKey(snapshot));
        if (kept || !resolve) return kept;
        const found = resolve(snapshot);
        if (!found) return undefined;
        const foundKey = isSnapshotJson(found) ? snapshotKey(found) : null;
        const live = (foundKey === null ? undefined : pinned.get(foundKey)) ?? found;
        pinned.set(snapshotKey(snapshot), live);
        if (foundKey !== null) pinned.set(foundKey, live);
        return live;
      },
    };
  }

  #decode(arg: unknown, context: RequestContext, copies = false): unknown {
    if (typeof arg !== "object" || arg === null) return arg;
    if (Array.isArray(arg)) return arg.map((item) => this.#decode(item, context, copies));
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
    if (!copies && isSnapshotJson(arg) && this.#liveSnapshot) {
      const live = context.live(arg);
      if (live) {
        this.#writeSnapshot(live, arg);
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
    if (this.#liveSnapshot && isSnapshotJson(out)) this.#keepBase(out);
    return out;
  }

  #writeSnapshot(live: Record<string, unknown>, copy: SnapshotLike): void {
    const record = copy as unknown as Record<string, unknown>;
    const base = this.#snapshotBases.get(snapshotKey(copy));
    if (base) mergeSnapshot(live, base, record);
    else replaceInPlace(live, structuredClone(record));
    this.#keepBase(record);
  }

  #keepBase(snapshot: SnapshotLike | Record<string, unknown>): void {
    const key = snapshotKey(snapshot as SnapshotLike);
    this.#snapshotBases.delete(key);
    this.#snapshotBases.set(key, snapshot as Record<string, unknown>);
    if (this.#snapshotBases.size > SNAPSHOT_BASE_LIMIT) {
      const [oldest] = this.#snapshotBases.keys();
      if (oldest !== undefined) this.#snapshotBases.delete(oldest);
    }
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
