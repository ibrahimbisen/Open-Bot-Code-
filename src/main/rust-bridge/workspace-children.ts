// The processes of the servers on this computer under the Rust core (crate codebot-workspace, module `children`).
// Off unless the core runs and CODEBOT_RUST_WORKSPACE is set or the group `localServers` is routed to Rust:
//
//   CODEBOT_RUST_CORE=1 CODEBOT_RUST_WORKSPACE=1
//   CODEBOT_RUST_CORE=1 CODEBOT_RUST_GROUPS=localServers
//
// `rustLocalServerSpawn(readyRustBridge)` gives `LocalServers` a `spawn` that starts each process through
// `workspace:local-server-process.spawn` and returns a `ChildProcess` whose output lines, control input, stop signals
// and end go over the bridge. Everything else of `LocalServers` (ready line, member and marketplace relays, account
// publishing, restarts) runs as before. When the core is not ready at spawn time, the process starts in Node as
// before. The control lines go where `LocalServers` asks for them with Node's `stdio`: stdin
// (`["pipe", "pipe", "pipe"]`), or on Windows descriptor 3 (`["ignore", "pipe", "pipe", "pipe"]`, `stdio[3]` here),
// which the core passes to the child exactly like Node does (crate codebot-os, `node_spawn`).
import { ChildProcess, type SpawnOptions, spawn as spawnProcess } from "node:child_process";
import { randomUUID } from "node:crypto";
import { constants } from "node:os";
import { PassThrough, Writable } from "node:stream";
import type { SpawnChild } from "../local-servers/local-servers";
import type { RustBridgeClient } from "./client";
import { readRustBridgeFlags } from "./flags";
import { rustWorkspaceEnabled } from "./workspace";

export const LOCAL_SERVER_PROCESS = {
  spawn: "workspace:local-server-process.spawn",
  write: "workspace:local-server-process.write",
  endInput: "workspace:local-server-process.end-input",
  kill: "workspace:local-server-process.kill",
  line: "workspace:local-server-process.line",
  exit: "workspace:local-server-process.exit",
} as const;

export type LocalServerProcessRpc = Pick<RustBridgeClient, "request" | "onEvent" | "onStatus">;

/** Node gives a negative errno as `exitCode` when a process cannot start; `terminate` then does not wait. */
const NOT_STARTED = -1;

interface ProcessLine {
  id: string;
  line: string;
}

interface ProcessExit {
  id: string;
  code: number | null;
  signal: NodeJS.Signals | null;
}

/** A signal name this system knows (`SIGTERM`), as Node gives in `signalCode`. */
function isSignal(value: unknown): value is NodeJS.Signals {
  return typeof value === "string" && Object.hasOwn(constants.signals, value);
}

/** The payload of a `.line` event, or null when it is not one. */
function processLine(payload: unknown): ProcessLine | null {
  if (typeof payload !== "object" || payload === null) return null;
  if (!("id" in payload) || typeof payload.id !== "string") return null;
  if (!("line" in payload) || typeof payload.line !== "string") return null;
  return { id: payload.id, line: payload.line };
}

/** The payload of an `.exit` event, or null when it is not one. */
function processExit(payload: unknown): ProcessExit | null {
  if (typeof payload !== "object" || payload === null) return null;
  if (!("id" in payload) || typeof payload.id !== "string") return null;
  const code = "code" in payload && typeof payload.code === "number" ? payload.code : null;
  const signal = "signal" in payload && isSignal(payload.signal) ? payload.signal : null;
  return { id: payload.id, code, signal };
}

function environment(env: NodeJS.ProcessEnv | undefined): Record<string, string> {
  const entries = Object.entries(env ?? process.env).flatMap(([key, value]) =>
    value === undefined ? [] : [[key, value] as const],
  );
  return Object.fromEntries(entries);
}

/**
 * The descriptor of the control lines for Node's `stdio` option: 0 (stdin) for pipes on 0 to 2, 3 for
 * `["ignore", "pipe", "pipe", "pipe"]` (LocalServers on Windows), null for every other layout (the core does not start
 * those). Missing entries count like in Node: pipes for 0 to 2, `"ignore"` above.
 */
