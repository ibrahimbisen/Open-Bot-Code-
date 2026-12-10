// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; callers name the shape.
// biome-ignore-all lint/plugin: the request method is generic JSON in and out.
// Synchronous calls to the Rust database helper (`codebot-main-db`) for code that cannot await (the agent code reads
// and writes memories in the middle of synchronous turn handling, like `node:sqlite` did).
//
// How: a worker thread owns the helper process and its pipes. The caller posts the request on a MessageChannel, then
// blocks with `Atomics.wait` on a small SharedArrayBuffer counter until the worker has posted a reply, and takes it
// with `receiveMessageOnPort` (the `synckit` technique). A reply has no size limit. Every request carries an id, and
// the caller takes only the reply with its own id: the late reply of a call that timed out is dropped. The caller waits
// at most `timeoutMs`. Reply lines end at "\n" only (node:readline would also end one at U+2028 and U+2029, which
// serde_json writes raw).
//
// Start: the worker runs without the app's `execArgv` (a debugger flag such as `--inspect-brk` would keep it waiting
// for a debugger forever). A call waits at most `WORKER_START_MS` for the worker; one that never starts makes every
// call fail at once instead of holding up the thread. `callAsync` (used for `db:init` at start-up) waits without
// blocking the thread.
//
// The worker restarts a helper that died (crash, killed): the requests it had are answered "The database helper
// stopped." (their writes may or may not have happened), and the next request starts a new helper, which first gets
// the last `db:init` again. At most `RESTART_LIMIT` restarts in `RESTART_WINDOW_MS`; after that every call fails with
// `HELPER_GONE` and `onGone` runs (db-startup.ts logs it). A call that times out stops the helper it went to (it is
// not used again); the next call gets a new one. A second time-out stops the database helper for good, so a stuck
// helper costs the thread at most two time-outs.
import { existsSync } from "node:fs";
import { join } from "node:path";
import { MessageChannel, receiveMessageOnPort, Worker } from "node:worker_threads";
import { RustBridgeRpcError } from "./client";

const RESTART_LIMIT = 5;
const RESTART_WINDOW_MS = 60_000;
/** How long a call waits for the worker thread to run at all. */
const WORKER_START_MS = 5_000;
/** The text of a call that failed because the helper is gone for good (no more restarts). */
export const HELPER_GONE = "The database helper stopped and is not restarted any more.";
/** The text of a call made after the worker thread did not start. */
export const WORKER_NOT_STARTED = "The database helper did not start (its worker thread is not running).";
/** The text of a call made after the second time-out. */
export const HELPER_TIMED_OUT = "The database helper did not answer twice and is not used any more.";

/** Slots of the shared Int32Array: the reply counter, and the worker state (0 starting, 1 running). */
const REPLIES = 0;
const WORKER = 1;

