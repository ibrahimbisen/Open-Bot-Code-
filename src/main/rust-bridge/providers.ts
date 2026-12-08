import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { Effect } from "effect";
import type { AgentClient, DiagnosticOrigin } from "../../backend/agent-client";
import {
  AgentProcessExitError,
  ProviderSessionBusyError,
  ProviderStoppedError,
  RequestTimeoutError,
} from "../../backend/agent-client";
import type { AppServerNotification, AppServerRequest, RequestId, ResponseDecoder, RpcError } from "../../backend/protocol";
import { ProviderClientOperationError } from "../../backend/provider-client-effects";

/** Off by default. Set CODEBOT_RUST_PROVIDERS=1 to use the Rust provider clients (crate codebot-providers). */
export function rustProvidersEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_PROVIDERS?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

export function resolveProviderProbeBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_PROVIDER_PROBE_BIN) return env.CODEBOT_PROVIDER_PROBE_BIN;
  const name = process.platform === "win32" ? "provider-probe.exe" : "provider-probe";
  const candidates = [
    ...(env.CARGO_TARGET_DIR ? [join(env.CARGO_TARGET_DIR, "release", name), join(env.CARGO_TARGET_DIR, "debug", name)] : []),
    join(process.cwd(), "target", "release", name),
    join(process.cwd(), "target", "debug", name),
  ];
  return candidates.find((candidate) => existsSync(candidate)) ?? candidates[0] ?? name;
}

export interface ProbeTraceLine {
  event?: string;
  method?: string;
  step?: string;
  [key: string]: unknown;
}

/**
 * Runs the scripted conversation with the Rust client and returns its event trace, one object per
 * line. Used to compare against traces from the TypeScript client. This is a probe, not the
 * production path: the long-running IPC to the Rust client comes with the bridge from WP1.
 */
export function runProviderProbe(
  kind: "codex" | "acp",
  executable: string,
  args: readonly string[] = [],
  env: NodeJS.ProcessEnv = process.env,
): Promise<ProbeTraceLine[]> {
  return new Promise((resolve, reject) => {
    const child = spawn(resolveProviderProbeBinary(env), [kind, executable, ...args], { env, windowsHide: true });
    let out = "";
    child.stdout.on("data", (chunk: Buffer) => {
      out += chunk.toString("utf8");
    });
    child.once("error", reject);
    child.once("close", (code) => {
      if (code !== 0) return reject(new Error(`provider-probe exited with code ${code}.`));
      resolve(
        out
          .split("\n")
          .filter((line) => line.trim() !== "")
          .map((line) => JSON.parse(line) as ProbeTraceLine),
      );
    });
  });
}

// ---------------------------------------------------------------------------------------------
// Real client: talks to the `provider-host` binary (crate codebot-providers), which runs the Codex
// app-server / ACP processes. See docs/rust-migration/status/p3-providers.md for the wire format.
// ---------------------------------------------------------------------------------------------

export function resolveProviderHostBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_PROVIDER_HOST_BIN) return env.CODEBOT_PROVIDER_HOST_BIN;
  const name = process.platform === "win32" ? "provider-host.exe" : "provider-host";
  const candidates = [
    ...(env.CARGO_TARGET_DIR ? [join(env.CARGO_TARGET_DIR, "release", name), join(env.CARGO_TARGET_DIR, "debug", name)] : []),
    join(process.cwd(), "target", "release", name),
    join(process.cwd(), "target", "debug", name),
  ];
  return candidates.find((candidate) => existsSync(candidate)) ?? candidates[0] ?? name;
}

interface HostError {
  message: string;
  timeout?: boolean;
  code?: number | null;
  kind?: string;
}

interface HostEvent {
  event: string;
  client: string;
  [key: string]: unknown;
}

interface HostPending {
  resolve: (value: unknown) => void;
  reject: (error: HostError) => void;
}

type EventSink = (event: HostEvent) => void;

/** One `provider-host` child process shared by all Rust provider clients. */
export class RustProviderHost {
  readonly #binary: string;
  readonly #env: NodeJS.ProcessEnv;
  #child: ChildProcessWithoutNullStreams | null = null;
  #nextId = 1;
  #buffer = "";
  readonly #pending = new Map<number, HostPending>();
  readonly #sinks = new Map<string, EventSink>();

  constructor(env: NodeJS.ProcessEnv = process.env, binary: string = resolveProviderHostBinary(env)) {
    this.#binary = binary;
    this.#env = env;
  }

  get running(): boolean {
    return this.#child !== null;
  }

  subscribe(client: string, sink: EventSink): void {
    this.#sinks.set(client, sink);
  }