export function controlDescriptor(stdio: SpawnOptions["stdio"]): 0 | 3 | null {
  if (stdio === undefined || stdio === "pipe") return 0;
  if (!Array.isArray(stdio)) return null;
  const layout = Array.from(
    { length: Math.max(stdio.length, 3) },
    (_, fd) => stdio[fd] ?? (fd < 3 ? "pipe" : "ignore"),
  );
  const ignoredFrom = (fd: number) => layout.slice(fd).every((entry) => entry === "ignore");
  if (layout[0] === "pipe" && layout[1] === "pipe" && layout[2] === "pipe" && ignoredFrom(3)) return 0;
  if (layout[0] === "ignore" && layout[1] === "pipe" && layout[2] === "pipe" && layout[3] === "pipe" && ignoredFrom(4))
    return 3;
  return null;
}

function stopSignal(signal: NodeJS.Signals | number | undefined): "SIGTERM" | "SIGKILL" | null {
  if (signal === undefined || signal === "SIGTERM" || signal === 15) return "SIGTERM";
  if (signal === "SIGKILL" || signal === 9) return "SIGKILL";
  return null;
}

/**
 * A process of the Rust core seen as a Node `ChildProcess`: `stdout` gives its output lines, `stdin` (or `stdio[3]`
 * when `stdio` asks for the control lines on descriptor 3) writes its control input, `kill` sends SIGTERM or SIGKILL,
 * and `exit` (then `close`) comes when it ends, or with no code when the core stops. `error` comes instead when it
 * cannot start.
 */
export class RustLocalServerProcess extends ChildProcess {
  readonly #id = randomUUID();
  readonly #rpc: LocalServerProcessRpc;
  readonly #stdout = new PassThrough();
  readonly #stderr = new PassThrough();
  readonly #control: Writable;
  readonly #started: Promise<boolean>;
  /** Writes, the end of the input and signals reach the core in the order they were made, after the start. */
  #queue: Promise<unknown> = Promise.resolve();
  #ended = false;
  readonly #stopListening: () => void;
  override readonly stdio: ChildProcess["stdio"];