const WORKER_SOURCE = `
const { workerData } = require("node:worker_threads");
const { spawn } = require("node:child_process");
const signal = new Int32Array(workerData.shared);
const port = workerData.port;
Atomics.store(signal, ${WORKER}, 1);
Atomics.notify(signal, ${WORKER});
function deliver(id, line) {
  port.postMessage({ id, line });
  Atomics.add(signal, ${REPLIES}, 1);
  Atomics.notify(signal, ${REPLIES});
}
function failure(id, message) {
  deliver(id, JSON.stringify({ id, error: { code: -32603, message } }));
}
// The id of a reply line. The helper writes it first ({"id":12,...}); anything else is parsed whole.
function idOf(line) {
  const match = /^\\{"id":(-?\\d+|"[^"\\\\]*"|null)[,}]/.exec(line);
  if (match) return JSON.parse(match[1]);
  try {
    const message = JSON.parse(line);
    return message !== null && typeof message === "object" && "id" in message ? message.id : undefined;
  } catch {
    return undefined;
  }
}
// Lines end at "\\n" only (bytes; "\\n" is never inside a UTF-8 sequence).
function onLines(stream, onLine) {
  let pending = [];
  stream.on("data", (chunk) => {
    let start = 0;
    for (let at = chunk.indexOf(10); at !== -1; at = chunk.indexOf(10, start)) {
      pending.push(chunk.subarray(start, at));
      const line = Buffer.concat(pending).toString("utf8");
      pending = [];
      start = at + 1;
      onLine(line.endsWith("\\r") ? line.slice(0, -1) : line);
    }
    if (start < chunk.length) pending.push(chunk.subarray(start));
  });
}
let current = null;
let started = 0;
let restarts = [];
let gone = null;
let init = null;
function start() {
  const helper = spawn(workerData.binary, [], {
    stdio: ["pipe", "pipe", "inherit"],
    windowsHide: true,
    env: { ...process.env, ...workerData.env },
  });
  const state = { helper, waiting: new Set(), alive: true };
  helper.stdin.on("error", () => {});
  onLines(helper.stdout, (line) => {
    const id = idOf(line);
    if (id === undefined || id === null) return;
    if (typeof id === "string" && id.startsWith("restart:")) return;
    state.waiting.delete(id);
    deliver(id, line);
  });
  // "close" comes after the last reply line was read, so a reply written just before the end is still delivered.
  const end = (why) => () => {
    if (!state.alive) return;
    state.alive = false;
    if (current === state) current = null;
    for (const id of state.waiting) failure(id, why);
    state.waiting.clear();
  };
  helper.once("close", end("The database helper stopped."));
  helper.once("error", end("The database helper could not start."));
  started += 1;
  return state;
}
function send(state, line) {
  state.helper.stdin.write(line + "\\n");
}
current = start();
port.on("message", (message) => {
  if (message.stop) {
    if (current) current.helper.kill();
    process.exit(0);
  }
  // A call timed out: that helper is not used again (its late replies are dropped); the next call starts a new one.
  if (message.replace) {
    if (current) {
      const old = current;
      current = null;
      old.alive = false;
      // The timed-out call no longer waits; any other request it had is answered now.
      for (const id of old.waiting) failure(id, "The database helper was stopped: a call to it did not answer.");
      old.waiting.clear();
      old.helper.kill();
    }
    return;
  }
  if (message.method === "db:init") init = message;
  if (gone) return failure(message.id, gone);
  if (!current) {
    const now = Date.now();
    restarts = restarts.filter((at) => now - at < ${RESTART_WINDOW_MS});
    if (restarts.length >= ${RESTART_LIMIT}) {
      gone = ${JSON.stringify(HELPER_GONE)};
      return failure(message.id, gone);
    }
    restarts.push(now);
    current = start();
    // The new helper opens the database the way the first one did.
    if (init && message.method !== "db:init") send(current, JSON.stringify({ ...JSON.parse(init.line), id: "restart:" + started }));
  }
  current.waiting.add(message.id);
  send(current, message.line);
});
`;

const INPUT_ERROR = "\u0001input\u0001";

/**
 * A SQLite failure on the Rust side, shaped like a `node:sqlite` error (`code` "ERR_SQLITE_ERROR", `errcode` the
 * extended result code), so the TS code written for `node:sqlite` errors (the streamed-text buffer retries on BUSY,
 * LOCKED, IOERR and FULL) treats both paths the same.
 */
export class RustSqliteError extends Error {
  readonly code = "ERR_SQLITE_ERROR";
  constructor(
    message: string,
    readonly errcode: number,
  ) {
    super(message);
  }
}

/**
 * The lowercasing rules this process's `toLocaleLowerCase()` follows now: "tr" (Turkish and Azeri), "lt" (Lithuanian)
 * or "" (every other locale). Sent with each request, so the Rust searches lowercase stored text like TS does.
 */
