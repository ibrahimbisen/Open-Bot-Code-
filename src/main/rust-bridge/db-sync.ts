// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; callers name the shape.
// biome-ignore-all lint/plugin: the request method is generic JSON in and out.
// Synchronous calls to the Rust database helper (`codebot-main-db`) for code that cannot await (the agent code reads
// and writes memories in the middle of synchronous turn handling, like `node:sqlite` did).
//
// How: a worker thread owns the helper process and its pipes. The caller posts the request, then blocks with
// `Atomics.wait` on a SharedArrayBuffer until the worker writes the reply there (the `synckit` technique). One request
// is in flight at a time, because the caller is blocked. The caller waits at most `timeoutMs`.
import { existsSync } from "node:fs";
import { join } from "node:path";
import { Worker } from "node:worker_threads";
import { RustBridgeRpcError } from "./client";

const BUFFER_BYTES = 16 * 1024 * 1024;
const HEADER_BYTES = 8;

const WORKER_SOURCE = `
const { parentPort, workerData } = require("node:worker_threads");
const { spawn } = require("node:child_process");
const { createInterface } = require("node:readline");
const control = new Int32Array(workerData.shared, 0, 2);
const data = new Uint8Array(workerData.shared, ${HEADER_BYTES});
function reply(text) {
  let bytes = Buffer.from(text);
  if (bytes.length > data.length) {
    bytes = Buffer.from(JSON.stringify({ error: { code: -32603, message: "The database reply is too large." } }));
  }
  data.set(bytes);
  Atomics.store(control, 1, bytes.length);
  Atomics.store(control, 0, 1);
  Atomics.notify(control, 0);
}
const child = spawn(workerData.binary, [], { stdio: ["pipe", "pipe", "inherit"], windowsHide: true, env: { ...process.env, ...workerData.env } });
child.stdin.on("error", () => {});
let waiting = false;
let dead = null;
createInterface({ input: child.stdout }).on("line", (line) => {
  let message;
  try { message = JSON.parse(line); } catch { return; }
  if (message.id === undefined) return;
  waiting = false;
  reply(line);
});
const fail = (why) => () => {
  dead = why;
  if (waiting) { waiting = false; reply(JSON.stringify({ error: { code: -32603, message: why } })); }
};
child.once("exit", fail("The database helper stopped."));
child.once("error", fail("The database helper could not start."));
parentPort.on("message", (message) => {
  if (message.stop) { child.kill(); process.exit(0); }
  if (dead) { reply(JSON.stringify({ error: { code: -32603, message: dead } })); return; }
  waiting = true;
  child.stdin.write(JSON.stringify(message) + "\\n");
});
`;

const INPUT_ERROR = "\u0001input\u0001";

export interface SyncRustDb {
  call<T = unknown>(method: string, params?: unknown): T;
  close(): void;
}

export interface SyncRustDbOptions {
  binary: string;
  /** Extra environment for the helper (`CODEBOT_USER_DATA`, `CODEBOT_RUST_DB_*`). */
  env?: Record<string, string>;
  timeoutMs?: number;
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

export function createSyncRustDb(options: SyncRustDbOptions): SyncRustDb {
  const shared = new SharedArrayBuffer(HEADER_BYTES + BUFFER_BYTES);
  const control = new Int32Array(shared, 0, 2);
  const data = new Uint8Array(shared, HEADER_BYTES);
  const worker = new Worker(WORKER_SOURCE, {
    eval: true,
    workerData: { shared, binary: options.binary, env: options.env ?? {} },
  });
  worker.unref();
  const timeoutMs = options.timeoutMs ?? 60_000;
  let nextId = 1;
  let closed = false;
  return {
    call<T>(method: string, params?: unknown): T {
      if (closed) throw new Error("The database helper is closed.");
      Atomics.store(control, 0, 0);
      worker.postMessage({ id: nextId++, method, params: params ?? null });
      const waited = Atomics.wait(control, 0, 0, timeoutMs);
      if (waited === "timed-out") throw new Error(`The database helper did not answer ${method} in ${timeoutMs} ms.`);
      const length = Atomics.load(control, 1);
      const reply = JSON.parse(Buffer.from(data.subarray(0, length)).toString("utf8")) as {
        ok?: T;
        error?: { code: number; message: string; reason?: string | null };
      };
      if (reply.error) {
        // Bad input from the Rust routine store is marked with a fixed prefix (crates/db/src/routines.rs, `INPUT_ERROR`);
        // the text the user sees has no prefix.
        const input = reply.error.message.startsWith(INPUT_ERROR);
        throw new RustBridgeRpcError(
          reply.error.code,
          input ? reply.error.message.slice(INPUT_ERROR.length) : reply.error.message,
          reply.error.reason ? { reason: reply.error.reason } : input ? { reason: "input" } : undefined,
        );
      }
      return reply.ok as T;
    },
    close() {
      if (closed) return;
      closed = true;
      worker.postMessage({ stop: true });
    },
  };
}