  constructor(rpc: LocalServerProcessRpc, command: string, args: readonly string[], options: SpawnOptions = {}) {
    super();
    this.#rpc = rpc;
    const controlFd = controlDescriptor(options.stdio);
    this.#control = new Writable({
      decodeStrings: false,
      write: (chunk: string | Buffer, _encoding, done) => {
        const data = typeof chunk === "string" ? chunk : chunk.toString("utf8");
        this.#after(() => rpc.request<{ written: boolean }>(LOCAL_SERVER_PROCESS.write, { id: this.#id, data })).then(
          (result) => done(result?.written === true ? null : new Error("write EPIPE")),
          (error: unknown) => done(error instanceof Error ? error : new Error(String(error))),
        );
      },
      final: (done) => {
        this.#after(() => rpc.request(LOCAL_SERVER_PROCESS.endInput, { id: this.#id })).then(
          () => done(),
          () => done(),
        );
      },
    });
    // Like the pipe of a Node child, a write after the end fails; nobody has to listen for that.
    this.#control.on("error", () => undefined);
    this.stdout = this.#stdout;
    this.stderr = this.#stderr;
    if (controlFd === 3) {
      this.stdin = null;
      this.stdio = [null, this.#stdout, this.#stderr, this.#control, undefined];
    } else {
      this.stdin = this.#control;
      this.stdio = [this.#control, this.#stdout, this.#stderr, undefined, undefined];
    }

    const stopEvents = rpc.onEvent((event, payload) => {
      if (event === LOCAL_SERVER_PROCESS.line) {
        const output = processLine(payload);
        if (output?.id === this.#id) this.#stdout.write(`${output.line}\n`);
      } else if (event === LOCAL_SERVER_PROCESS.exit) {
        const end = processExit(payload);
        if (end?.id === this.#id) this.#exited(end.code, end.signal);
      }
    });
    // A core that stops or restarts takes its processes with it (they end when their input closes).
    const stopStatus = rpc.onStatus((status) => {
      if (status !== "ready") this.#exited(null, null);
    });
    this.#stopListening = () => {
      stopEvents();
      stopStatus();
    };

    const started: Promise<{ pid: number | null } | undefined> =
      controlFd === null
        ? Promise.reject(new Error("The core starts a server process only with the stdio of LocalServers."))
        : rpc.request<{ pid: number | null }>(LOCAL_SERVER_PROCESS.spawn, {
            id: this.#id,
            executable: command,
            args: [...args],
            env: environment(options.env),
            ...(typeof options.cwd === "string" ? { cwd: options.cwd } : {}),
            controlFd,
            windowsHide: options.windowsHide === true,
          });
    this.#started = started.then(
      (result) => {
        if (typeof result?.pid === "number") Reflect.set(this, "pid", result.pid);
        if (!this.#ended) this.emit("spawn");
        return true;
      },
      (error: unknown) => {
        this.#failed(error instanceof Error ? error : new Error(String(error)));
        return false;
      },
    );
  }

  /** The id of the process in the core. */
  get processId(): string {
    return this.#id;
  }

  override kill(signal?: NodeJS.Signals | number): boolean {
    const name = stopSignal(signal);
    if (this.#ended || name === null) return false;
    void this.#after(() => this.#rpc.request(LOCAL_SERVER_PROCESS.kill, { id: this.#id, signal: name })).catch(
      () => undefined,
    );
    Reflect.set(this, "killed", true);
    return true;
  }

  #after<Result>(step: () => Promise<Result>): Promise<Result | undefined> {
    const next = this.#queue.then(async () => ((await this.#started) && !this.#ended ? step() : undefined));
    this.#queue = next.catch(() => undefined);
    return next;
  }

  #failed(error: Error): void {
    if (this.#ended) return;
    this.#ended = true;
    this.#stopListening();
    Reflect.set(this, "exitCode", NOT_STARTED);
    this.#stdout.end();
    this.#stderr.end();
    this.emit("error", error);
  }

  #exited(code: number | null, signal: NodeJS.Signals | null): void {
    if (this.#ended) return;
    this.#ended = true;
    this.#stopListening();
    // Node sets one of the two; a process lost with the core gets the same mark as one that could not start.
    if (signal !== null) Reflect.set(this, "signalCode", signal);
    else Reflect.set(this, "exitCode", code ?? NOT_STARTED);
    this.#stdout.end();
    this.#stderr.end();
    this.emit("exit", code, signal);
    this.emit("close", code, signal);
  }
}

export interface RustLocalServerSpawnOptions {
  env?: Readonly<Record<string, string | undefined>>;
  /** Used when the core is not ready, and for a `stdio` that LocalServers does not use. */
  fallback?: SpawnChild;
}

/**
 * True when the processes of local servers may run under the core: CODEBOT_RUST_WORKSPACE is on, or the group
 * `localServers` is routed to Rust (CODEBOT_RUST_CORE plus `localServers` in CODEBOT_RUST_GROUPS). Off by default.
 */
export function rustLocalServersEnabled(env: Readonly<Record<string, string | undefined>> = process.env): boolean {
  return rustWorkspaceEnabled(env) || readRustBridgeFlags(env).groups.includes("localServers");
}

/**
 * The `spawn` of `LocalServers` when `rustLocalServersEnabled`, or null (off). `bridge` gives the core connection
 * while it is ready (`readyRustBridge`); without one, or for a `stdio` that `controlDescriptor` does not take, the
 * process starts in Node.
 */
export function rustLocalServerSpawn(
  bridge: () => LocalServerProcessRpc | undefined,
  { env = process.env, fallback = spawnProcess }: RustLocalServerSpawnOptions = {},
): SpawnChild | null {
  if (!rustLocalServersEnabled(env)) return null;
  return (command, args, options) => {
    const rpc = bridge();
    return rpc && controlDescriptor(options.stdio) !== null
      ? new RustLocalServerProcess(rpc, command, args, options)
      : fallback(command, args, options);
  };
}
