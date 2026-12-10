// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; callers name the shape.
// biome-ignore-all lint/plugin: the request method is generic JSON in and out.
// Synchronous calls to the Rust database helper (`codebot-main-db`) for code that cannot await (the agent code reads
// and writes memories in the middle of synchronous turn handling, like `node:sqlite` did).
//
// How: a worker thread owns the helper process and its pipes. The caller posts the request on a MessageChannel, then
// blocks with `Atomics.wait` on a small SharedArrayBuffer counter until the worker has posted a reply, and takes it
// with `receiveMessageOnPort` (the `synckit` technique). A reply has no size limit. Every request carries an id, and
// the caller takes only the reply with its own id: the late reply of a call that timed out is dropped. The caller waits
// at most `timeoutMs`.
//
// The worker restarts a helper that died (crash, killed): the requests it had are answered "The database helper
// stopped." (their writes may or may not have happened), and the next request starts a new helper, which first gets
// the last `db:init` again. At most `RESTART_LIMIT` restarts in `RESTART_WINDOW_MS`; after that every call fails with
// `HELPER_GONE`, and `onGone` (db-startup.ts) moves the areas back to TypeScript (same database file).
import { existsSync } from "node:fs";
import { join } from "node:path";
import { MessageChannel, receiveMessageOnPort, Worker } from "node:worker_threads";
import { RustBridgeRpcError } from "./client";

const RESTART_LIMIT = 5;
const RESTART_WINDOW_MS = 60_000;
/** The text of a call that failed because the helper is gone for good (no more restarts). */
export const HELPER_GONE = "The database helper stopped and is not restarted any more.";

const WORKER_SOURCE = `
const { workerData } = require("node:worker_threads");
const { spawn } = require("node:child_process");
const { createInterface } = require("node:readline");
const signal = new Int32Array(workerData.shared);
const port = workerData.port;
function deliver(id, line) {
  port.postMessage({ id, line });
  Atomics.add(signal, 0, 1);
  Atomics.notify(signal, 0);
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
  createInterface({ input: helper.stdout, crlfDelay: Infinity }).on("line", (line) => {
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
  close(): void;
}

export interface SyncRustDbOptions {
  binary: string;
  /** Extra environment for the helper (`CODEBOT_USER_DATA`, `CODEBOT_RUST_DB_*`). */
  env?: Record<string, string>;
  timeoutMs?: number;
  /** Called once, before the failing call throws, when the helper is gone for good (it died more often than allowed). */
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
  const shared = new SharedArrayBuffer(4);
  const signal = new Int32Array(shared);
  const { port1: port, port2: workerPort } = new MessageChannel();
  const worker = new Worker(WORKER_SOURCE, {
    eval: true,
    workerData: { shared, port: workerPort, binary: options.binary, env: options.env ?? {} },
    transferList: [workerPort],
  });
  worker.unref();
  // Nothing listens on this end (replies are taken with `receiveMessageOnPort`): it must not keep the process alive.
  port.unref();
  const timeoutMs = options.timeoutMs ?? 60_000;
  let goneReported = false;
  const onGone = () => {
    if (goneReported) return;
    goneReported = true;
    options.onGone?.();
  };
  let nextId = 1;
  let closed = false;
  return {
    call<T>(method: string, params?: unknown): T {
      if (closed) throw new Error("The database helper is closed.");
      const id = nextId++;
      const locale = caseLocale();
      // Serialized here, as before the worker existed: JSON rules for every value (`toJSON`, dropped functions).
      const line = JSON.stringify({ id, method, params: params ?? null, ...(locale ? { caseLocale: locale } : {}) });
      port.postMessage({ id, method, line });
      const deadline = Date.now() + timeoutMs;
      for (;;) {
        const seen = Atomics.load(signal, 0);
        for (let received = receiveMessageOnPort(port); received; received = receiveMessageOnPort(port)) {
          const reply = received.message as { id: unknown; line: string };
          // Any other id is the late reply of a call that timed out: nobody waits for it any more.
          if (reply.id === id) return decode<T>(reply.line, onGone);
        }
        const left = deadline - Date.now();
        if (left <= 0) throw new Error(`The database helper did not answer ${method} in ${timeoutMs} ms.`);
        Atomics.wait(signal, 0, seen, left);
      }
    },
    close() {
      if (closed) return;
      closed = true;
      port.postMessage({ stop: true });
    },
  };
}