export function caseLocale(): "tr" | "lt" | "" {
  if ("I".toLocaleLowerCase() === "ı") return "tr";
  if ("Ì".toLocaleLowerCase() === "i̇̀") return "lt";
  return "";
}

export interface SyncRustDb {
  call<T = unknown>(method: string, params?: unknown): T;
  /** The same call without blocking the thread (start-up: `db:init` can run migrations and a backup). */
  callAsync<T = unknown>(method: string, params?: unknown, timeoutMs?: number): Promise<T>;
  close(): void;
}

export interface SyncRustDbOptions {
  binary: string;
  /** Extra environment for the helper (`CODEBOT_USER_DATA`, `CODEBOT_RUST_DB_*`). */
  env?: Record<string, string>;
  timeoutMs?: number;
  /** Called once, before the failing call throws, when the helper is gone for good (died or timed out too often). */
  onGone?: () => void;
}

export function resolveMainDbBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_MAIN_DB_BIN) return env.CODEBOT_MAIN_DB_BIN;
  const name = process.platform === "win32" ? "codebot-main-db.exe" : "codebot-main-db";
  const resources = (process as { resourcesPath?: string }).resourcesPath;
  const candidates = [
    ...(resources ? [join(resources, "bin", name)] : []),
    ...(env.CARGO_TARGET_DIR
      ? [join(env.CARGO_TARGET_DIR, "release", name), join(env.CARGO_TARGET_DIR, "debug", name)]
      : []),
    join(process.cwd(), "target", "release", name),
    join(process.cwd(), "target", "debug", name),
  ];
  return candidates.find((candidate) => existsSync(candidate)) ?? candidates[0] ?? name;
}

interface Reply<T> {
  ok?: T;
  error?: { code: number; message: string; reason?: string | null; errcode?: number };
}

function decode<T>(line: string, onGone: () => void): T {
  const reply = JSON.parse(line) as Reply<T>;
  if (!reply.error) return reply.ok as T;
  const { code, message, reason, errcode } = reply.error;
  if (message === HELPER_GONE) onGone();
  if (typeof errcode === "number") throw new RustSqliteError(message, errcode);
  // Bad input from the Rust routine store is marked with a fixed prefix (crates/db/src/routines.rs, `INPUT_ERROR`);
  // the text the user sees has no prefix.
  const input = message.startsWith(INPUT_ERROR);
  throw new RustBridgeRpcError(
    code,
    input ? message.slice(INPUT_ERROR.length) : message,
    reason ? { reason } : input ? { reason: "input" } : undefined,
  );
}