  unsubscribe(client: string): void {
    this.#sinks.delete(client);
  }

  call(op: string, params: Record<string, unknown> = {}): Promise<unknown> {
    const child = this.#ensure();
    const id = this.#nextId++;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      child.stdin.write(`${JSON.stringify({ ...params, id, op })}\n`, (error) => {
        if (error) this.#pending.delete(id), reject({ message: error.message });
      });
    });
  }

  /** Ends the host. The host stops every CLI it runs before it exits. */
  async shutdown(): Promise<void> {
    const child = this.#child;
    if (!child) return;
    const closed = new Promise<void>((done) => child.once("close", () => done()));
    child.stdin.end();
    const timer = setTimeout(() => child.kill(), 20_000);
    await closed;
    clearTimeout(timer);
  }

  #ensure(): ChildProcessWithoutNullStreams {
    if (this.#child) return this.#child;
    const child = spawn(this.#binary, [], { env: this.#env, windowsHide: true, stdio: ["pipe", "pipe", "pipe"] });
    this.#child = child;
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk: string) => this.#read(chunk));
    child.stderr.resume();
    child.stdin.on("error", () => undefined);
    child.once("error", (error) => this.#ended(child, error.message));
    child.once("close", (code, signal) => this.#ended(child, `provider-host ended (${signal ?? code}).`));
    return child;
  }

  #ended(child: ChildProcessWithoutNullStreams, message: string): void {
    if (this.#child !== child) return;
    this.#child = null;
    this.#buffer = "";
    for (const pending of this.#pending.values()) pending.reject({ message });
    this.#pending.clear();
    for (const [client, sink] of this.#sinks) sink({ event: "exit", client, message, detail: null });
  }

  #read(chunk: string): void {
    this.#buffer += chunk;
    for (;;) {
      const end = this.#buffer.indexOf("\n");
      if (end < 0) return;
      const line = this.#buffer.slice(0, end);
      this.#buffer = this.#buffer.slice(end + 1);
      if (!line.trim()) continue;
      let message: Record<string, unknown>;
      try {
        message = JSON.parse(line) as Record<string, unknown>;
      } catch {
        continue;
      }
      if (typeof message.event === "string") {
        const event = message as unknown as HostEvent;
        this.#sinks.get(event.client)?.(event);
        continue;
      }
      const pending = typeof message.id === "number" ? this.#pending.get(message.id) : undefined;
      if (!pending || typeof message.id !== "number") continue;
      this.#pending.delete(message.id);
      if (message.error) pending.reject(message.error as HostError);
      else pending.resolve(message.result);
    }
  }
}

type RustClientEvents = {
  notification: [AppServerNotification];
  request: [AppServerRequest];
  diagnostic: [string, DiagnosticOrigin?];
  exit: [Error];
};

export interface RustCodexOptions {
  executable: string;
  env?: Record<string, string>;
  requestTimeoutMs?: number;
  configOverrides?: readonly string[];
}

function hostFailure(error: HostError, method: string, provider: string): ProviderClientOperationError {
  if (error.timeout) return new ProviderClientOperationError({ cause: new RequestTimeoutError(provider, method) });
  if (error.kind === "sessionBusy") return new ProviderClientOperationError({ cause: new ProviderSessionBusyError(provider) });
  if (error.kind === "exit") return new ProviderClientOperationError({ cause: new AgentProcessExitError(error.message) });
  return new ProviderClientOperationError({ cause: new Error(error.message) });
}

let clientCounter = 0;

/**
 * Drop-in for `CodexAppServerClient` (the parts of `AgentClient` the app uses) backed by the Rust
 * `provider-host`. Not yet ported: turn-context block injection (`turnContext` stays unset, so the
 * app layer must not rely on it), `readHistory`, the 15/60 minute stall clock.
 */
export class RustCodexClient extends EventEmitter<RustClientEvents> implements Partial<AgentClient> {
  readonly provider = "codex" as const;
  readonly contextCompaction = "events" as const;
  readonly imageInput = (): boolean => true;
  readonly #host: RustProviderHost;
  readonly #options: RustCodexOptions;
  readonly #name = `codex-${++clientCounter}`;
  readonly #aborts = new Map<string, AbortController>();
  #running = false;
  #opened: Promise<unknown> | null = null;

  constructor(host: RustProviderHost, options: RustCodexOptions) {
    super();
    this.#host = host;
    this.#options = options;
  }

  get running(): boolean {
    return this.#running;
  }

  start(): void {
    if (this.#running) return;
    this.#running = true;
    this.#host.subscribe(this.#name, (event) => this.#onEvent(event));
    this.#opened = this.#host
      .call("open", {
        client: this.#name,
        kind: "codex",
        executable: this.#options.executable,
        env: this.#options.env ?? {},
        configOverrides: this.#options.configOverrides ?? [],
        timeoutMs: this.#options.requestTimeoutMs ?? 30_000,
      })
      .catch((error: HostError) => {
        this.#running = false;
        this.emit("exit", new AgentProcessExitError(error.message));
      });
  }

  readonly stop = (): Effect.Effect<void, ProviderClientOperationError> =>
    Effect.tryPromise({
      try: async () => {
        if (!this.#running) return;
        this.#running = false;
        await this.#opened;
        await this.#host.call("close", { client: this.#name });
        this.#host.unsubscribe(this.#name);
      },
      catch: (cause) => new ProviderClientOperationError({ cause }),
    });

  readonly request = <T>(
    method: string,
    params: unknown,
    decoder: ResponseDecoder<T>,
    timeoutMs?: number,
  ): Effect.Effect<T, ProviderClientOperationError> =>
    Effect.tryPromise({
      try: async () => {
        await this.#opened;
        const result = await this.#host.call("request", {
          client: this.#name,
          method,
          params,
          ...(timeoutMs === undefined ? {} : { timeoutMs }),
        });
        return decoder(result);
      },
      catch: (cause) =>
        isHostError(cause) ? hostFailure(cause, method, "Codex") : new ProviderClientOperationError({ cause }),
    });

  notify(method: string, params: unknown = {}): void {
    void this.#host.call("notify", { client: this.#name, method, params }).catch(() => undefined);
  }

  respond(id: RequestId, result: unknown): void {
    this.#aborts.delete(String(id));
    void this.#host.call("respond", { client: this.#name, requestId: id, result }).catch(() => undefined);
  }

  respondError(id: RequestId, error: RpcError): void {
    this.#aborts.delete(String(id));
    void this.#host
      .call("respondError", { client: this.#name, requestId: id, code: error.code, message: error.message })
      .catch(() => undefined);
  }

  readonly releaseThread = (threadId: string): Effect.Effect<void, ProviderClientOperationError> =>
    this.#simple("releaseThread", { threadId }).pipe(Effect.asVoid);

  readonly archiveThread = (threadId: string): Effect.Effect<void, ProviderClientOperationError> =>
    this.#simple("archiveThread", { threadId }).pipe(Effect.asVoid);

  readonly holdsBackgroundWork = (threadId: string): Effect.Effect<boolean, ProviderClientOperationError> =>
    this.#simple("holdsBackgroundWork", { threadId }).pipe(Effect.map(Boolean));

  readonly replaceForNextTurn = (threadIds: readonly string[]): Effect.Effect<boolean> =>
    this.#simple("replaceForNextTurn", { threadIds }).pipe(
      Effect.map(Boolean),
      Effect.orElseSucceed(() => false),
    );

  /** Model list through the Rust port of the model catalog (`crates/providers/src/models.rs`). */
  readonly models = (provider: string): Effect.Effect<{ models: unknown[]; listed: number }, ProviderClientOperationError> =>
    this.#simple("models", { provider }).pipe(Effect.map((value) => value as { models: unknown[]; listed: number }));

  #simple(op: string, params: Record<string, unknown>): Effect.Effect<unknown, ProviderClientOperationError> {
    return Effect.tryPromise({
      try: async () => {
        await this.#opened;
        return await this.#host.call(op, { client: this.#name, ...params });
      },
      catch: (cause) => (isHostError(cause) ? hostFailure(cause, op, "Codex") : new ProviderClientOperationError({ cause })),
    });
  }

  #onEvent(event: HostEvent): void {
    switch (event.event) {
      case "notification":
        this.emit("notification", { method: String(event.method), params: event.params });
        return;
      case "request": {
        const id = String(event.id);
        const controller = new AbortController();
        this.#aborts.set(id, controller);
        this.emit("request", { method: String(event.method), id, params: event.params, signal: controller.signal });
        return;
      }
      case "requestCancelled":
        this.#aborts.get(String(event.id))?.abort();
        return;
      case "diagnostic":
        this.emit("diagnostic", String(event.message), { duringStop: false });
        return;
      case "exit":
        this.#running = false;
        this.emit(
          "exit",
          new AgentProcessExitError(String(event.message), typeof event.detail === "string" ? event.detail : null),
        );
        return;
      default:
    }
  }
}

function isHostError(value: unknown): value is HostError {
  return typeof value === "object" && value !== null && "message" in value && !(value instanceof Error);
}

void ProviderStoppedError;