export function createSyncRustDb(options: SyncRustDbOptions): SyncRustDb {
  const shared = new SharedArrayBuffer(8);
  const signal = new Int32Array(shared);
  const { port1: port, port2: workerPort } = new MessageChannel();
  const worker = new Worker(WORKER_SOURCE, {
    eval: true,
    // Not the app's flags: under `--inspect-brk` a worker would wait for a debugger and never answer.
    execArgv: [],
    workerData: { shared, port: workerPort, binary: options.binary, env: options.env ?? {} },
    transferList: [workerPort],
  });
  worker.unref();
  // Nothing listens on this end (replies are taken with `receiveMessageOnPort`): it must not keep the process alive.
  port.unref();
  const timeoutMs = options.timeoutMs ?? 60_000;
  let gone: string | null = null;
  let goneReported = false;
  const onGone = () => {
    if (goneReported) return;
    goneReported = true;
    options.onGone?.();
  };
  const stopFor = (why: string) => {
    gone ??= why;
    port.postMessage({ stop: true });
    // A worker that never ran (it waits for a debugger) is ended here; one that runs ends on the stop message.
    if (why === WORKER_NOT_STARTED) void worker.terminate();
    onGone();
  };
  // Without an "error" listener an exception in the worker would be thrown in this (the main) thread.
  worker.on("error", (error) => {
    gone ??= `The database helper stopped (its worker thread failed: ${error instanceof Error ? error.message : String(error)}).`;
  });
  worker.once("exit", () => {
    gone ??= "The database helper stopped (its worker thread ended).";
  });
  let nextId = 1;
  let closed = false;
  let timeouts = 0;
  const check = () => {
    if (closed) throw new Error("The database helper is closed.");
    if (gone !== null) {
      onGone();
      throw new RustBridgeRpcError(-32603, gone);
    }
  };
  const post = (method: string, params: unknown): number => {
    const id = nextId++;
    const locale = caseLocale();
    // Serialized here, as before the worker existed: JSON rules for every value (`toJSON`, dropped functions).
    const line = JSON.stringify({ id, method, params: params ?? null, ...(locale ? { caseLocale: locale } : {}) });
    waiting.add(id);
    port.postMessage({ id, method, line });
    return id;
  };
  // Ids still waited for, and replies taken from the port for another of them (a sync call made while `callAsync`
  // waits takes every reply off the port). Replies of other ids are late ones nobody waits for: dropped.
  const waiting = new Set<number>();
  const stash = new Map<number, string>();
  /** The reply of `id` if it has arrived. */
  const take = (id: number): string | undefined => {
    const kept = stash.get(id);
    if (kept !== undefined) {
      stash.delete(id);
      waiting.delete(id);
      return kept;
    }
    for (let received = receiveMessageOnPort(port); received; received = receiveMessageOnPort(port)) {
      const reply = received.message as { id: unknown; line: string };
      if (reply.id === id) {
        waiting.delete(id);
        return reply.line;
      }
      if (typeof reply.id === "number" && waiting.has(reply.id)) stash.set(reply.id, reply.line);
    }
    return undefined;
  };
  const timedOut = (id: number, method: string, ms: number): Error => {
    waiting.delete(id);
    timeouts += 1;
    if (timeouts >= 2) stopFor(HELPER_TIMED_OUT);
    else port.postMessage({ replace: true });
    return new Error(`The database helper did not answer ${method} in ${ms} ms.`);
  };
  const workerRunning = () => Atomics.load(signal, WORKER) === 1;
  return {
    call<T>(method: string, params?: unknown): T {
      check();
      if (!workerRunning()) {
        Atomics.wait(signal, WORKER, 0, WORKER_START_MS);
        if (!workerRunning()) {
          stopFor(WORKER_NOT_STARTED);
          throw new RustBridgeRpcError(-32603, WORKER_NOT_STARTED);
        }
      }
      const id = post(method, params);
      const deadline = Date.now() + timeoutMs;
      for (;;) {
        const seen = Atomics.load(signal, REPLIES);
        const reply = take(id);
        if (reply !== undefined) return decode<T>(reply, onGone);
        const left = deadline - Date.now();
        if (left <= 0) throw timedOut(id, method, timeoutMs);
        Atomics.wait(signal, REPLIES, seen, left);
      }
    },
    async callAsync<T>(method: string, params?: unknown, ms = timeoutMs): Promise<T> {
      check();
      const pause = () => new Promise((resolve) => setTimeout(resolve, 5));
      const startBy = Date.now() + WORKER_START_MS;
      while (!workerRunning()) {
        if (Date.now() >= startBy) {
          stopFor(WORKER_NOT_STARTED);
          throw new RustBridgeRpcError(-32603, WORKER_NOT_STARTED);
        }
        await pause();
      }
      const id = post(method, params);
      const deadline = Date.now() + ms;
      for (;;) {
        const reply = take(id);
        if (reply !== undefined) return decode<T>(reply, onGone);
        // Closed or stopped meanwhile (a sync call timed out twice): this reply will not come.
        if (closed || gone !== null) {
          waiting.delete(id);
          check();
        }
        if (Date.now() >= deadline) throw timedOut(id, method, ms);
        await pause();
      }
    },
    close() {
      if (closed) return;
      closed = true;
      port.postMessage({ stop: true });
    },
  };
}
